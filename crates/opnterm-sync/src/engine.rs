// SPDX-License-Identifier: GPL-3.0-or-later
//! One sync round of an account: pull every page the device has not seen
//! (merging into records changed here), then push what changed here.
//!
//! The round is a step machine ([`Round`]): [`Round::next`] reads the store
//! and says which request to send, [`Round::handle`] applies the answer.
//! Neither awaits, so the app can keep the store and the vault on its own
//! thread and send the requests elsewhere; [`sync_round`] drives the steps
//! over a [`SyncNet`] for everything else (and the tests).
//!
//! Every pulled page and every push answer is applied in one store
//! transaction, so a round stopped at any point (offline, signed out,
//! locked, the app quit) leaves nothing half-applied; the next round goes
//! on from the last saved server revision.
//!
//! Items of a workspace with a key of its own (#131) are sealed with it; the
//! key itself, the look and a workspace's deletion marker stay on the
//! account key.
//!
//! A shared workspace has a stream of its own, synced by rounds of its own
//! ([`crate::shared`]); of it the account holds only the key.

use std::collections::{HashMap, HashSet};
use std::future::Future;

#[cfg(feature = "store")]
use opnterm_core::ids::AccountId;
use opnterm_core::ids::WorkspaceId;
#[cfg(feature = "store")]
use opnterm_core::repo::WorkspaceRepo;
#[cfg(feature = "store")]
use opnterm_core::store::Store;
use opnterm_core::store::{RecordKind, StoreError};
use opnterm_core::sync_store::{Applied, ConflictNotice, LocalRecord, RollbackNote, SkippedKinds};
use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
use opnterm_proto::sync_limits::{MAX_ITEM_BYTES, PAGE_MAX_BYTES, PAGE_MAX_ITEMS};
use opnterm_proto::{
    B64, ErrorCode, PullResponse, PushItem, PushRequest, PushResponse, PushResult, Seal, SyncItem,
};
use opnterm_vault::{UnlockedVault, WorkspaceKey};
use uuid::Uuid;

use crate::SyncError;
use crate::account::{SharedSession, pull_items, push_items};
use crate::client::ServerClient;
use crate::envelope::{Envelope, ItemKey, open_with, seal_with};
use crate::merge::{Merged, merge};
use crate::transport::Transport;

fn store_err(e: StoreError) -> SyncError {
    SyncError::Protocol(format!("local data: {e}"))
}

const KEY_MISSING: &str = "a workspace key is missing";

/// The key that opens `item`, as the server filed it.
pub fn item_key<'a>(
    vault: &'a UnlockedVault,
    keys: &'a HashMap<WorkspaceId, WorkspaceKey>,
    item: &SyncItem,
) -> Result<ItemKey<'a>, SyncError> {
    match item.seal {
        Seal::Account => Ok(ItemKey::Account(vault)),
        Seal::Workspace => item
            .workspace
            .and_then(|ws| Some(ItemKey::Workspace(ws, keys.get(&WorkspaceId(ws))?)))
            .ok_or_else(|| SyncError::Protocol(KEY_MISSING.into())),
    }
}

/// Whether the server filed `item` as its workspace's key.
fn is_key_item(item: &SyncItem) -> bool {
    item.seal == Seal::Account
        && item
            .workspace
            .is_some_and(|ws| item.id == workspace_key_id(WorkspaceId(ws)))
}

/// Whether `item` is the key of a workspace this device syncs with another
/// account of the same server: that account's copy is the one here.
fn other_accounts_key(store: &dyn SyncStore, item: &SyncItem) -> Result<bool, SyncError> {
    match item.workspace {
        Some(ws) if is_key_item(item) => Ok(!store
            .accepts_workspace(WorkspaceId(ws))
            .map_err(store_err)?),
        _ => Ok(false),
    }
}

/// Opens an item whose seal nobody noted (a copy kept from an earlier sync):
/// with its workspace's key, else the account's (it may be from before the
/// workspace had one).
pub fn open_kept(
    vault: &UnlockedVault,
    key: Option<&WorkspaceKey>,
    ws: WorkspaceId,
    id: Uuid,
    version: u64,
    ct: &[u8],
) -> Result<Envelope, SyncError> {
    if let Some(k) = key {
        match open_with(ItemKey::Workspace(ws.0, k), id, version, ct) {
            Err(SyncError::Protocol(_)) => {}
            opened => return opened,
        }
    }
    open_with(ItemKey::Account(vault), id, version, ct)
}

/// What a round needs from the device's data: the records of one account
/// (all its workspaces), their sync state, and conflict notices.
pub trait SyncStore {
    /// How far this device has pulled the account.
    fn server_revision(&self) -> Result<u64, StoreError>;
    /// Records to push (see `Store::dirty_records`).
    fn dirty(&self) -> Result<Vec<LocalRecord>, StoreError>;
    /// A record by id, in any workspace.
    fn record(&self, id: Uuid) -> Result<Option<LocalRecord>, StoreError>;
    /// The version last agreed with the server and its sealed envelope.
    fn base(&self, ws: WorkspaceId, id: Uuid) -> Result<Option<(u64, Vec<u8>)>, StoreError>;
    /// The keys of the account's workspaces that have one of their own.
    fn workspace_keys(&self) -> Result<Vec<(WorkspaceId, WorkspaceKey)>, StoreError>;
    /// Whether an item of the account may live in workspace `ws`: one of
    /// the account's, or one this device does not have yet. Never a Local
    /// workspace or another account's.
    fn accepts_workspace(&self, ws: WorkspaceId) -> Result<bool, StoreError>;
    /// One transaction (see `Store::apply_synced`).
    fn apply(&mut self, batch: &[Applied], server_revision: Option<u64>) -> Result<(), StoreError>;
    fn save_conflict(&mut self, ws: WorkspaceId, notice: &ConflictNotice)
    -> Result<(), StoreError>;
    /// What pulls left out because this version does not know their kind.
    fn skipped(&self) -> Result<Option<SkippedKinds>, StoreError>;
    /// Replaces that note (`None`: nothing left out).
    fn set_skipped(&mut self, skipped: Option<&SkippedKinds>) -> Result<(), StoreError>;
    /// Which rollback of the server this device has settled.
    fn rollback_note(&self) -> Result<RollbackNote, StoreError>;
    fn set_rollback_note(&mut self, note: &RollbackNote) -> Result<(), StoreError>;
    /// One transaction (see `Store::follow_server`): `batch` is all the
    /// account has now. Returns the workspaces the server knows nothing of.
    fn follow(
        &mut self,
        batch: &[Applied],
        server_revision: u64,
        note: &RollbackNote,
    ) -> Result<Vec<WorkspaceId>, StoreError>;
    /// Removes a record the server never had, as if it had never been here.
    fn forget(&mut self, ws: WorkspaceId, id: Uuid) -> Result<(), StoreError>;
}

/// [`SyncStore`] over the app's store for one unlocked account.
#[cfg(feature = "store")]
pub struct AccountStore<'a> {
    pub store: &'a Store,
    pub vault: &'a UnlockedVault,
    pub account: AccountId,
    /// The account's workspaces on this device, without the shared ones.
    pub workspaces: Vec<WorkspaceId>,
    /// The shared ones: of these only the key is the account's.
    pub shared: Vec<WorkspaceId>,
}

#[cfg(feature = "store")]
impl SyncStore for AccountStore<'_> {
    fn server_revision(&self) -> Result<u64, StoreError> {
        self.store.server_revision(self.account.0)
    }

    fn dirty(&self) -> Result<Vec<LocalRecord>, StoreError> {
        let mut out = self.store.dirty_records(self.vault, &self.workspaces)?;
        let shared = self.store.dirty_records(self.vault, &self.shared)?;
        out.extend((shared.into_iter()).filter(|r| r.kind == RecordKind::WorkspaceKey));
        Ok(out)
    }

    fn record(&self, id: Uuid) -> Result<Option<LocalRecord>, StoreError> {
        self.store.sync_record_any(self.vault, id)
    }

    fn base(&self, ws: WorkspaceId, id: Uuid) -> Result<Option<(u64, Vec<u8>)>, StoreError> {
        self.store.sync_base(ws, id)
    }

    fn workspace_keys(&self) -> Result<Vec<(WorkspaceId, WorkspaceKey)>, StoreError> {
        let mut out = Vec::new();
        for ws in &self.workspaces {
            let record = WorkspaceRepo {
                store: self.store,
                vault: self.vault,
                workspace: *ws,
            }
            .workspace_key()?;
            if let Some(k) = record.and_then(|r| r.key()) {
                out.push((*ws, k));
            }
        }
        Ok(out)
    }

    fn accepts_workspace(&self, ws: WorkspaceId) -> Result<bool, StoreError> {
        if self.workspaces.contains(&ws) || self.shared.contains(&ws) {
            return Ok(true);
        }
        // Another account of this device may be in the same shared workspace.
        if (self.store.shared_marks()?.iter()).any(|(w, a, _)| *w == ws && *a != self.account) {
            return Ok(false);
        }
        Ok(!self
            .store
            .workspace_accounts()?
            .into_iter()
            .any(|(w, _)| w == ws))
    }

    fn apply(&mut self, batch: &[Applied], server_revision: Option<u64>) -> Result<(), StoreError> {
        self.store.apply_synced(
            self.vault,
            batch,
            server_revision.map(|r| (self.account.0, r)),
        )
    }

    fn save_conflict(
        &mut self,
        ws: WorkspaceId,
        notice: &ConflictNotice,
    ) -> Result<(), StoreError> {
        WorkspaceRepo {
            store: self.store,
            vault: self.vault,
            workspace: ws,
        }
        .save_conflict(notice)
        .map(|_| ())
    }

    fn skipped(&self) -> Result<Option<SkippedKinds>, StoreError> {
        self.store.sync_skipped(self.account.0)
    }

    fn set_skipped(&mut self, skipped: Option<&SkippedKinds>) -> Result<(), StoreError> {
        self.store.set_sync_skipped(self.account.0, skipped)
    }

    fn rollback_note(&self) -> Result<RollbackNote, StoreError> {
        self.store.rollback_note(self.account.0)
    }

    fn set_rollback_note(&mut self, note: &RollbackNote) -> Result<(), StoreError> {
        self.store.set_rollback_note(self.account.0, note)
    }

    fn follow(
        &mut self,
        batch: &[Applied],
        server_revision: u64,
        note: &RollbackNote,
    ) -> Result<Vec<WorkspaceId>, StoreError> {
        self.store.follow_server(
            self.vault,
            self.account.0,
            &self.workspaces,
            batch,
            server_revision,
            note,
        )
    }

    fn forget(&mut self, ws: WorkspaceId, id: Uuid) -> Result<(), StoreError> {
        self.store.forget_record(ws, id)
    }
}

/// [`SyncStore`] over the app's store for the stream of one shared
/// workspace. Its key is not in it: that is an item of the account.
#[cfg(feature = "store")]
pub struct SharedStore<'a> {
    pub store: &'a Store,
    /// The key of the account it is synced with.
    pub vault: &'a UnlockedVault,
    pub workspace: WorkspaceId,
}

#[cfg(feature = "store")]
impl SharedStore<'_> {
    fn repo(&self) -> WorkspaceRepo<'_> {
        WorkspaceRepo {
            store: self.store,
            vault: self.vault,
            workspace: self.workspace,
        }
    }
}

#[cfg(feature = "store")]
impl SyncStore for SharedStore<'_> {
    fn server_revision(&self) -> Result<u64, StoreError> {
        self.store.server_revision(self.workspace.0)
    }

    fn dirty(&self) -> Result<Vec<LocalRecord>, StoreError> {
        let mut out = self.store.dirty_records(self.vault, &[self.workspace])?;
        out.retain(|r| r.kind != RecordKind::WorkspaceKey);
        Ok(out)
    }

    fn record(&self, id: Uuid) -> Result<Option<LocalRecord>, StoreError> {
        self.store.sync_record_any(self.vault, id)
    }

    fn base(&self, ws: WorkspaceId, id: Uuid) -> Result<Option<(u64, Vec<u8>)>, StoreError> {
        self.store.sync_base(ws, id)
    }

    fn workspace_keys(&self) -> Result<Vec<(WorkspaceId, WorkspaceKey)>, StoreError> {
        let key = self.repo().workspace_key()?.and_then(|r| r.key());
        Ok(key.map(|k| (self.workspace, k)).into_iter().collect())
    }

    fn accepts_workspace(&self, ws: WorkspaceId) -> Result<bool, StoreError> {
        Ok(ws == self.workspace)
    }

    fn apply(&mut self, batch: &[Applied], server_revision: Option<u64>) -> Result<(), StoreError> {
        let revision = server_revision.map(|r| (self.workspace.0, r));
        self.store.apply_synced(self.vault, batch, revision)
    }

    fn save_conflict(
        &mut self,
        _ws: WorkspaceId,
        notice: &ConflictNotice,
    ) -> Result<(), StoreError> {
        self.repo().save_conflict(notice).map(|_| ())
    }

    fn skipped(&self) -> Result<Option<SkippedKinds>, StoreError> {
        self.store.sync_skipped(self.workspace.0)
    }

    fn set_skipped(&mut self, skipped: Option<&SkippedKinds>) -> Result<(), StoreError> {
        self.store.set_sync_skipped(self.workspace.0, skipped)
    }

    fn rollback_note(&self) -> Result<RollbackNote, StoreError> {
        self.store.rollback_note(self.workspace.0)
    }

    fn set_rollback_note(&mut self, note: &RollbackNote) -> Result<(), StoreError> {
        self.store.set_rollback_note(self.workspace.0, note)
    }

    fn follow(
        &mut self,
        batch: &[Applied],
        server_revision: u64,
        note: &RollbackNote,
    ) -> Result<Vec<WorkspaceId>, StoreError> {
        self.store.follow_server(
            self.vault,
            self.workspace.0,
            &[self.workspace],
            batch,
            server_revision,
            note,
        )
    }

    fn forget(&mut self, ws: WorkspaceId, id: Uuid) -> Result<(), StoreError> {
        self.store.forget_record(ws, id)
    }
}

/// A request the round wants sent.
#[derive(Clone, Debug, PartialEq)]
pub enum NetRequest {
    Pull { since: u64 },
    Push(PushRequest),
}

/// The server's answer to a [`NetRequest`].
#[derive(Clone, Debug, PartialEq)]
pub enum NetResponse {
    Pull(PullResponse),
    Push(PushResponse),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoundReport {
    /// Items taken from the server (as is or merged).
    pub pulled: usize,
    /// Items the server accepted.
    pub pushed: usize,
    /// Conflict notices saved.
    pub conflicts: usize,
    /// Items the server (or the size check here) refused; they stay here,
    /// unsynced.
    pub rejected: Vec<(Uuid, ErrorCode)>,
    /// The account's server revision this device has pulled up to.
    pub server_revision: u64,
    /// Workspace names pulled in this round (`None`: the workspace was
    /// deleted), for the app to add, rename or remove workspaces.
    pub workspace_infos: Vec<(WorkspaceId, Option<String>)>,
    /// Workspaces whose local data changed (to reload).
    pub changed: Vec<WorkspaceId>,
    /// Kinds of items this round left out because this version does not
    /// know them (a newer app on another device wrote them). They stay on
    /// the server, and an updated app pulls them.
    pub skipped_kinds: Vec<String>,
    /// After following a server that went back: the workspaces it knows
    /// nothing of (made since). Their records are gone from this device; the
    /// app drops the workspaces.
    pub vanished: Vec<WorkspaceId>,
    /// This round pulled again from the first item an older version of
    /// the app left out, because this version knows its kind now.
    pub repulled: bool,
}

impl RoundReport {
    /// Takes in the round of a shared workspace of the account. Its place
    /// and its workspace are not the account's.
    pub fn add(&mut self, r: RoundReport) {
        self.pulled += r.pulled;
        self.pushed += r.pushed;
        self.conflicts += r.conflicts;
        self.rejected.extend(r.rejected);
        for k in r.skipped_kinds {
            if !self.skipped_kinds.contains(&k) {
                self.skipped_kinds.push(k);
            }
        }
    }

    fn touch(&mut self, ws: WorkspaceId) {
        if !self.changed.contains(&ws) {
            self.changed.push(ws);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Start,
    Pull {
        since: u64,
    },
    AwaitPull,
    /// Pass 1 pushes everything dirty; pass 2 only what pass 1 merged
    /// after a conflict, or what the server refused because its workspace
    /// moved (after another pull). A second conflict waits for the next
    /// round.
    Push {
        pass: u8,
    },
    AwaitPush {
        pass: u8,
    },
    Done,
}

struct Planned {
    record: LocalRecord,
    ciphertext: Vec<u8>,
}

/// One round, step by step (see the module docs).
pub struct Round {
    phase: Phase,
    report: RoundReport,
    /// Sent in the current pass.
    sent: HashSet<Uuid>,
    /// Refused: not sent again this round.
    skip: HashSet<Uuid>,
    /// A conflict was merged in this pass.
    conflicted: bool,
    /// Another device gave a workspace a key this round has not pulled.
    moved: bool,
    /// The push pass that follows the pull.
    next_pass: u8,
    /// The workspace keys held, with those pulled in this round.
    keys: HashMap<WorkspaceId, WorkspaceKey>,
    in_flight: Vec<Planned>,
    /// What this round's pull left out.
    skipped_now: SkippedKinds,
    /// Taking the server's data as it is: the items pulled so far.
    following: Option<Vec<SyncItem>>,
    /// The first page was checked for a server that went back.
    checked: bool,
}

impl Default for Round {
    fn default() -> Self {
        Self::new()
    }
}

fn now_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// What a conflict notice calls the record: its name, else its host.
fn label(env: &Envelope) -> String {
    let p = env.payload.as_ref();
    p.and_then(|p| p.get("name").or_else(|| p.get("host")))
        .and_then(|v| v.as_str())
        .map_or_else(|| env.kind.clone(), str::to_string)
}

fn same_content(a: &Envelope, b: &Envelope) -> bool {
    a.kind == b.kind && a.deleted == b.deleted && a.payload == b.payload
}

/// Whether the server holds older data than this device knows it had: then
/// nothing is applied or pushed ([`SyncError::ServerWentBack`]). A round
/// checks its first page; an app checks one itself before it hands
/// workspaces over ([`crate::hub_move`]), which happens before the round.
pub fn check_rollback(store: &mut dyn SyncStore, page: &PullResponse) -> Result<(), SyncError> {
    let mut note = store.rollback_note().map_err(store_err)?;
    let known = store.server_revision().map_err(store_err)?.max(note.seen);
    let told = page.rolled_back.as_ref();
    if known > 0 {
        let new = told.filter(|r| note.is_new(&r.id, r.at));
        if new.is_some() || page.server_revision < known {
            // Older for sure: then what the server tells is about this, also
            // when the clocks say otherwise.
            let told = told.filter(|r| note.id.as_deref() != Some(&r.id));
            return Err(SyncError::ServerWentBack {
                at: told.map(|r| r.at),
            });
        }
    } else {
        // The first pull: whatever the server has is what this device takes.
        note.settled_at = Some(now_ms() / 1000);
    }
    if let Some(r) = told
        && note.id.as_deref() != Some(&r.id)
    {
        note.id = Some(r.id.clone());
    }
    if note != store.rollback_note().map_err(store_err)? {
        store.set_rollback_note(&note).map_err(store_err)?;
    }
    Ok(())
}

impl Round {
    pub fn new() -> Round {
        Round {
            phase: Phase::Start,
            report: RoundReport::default(),
            sent: HashSet::new(),
            skip: HashSet::new(),
            conflicted: false,
            moved: false,
            next_pass: 1,
            keys: HashMap::new(),
            in_flight: Vec::new(),
            skipped_now: SkippedKinds::default(),
            following: None,
            checked: false,
        }
    }

    /// A round that takes the server's data as it is, undoing what this
    /// device has beyond it: for a server that went back
    /// ([`SyncError::ServerWentBack`]), once the person agreed. Everything
    /// is pulled first and then written at once, so a round that breaks off
    /// changes nothing.
    pub fn following() -> Round {
        Round {
            following: Some(Vec::new()),
            ..Round::new()
        }
    }

    pub fn report(&self) -> &RoundReport {
        &self.report
    }

    pub fn into_report(self) -> RoundReport {
        self.report
    }

    /// Every page is pulled and nothing is pushed yet: the moment for the
    /// app to add the account's workspaces this device lacks (and drop an
    /// empty one in their favour) before it uploads its own.
    pub fn pull_done(&self) -> bool {
        self.phase == (Phase::Push { pass: 1 }) && self.sent.is_empty() && self.skip.is_empty()
    }

    pub fn is_done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// Adds the keys in the store; one pulled in this round stays.
    fn load_keys(&mut self, store: &dyn SyncStore) -> Result<(), SyncError> {
        for (ws, k) in store.workspace_keys().map_err(store_err)? {
            self.keys.entry(ws).or_insert(k);
        }
        Ok(())
    }

    /// The key a record is sealed with to be pushed.
    fn push_key<'a>(&'a self, vault: &'a UnlockedVault, r: &LocalRecord) -> ItemKey<'a> {
        let on_account = r.kind == RecordKind::WorkspaceKey
            || (r.kind == RecordKind::WorkspaceInfo && r.deleted);
        match self.keys.get(&r.workspace) {
            Some(k) if !on_account => ItemKey::Workspace(r.workspace.0, k),
            _ => ItemKey::Account(vault),
        }
    }

    /// The next request to send, or `None` when the round is over.
    pub fn next(
        &mut self,
        store: &mut dyn SyncStore,
        vault: &UnlockedVault,
    ) -> Result<Option<NetRequest>, SyncError> {
        loop {
            match self.phase {
                Phase::Start if self.following.is_some() => {
                    self.phase = Phase::Pull { since: 0 };
                }
                Phase::Start => {
                    let mut since = store.server_revision().map_err(store_err)?;
                    // Updated since a pull left items out: pull again from
                    // the first of them, so this version gets the kinds it
                    // knows now. Items it already has are passed over.
                    if let Some(s) = store.skipped().map_err(store_err)?
                        && s.now_known()
                    {
                        since = since.min(s.from_revision.saturating_sub(1));
                        self.report.repulled = true;
                    }
                    self.report.server_revision = since;
                    self.phase = Phase::Pull { since };
                }
                Phase::Pull { since } => {
                    self.phase = Phase::AwaitPull;
                    return Ok(Some(NetRequest::Pull { since }));
                }
                Phase::Push { pass } => {
                    let batch = self.plan_batch(store, vault)?;
                    if !batch.is_empty() {
                        let items = batch
                            .iter()
                            .map(|p| PushItem {
                                id: p.record.id,
                                base_version: p.base_version,
                                version: p.record.version,
                                deleted: p.record.deleted,
                                ciphertext: B64(p.ciphertext.clone()),
                                workspace: Some(p.record.workspace.0),
                                seal: p.seal,
                            })
                            .collect();
                        self.in_flight = batch
                            .into_iter()
                            .map(|p| Planned {
                                record: p.record,
                                ciphertext: p.ciphertext,
                            })
                            .collect();
                        self.phase = Phase::AwaitPush { pass };
                        return Ok(Some(NetRequest::Push(PushRequest { items })));
                    }
                    if pass == 1 && (self.conflicted || self.moved) {
                        self.sent.clear();
                        self.next_pass = 2;
                        self.phase = if self.moved {
                            Phase::Pull {
                                since: self.report.server_revision,
                            }
                        } else {
                            Phase::Push { pass: 2 }
                        };
                    } else {
                        self.phase = Phase::Done;
                    }
                }
                Phase::AwaitPull | Phase::AwaitPush { .. } => {
                    return Err(SyncError::Protocol("a request is still out".into()));
                }
                Phase::Done => return Ok(None),
            }
        }
    }

    /// Applies the answer to the request [`Self::next`] returned.
    pub fn handle(
        &mut self,
        store: &mut dyn SyncStore,
        vault: &UnlockedVault,
        resp: NetResponse,
    ) -> Result<(), SyncError> {
        match (self.phase, resp) {
            (Phase::AwaitPull, NetResponse::Pull(mut page)) if self.following.is_some() => {
                let so_far = self.following.get_or_insert_default();
                let last = so_far.last().map_or(0, |i| i.revision);
                if page.has_more && page.items.last().is_none_or(|i| i.revision <= last) {
                    return Err(SyncError::Protocol("a page that leads nowhere".into()));
                }
                so_far.append(&mut page.items);
                self.phase = if page.has_more {
                    Phase::Pull {
                        since: so_far.last().map_or(0, |i| i.revision),
                    }
                } else {
                    page.items = self.following.take().unwrap_or_default();
                    self.apply_all(store, vault, page)?;
                    Phase::Push {
                        pass: self.next_pass,
                    }
                };
                Ok(())
            }
            (Phase::AwaitPull, NetResponse::Pull(page)) => {
                if !self.checked {
                    check_rollback(store, &page)?;
                    self.checked = true;
                }
                let more = page.has_more;
                let since = self.apply_page(store, vault, page)?;
                // A pull again from the first skipped item has seen every
                // item since: what it skipped is all that is left out.
                if !more && self.report.repulled {
                    let s = Some(&self.skipped_now).filter(|s| !s.kinds.is_empty());
                    store.set_skipped(s).map_err(store_err)?;
                }
                self.phase = if more {
                    Phase::Pull { since }
                } else {
                    Phase::Push {
                        pass: self.next_pass,
                    }
                };
                Ok(())
            }
            (Phase::AwaitPush { pass }, NetResponse::Push(r)) => {
                self.apply_push(store, vault, r, pass)?;
                self.phase = Phase::Push { pass };
                Ok(())
            }
            _ => Err(SyncError::Protocol("an answer to no request".into())),
        }
    }

    fn plan_batch(
        &mut self,
        store: &mut dyn SyncStore,
        vault: &UnlockedVault,
    ) -> Result<Vec<PlannedItem>, SyncError> {
        let mut dirty = store.dirty().map_err(store_err)?;
        dirty.retain(|r| {
            r.kind.is_synced() && !self.sent.contains(&r.id) && !self.skip.contains(&r.id)
        });
        // A key is never deleted on its own: its workspace is.
        dirty.retain(|r| r.kind != RecordKind::WorkspaceKey || !r.deleted);
        // Keys go first, in a request of their own, so the server has a key
        // before anything it opens.
        if dirty.iter().any(|r| r.kind == RecordKind::WorkspaceKey) {
            dirty.retain(|r| r.kind == RecordKind::WorkspaceKey);
        }
        dirty.sort_by_key(|r| r.id);
        self.load_keys(store)?;
        let mut out = Vec::new();
        let mut bytes = 0usize;
        for r in dirty {
            if out.len() >= PAGE_MAX_ITEMS {
                break;
            }
            let env = Envelope::from_local(&r)?;
            let key = self.push_key(vault, &r);
            let seal = match key {
                ItemKey::Account(_) => Seal::Account,
                ItemKey::Workspace(..) => Seal::Workspace,
            };
            let ciphertext = seal_with(key, r.id, r.version, &env);
            if ciphertext.len() > MAX_ITEM_BYTES {
                self.skip.insert(r.id);
                self.report
                    .rejected
                    .push((r.id, ErrorCode::PayloadTooLarge));
                continue;
            }
            if !out.is_empty() && bytes + ciphertext.len() > PAGE_MAX_BYTES {
                break;
            }
            let base_version = store
                .base(r.workspace, r.id)
                .map_err(store_err)?
                .map_or(0, |(v, _)| v);
            bytes += ciphertext.len();
            self.sent.insert(r.id);
            out.push(PlannedItem {
                record: r,
                base_version,
                seal,
                ciphertext,
            });
        }
        Ok(out)
    }

    /// Opens a server item and checks it may be applied here.
    fn open_item(
        &self,
        store: &dyn SyncStore,
        vault: &UnlockedVault,
        item: &SyncItem,
    ) -> Result<Envelope, SyncError> {
        if item.ciphertext.0.len() > MAX_ITEM_BYTES {
            return Err(SyncError::Protocol("an item is too large".into()));
        }
        let key = item_key(vault, &self.keys, item)?;
        let env = open_with(key, item.id, item.version, &item.ciphertext.0)?;
        if !store
            .accepts_workspace(WorkspaceId(env.workspace))
            .map_err(store_err)?
        {
            return Err(SyncError::Protocol(
                "an item names a workspace of another account".into(),
            ));
        }
        Ok(env)
    }

    /// Combines a server item with the local record, which changed since
    /// the base. Returns what to apply and the notice to keep, if any.
    fn merge_item(
        &self,
        vault: &UnlockedVault,
        local: &LocalRecord,
        base: Option<(u64, Vec<u8>)>,
        item: &SyncItem,
        remote: &Envelope,
    ) -> Result<(Applied, Option<ConflictNotice>), SyncError> {
        // The server's key is the one its items are sealed with: taken
        // whole, and never shown in a notice.
        if local.kind == RecordKind::WorkspaceKey {
            let theirs = remote.to_local(item.id, item.version)?;
            return Ok((Applied::agreed(theirs, item.ciphertext.0.clone()), None));
        }
        let base_env = match &base {
            Some((v, ct)) => {
                let key = self.keys.get(&local.workspace);
                Some(open_kept(vault, key, local.workspace, local.id, *v, ct)?)
            }
            None => None,
        };
        let local_env = Envelope::from_local(local)?;
        let m = merge(base_env.as_ref(), &local_env, remote);
        let result = m.result();
        let applied = if same_content(result, remote) {
            Applied::agreed(
                remote.to_local(item.id, item.version)?,
                item.ciphertext.0.clone(),
            )
        } else {
            Applied {
                record: result.to_local(item.id, local.version.max(item.version) + 1)?,
                synced_version: item.version,
                base_ciphertext: item.ciphertext.0.clone(),
                only_if_version: None,
            }
        };
        // Shown on the device that found the clash, whichever side lost:
        // the other device never sees one (it just takes the result).
        let notice = match &m {
            Merged::Clash { loser, reason, .. } => Some(ConflictNotice {
                record_id: item.id,
                kind: loser.kind.clone(),
                label: label(if loser.deleted { result } else { loser }),
                lost_payload: loser.payload.clone().unwrap_or(serde_json::Value::Null),
                reason: *reason,
                at: now_ms(),
            }),
            Merged::Clean(_) => None,
        };
        Ok((applied, notice))
    }

    /// The keys first, whatever their place in the page: they open the rest.
    fn open_keys(
        &mut self,
        store: &dyn SyncStore,
        vault: &UnlockedVault,
        items: &[SyncItem],
    ) -> Result<(), SyncError> {
        for item in items.iter().filter(|i| is_key_item(i)) {
            if other_accounts_key(store, item)? {
                continue;
            }
            let env = self.open_item(store, vault, item)?;
            let key = env
                .payload
                .and_then(|p| serde_json::from_value::<WorkspaceKeyRecord>(p).ok())
                .and_then(|r| r.key())
                .ok_or_else(|| SyncError::Protocol("a workspace key is damaged".into()))?;
            self.keys.insert(WorkspaceId(env.workspace), key);
        }
        Ok(())
    }

    /// Following: `page` holds every item of the account, and replaces what
    /// is here. An item changed between two pages is in it twice: the last
    /// one counts.
    fn apply_all(
        &mut self,
        store: &mut dyn SyncStore,
        vault: &UnlockedVault,
        page: PullResponse,
    ) -> Result<(), SyncError> {
        // Only the server's keys: one made here since is not known there.
        self.open_keys(store, vault, &page.items)?;
        let mut last = 0;
        let mut newest = HashMap::new();
        for (n, item) in page.items.iter().enumerate() {
            if item.revision <= last {
                return Err(SyncError::Protocol("items out of order".into()));
            }
            last = item.revision;
            newest.insert(item.id, n);
        }
        let mut batch = Vec::new();
        let mut skipped = SkippedKinds::default();
        for (n, item) in page.items.iter().enumerate() {
            if newest[&item.id] != n || other_accounts_key(store, item)? {
                continue;
            }
            let remote = self.open_item(store, vault, item)?;
            if !remote.known_kind() {
                skipped.add(item.revision, &remote.kind);
                continue;
            }
            batch.push(Applied::agreed(
                remote.to_local(item.id, item.version)?,
                item.ciphertext.0.clone(),
            ));
        }
        let note = RollbackNote {
            id: page.rolled_back.map(|r| r.id),
            settled_at: Some(now_ms() / 1000),
            seen: 0,
        };
        let revision = last.max(page.server_revision);
        self.report.vanished = store.follow(&batch, revision, &note).map_err(store_err)?;
        store
            .set_skipped(Some(&skipped).filter(|s| !s.kinds.is_empty()))
            .map_err(store_err)?;
        self.report.skipped_kinds = skipped.kinds;
        self.report.server_revision = revision;
        self.report.pulled += batch.len();
        for a in &batch {
            self.report.touch(a.record.workspace);
        }
        self.note_infos(&batch);
        Ok(())
    }

    /// Applies one pull page in one transaction; returns the revision to
    /// pull from next.
    fn apply_page(
        &mut self,
        store: &mut dyn SyncStore,
        vault: &UnlockedVault,
        page: PullResponse,
    ) -> Result<u64, SyncError> {
        if page.has_more && page.items.is_empty() {
            return Err(SyncError::Protocol(
                "an empty page with more to come".into(),
            ));
        }
        let mut seen = HashSet::new();
        let mut batch = Vec::new();
        let mut notices = Vec::new();
        let mut skipped = SkippedKinds::default();
        let mut last = self.report.server_revision;
        self.load_keys(store)?;
        self.open_keys(store, vault, &page.items)?;
        for item in &page.items {
            if !seen.insert(item.id) || item.revision <= last {
                return Err(SyncError::Protocol("items out of order".into()));
            }
            last = item.revision;
            if other_accounts_key(store, item)? {
                continue;
            }
            let remote = self.open_item(store, vault, item)?;
            if !remote.known_kind() {
                // A newer app's kind: left on the server, not applied.
                skipped.add(item.revision, &remote.kind);
                continue;
            }
            let ws = WorkspaceId(remote.workspace);
            let local = store.record(item.id).map_err(store_err)?;
            if let Some(l) = &local
                && l.workspace != ws
            {
                return Err(SyncError::Protocol(
                    "an item moved to another workspace".into(),
                ));
            }
            let base = match &local {
                Some(l) => store.base(l.workspace, l.id).map_err(store_err)?,
                None => None,
            };
            if let Some((bv, _)) = &base {
                if item.version < *bv {
                    // The server already agreed to a newer version.
                    return Err(SyncError::Protocol(
                        "the server sent an older version".into(),
                    ));
                }
                if item.version == *bv {
                    continue; // Already have it (often this device's own push).
                }
            }
            let dirty = local.as_ref().is_some_and(|l| match &base {
                Some((bv, _)) => l.version > *bv,
                None => !l.deleted,
            });
            if dirty {
                let l = local.as_ref().expect("dirty implies a local record");
                let (applied, notice) = self.merge_item(vault, l, base, item, &remote)?;
                if let Some(n) = notice {
                    notices.push((ws, n));
                }
                batch.push(applied);
            } else {
                batch.push(Applied::agreed(
                    remote.to_local(item.id, item.version)?,
                    item.ciphertext.0.clone(),
                ));
            }
        }
        let revision = if page.has_more {
            last
        } else {
            last.max(page.server_revision)
        };
        if !skipped.kinds.is_empty() {
            // Noted before the page moves the pull past these items, so an
            // updated app still finds them.
            let mut note = store.skipped().map_err(store_err)?.unwrap_or_default();
            note.merge(&skipped);
            store.set_skipped(Some(&note)).map_err(store_err)?;
            self.skipped_now.merge(&skipped);
            for k in &skipped.kinds {
                if !self.report.skipped_kinds.contains(k) {
                    self.report.skipped_kinds.push(k.clone());
                }
            }
        }
        store.apply(&batch, Some(revision)).map_err(store_err)?;
        self.report.server_revision = revision;
        self.report.pulled += batch.len();
        for a in &batch {
            self.report.touch(a.record.workspace);
        }
        self.note_infos(&batch);
        self.save_notices(store, notices)?;
        Ok(revision)
    }

    fn save_notices(
        &mut self,
        store: &mut dyn SyncStore,
        notices: Vec<(WorkspaceId, ConflictNotice)>,
    ) -> Result<(), SyncError> {
        for (ws, n) in notices {
            store.save_conflict(ws, &n).map_err(store_err)?;
            self.report.conflicts += 1;
            self.report.touch(ws);
        }
        Ok(())
    }

    /// Applies a push answer in one transaction.
    fn apply_push(
        &mut self,
        store: &mut dyn SyncStore,
        vault: &UnlockedVault,
        resp: PushResponse,
        pass: u8,
    ) -> Result<(), SyncError> {
        let planned = std::mem::take(&mut self.in_flight);
        if resp.results.len() != planned.len() {
            return Err(SyncError::Protocol(
                "a push answer of the wrong length".into(),
            ));
        }
        let mut batch = Vec::new();
        let mut notices = Vec::new();
        for (p, res) in planned.into_iter().zip(resp.results) {
            let id = p.record.id;
            match res {
                PushResult::Accepted { id: rid, .. } if rid == id => {
                    self.report.pushed += 1;
                    batch.push(Applied {
                        synced_version: p.record.version,
                        base_ciphertext: p.ciphertext,
                        only_if_version: Some(p.record.version),
                        record: p.record,
                    });
                }
                // Sealed with a key this device lacks: another device moved
                // the workspace meanwhile. Pulled and pushed again.
                PushResult::Conflict { current }
                    if current.id == id
                        && pass == 1
                        && item_key(vault, &self.keys, &current).is_err() =>
                {
                    self.moved = true;
                }
                PushResult::Rejected { id: rid, code }
                    if rid == id && pass == 1 && code == ErrorCode::WorkspaceMoved =>
                {
                    self.moved = true;
                }
                PushResult::Conflict { current } if current.id == id => {
                    let remote = self.open_item(store, vault, &current)?;
                    let local = store
                        .record(id)
                        .map_err(store_err)?
                        .ok_or_else(|| SyncError::Protocol("a pushed record is gone".into()))?;
                    if WorkspaceId(remote.workspace) != local.workspace {
                        return Err(SyncError::Protocol(
                            "an item moved to another workspace".into(),
                        ));
                    }
                    let base = store.base(local.workspace, id).map_err(store_err)?;
                    if let Some((bv, _)) = &base
                        && current.version < *bv
                    {
                        return Err(SyncError::Protocol(
                            "the server sent an older version".into(),
                        ));
                    }
                    let (applied, notice) =
                        self.merge_item(vault, &local, base, &current, &remote)?;
                    if let Some(n) = notice {
                        notices.push((local.workspace, n));
                    }
                    self.report.pulled += 1;
                    self.report.touch(local.workspace);
                    self.conflicted = true;
                    batch.push(applied);
                }
                PushResult::Rejected { id: rid, code } if rid == id => {
                    self.skip.insert(id);
                    self.report.rejected.push((id, code));
                }
                _ => return Err(SyncError::Protocol("a push answer for another item".into())),
            }
        }
        store.apply(&batch, None).map_err(store_err)?;
        let mut note = store.rollback_note().map_err(store_err)?;
        if resp.server_revision > note.seen {
            note.seen = resp.server_revision;
            store.set_rollback_note(&note).map_err(store_err)?;
        }
        self.note_infos(&batch);
        self.save_notices(store, notices)
    }

    /// Workspace names this device just took from the server (applied, not
    /// skipped), as they are now here.
    fn note_infos(&mut self, batch: &[Applied]) {
        for a in batch {
            let r = &a.record;
            // Not this device's own accepted push, nor a merge still to push.
            if r.kind != RecordKind::WorkspaceInfo
                || r.version != a.synced_version
                || a.only_if_version.is_some()
            {
                continue;
            }
            let name = (!r.deleted)
                .then(|| serde_json::from_slice::<serde_json::Value>(&r.payload).ok())
                .flatten()
                .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string));
            let entry = (r.workspace, if r.deleted { None } else { name });
            if !self.report.workspace_infos.contains(&entry) {
                self.report.workspace_infos.push(entry);
            }
        }
    }
}

struct PlannedItem {
    record: LocalRecord,
    base_version: u64,
    seal: Seal,
    ciphertext: Vec<u8>,
}

/// Sends a round's requests.
pub trait SyncNet {
    fn pull(&self, since: u64) -> impl Future<Output = Result<PullResponse, SyncError>>;
    fn push(&self, req: PushRequest) -> impl Future<Output = Result<PushResponse, SyncError>>;
}

/// [`SyncNet`] with a signed-in session (fresh access tokens, a refused
/// one marks the session signed out).
pub struct SessionNet<'a, T> {
    pub client: &'a ServerClient<T>,
    pub session: &'a SharedSession,
}

impl<T: Transport> SyncNet for SessionNet<'_, T> {
    async fn pull(&self, since: u64) -> Result<PullResponse, SyncError> {
        pull_items(self.client, self.session, since).await
    }

    async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
        push_items(self.client, self.session, &req).await
    }
}

/// Drives one round over `net`.
pub async fn run_round<N: SyncNet>(
    net: &N,
    vault: &UnlockedVault,
    store: &mut dyn SyncStore,
) -> Result<RoundReport, SyncError> {
    drive(Round::new(), net, vault, store).await
}

/// [`run_round`] with a given round.
pub async fn drive<N: SyncNet>(
    mut round: Round,
    net: &N,
    vault: &UnlockedVault,
    store: &mut dyn SyncStore,
) -> Result<RoundReport, SyncError> {
    while let Some(req) = round.next(store, vault)? {
        let resp = match req {
            NetRequest::Pull { since } => NetResponse::Pull(net.pull(since).await?),
            NetRequest::Push(r) => NetResponse::Push(net.push(r).await?),
        };
        round.handle(store, vault, resp)?;
    }
    Ok(round.into_report())
}

/// One round of the account with its signed-in session.
pub async fn sync_round<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    vault: &UnlockedVault,
    store: &mut dyn SyncStore,
) -> Result<RoundReport, SyncError> {
    run_round(&SessionNet { client, session }, vault, store).await
}

/// One round that takes the server's data as it is (see [`Round::following`]).
pub async fn follow_round<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    vault: &UnlockedVault,
    store: &mut dyn SyncStore,
) -> Result<RoundReport, SyncError> {
    let net = SessionNet { client, session };
    drive(Round::following(), &net, vault, store).await
}
