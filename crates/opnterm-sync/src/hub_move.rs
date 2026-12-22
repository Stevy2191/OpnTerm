// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving an account's server workspaces to keys of their own, which the
//! server holds too (#131). Any app that is unlocked can do it.
//!
//! A step machine like [`crate::engine::Round`]: the app calls
//! [`Move::next`], sends the request it gets ([`HubNet`]), hands the answer
//! to [`Move::handle`], and asks the person when it says so.
//!
//! The order makes it safe to stop anywhere, and for two devices to run it
//! at once. A workspace's key is stored as a sync item, sealed with the
//! account key, before anything uses it: the first one stored is the key,
//! and a device that comes later (or goes on after another stopped) takes it
//! from there. Only then is it handed to the server, and the workspace's
//! items sealed again with it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::look::account_look_workspace;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::store::{RECORD_FORMAT, RecordKind};
use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
use opnterm_proto::hub::{
    DoneResponse, NOT_MOVED, RegisterRequest, WorkspaceList, WorkspaceRow, WorkspaceState,
    seal_workspace_key,
};
use opnterm_proto::sync_limits::{PAGE_MAX_BYTES, PAGE_MAX_ITEMS};
use opnterm_proto::{
    ApiError, B64, ErrorCode, PullResponse, PushItem, PushRequest, PushResponse, PushResult, Seal,
    SyncItem,
};
use opnterm_vault::{UnlockedVault, WorkspaceKey};
use uuid::Uuid;

use crate::account::{SharedSession, fresh_access, pull_items, push_items};
use crate::client::ServerClient;
use crate::envelope::{Envelope, ItemKey, open, peek, reseal_raw, seal};
use crate::pin::{self, KeyProblem, PinState};
use crate::transport::Transport;
use crate::{Method, SyncError};

/// Shown when a move stopped before its end.
pub const NOT_FINISHED: &str = "The switch-over is not finished. It goes on at the next sync.";

/// How often it goes over the items while other devices change them.
const MAX_ROUNDS: u8 = 5;

/// What the device knows when a move starts.
pub struct MoveInput {
    pub user: Uuid,
    /// The server's sessions key this device pinned.
    pub pinned: Option<[u8; 32]>,
    /// The account's workspaces on this device, all kept on the server.
    /// Never a Local one.
    pub server_workspaces: Vec<WorkspaceId>,
    /// The workspace keys this device holds.
    pub keys: HashMap<WorkspaceId, WorkspaceKey>,
}

/// A request the move wants sent.
#[derive(Clone, Debug, PartialEq)]
pub enum MoveRequest {
    List,
    Register(Uuid, RegisterRequest),
    Pull { since: u64 },
    Push(PushRequest),
    Done(Uuid),
}

/// The server's answer to a [`MoveRequest`].
#[derive(Clone, Debug, PartialEq)]
pub enum MoveResponse {
    List(WorkspaceList),
    /// `Err`: another key is registered for the workspace.
    Register(Result<WorkspaceRow, ApiError>),
    Pull(PullResponse),
    Push(PushResponse),
    Done(DoneResponse),
}

/// What comes next.
#[derive(Debug)]
pub enum MoveState {
    Send(MoveRequest),
    /// Ask the person [`opnterm_proto::hub::HAND_OVER_QUESTION`] with this
    /// fingerprint, then call [`Move::confirm`].
    NeedsConfirm {
        fingerprint: String,
    },
    /// Over. Save what the report says, then sync.
    Finished(MoveReport),
}

#[derive(Debug, Default)]
pub struct MoveReport {
    /// Every server workspace of the account moved.
    pub moved: bool,
    /// The sessions key the person agreed to: pin it.
    pub pin: Option<[u8; 32]>,
    /// Keys this device did not hold, with the version of their items on
    /// the server: keep them as already synced.
    pub new_keys: Vec<(WorkspaceId, WorkspaceKey, u64)>,
    /// Workspaces another key is registered for: drop this device's.
    pub dropped: Vec<WorkspaceId>,
    /// What to tell the person when it did not end.
    pub note: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    List,
    Ask,
    /// Every item of the account, for the keys stored and what to seal again.
    Pull {
        since: u64,
    },
    /// Stores the keys made here.
    Keys,
    Register,
    /// Seals items again.
    Items,
    Done,
    Over,
}

/// An item still sealed with the account key.
struct Old {
    item: SyncItem,
    workspace: WorkspaceId,
    deleted: bool,
}

/// One move, step by step (see the module docs).
pub struct Move {
    phase: Phase,
    /// The request sent, until it is answered.
    out: Option<MoveRequest>,
    user: Uuid,
    look: WorkspaceId,
    pinned: Option<[u8; 32]>,
    mine: BTreeSet<WorkspaceId>,
    /// The workspaces being moved.
    targets: BTreeSet<WorkspaceId>,
    keys: HashMap<WorkspaceId, WorkspaceKey>,
    /// The version of each key item known to be on the server.
    stored: HashMap<WorkspaceId, u64>,
    served: [u8; 32],
    rows: HashMap<WorkspaceId, WorkspaceRow>,
    account_moved: bool,
    old: Vec<Old>,
    /// Workspaces already asked about in this round.
    asked: HashSet<WorkspaceId>,
    left: u32,
    round: u8,
    report: MoveReport,
}

fn envelope_of_key(ws: WorkspaceId, key: &WorkspaceKey) -> Envelope {
    Envelope {
        workspace: ws.0,
        kind: RecordKind::WorkspaceKey.as_str().into(),
        format: RECORD_FORMAT,
        deleted: false,
        updated_at_ms: crate::unix_now() as i64 * 1000,
        payload: serde_json::to_value(WorkspaceKeyRecord::new(key)).ok(),
    }
}

impl Move {
    pub fn new(input: MoveInput) -> Move {
        let look = account_look_workspace(AccountId(input.user));
        let mut mine: BTreeSet<_> = input.server_workspaces.into_iter().collect();
        mine.remove(&look);
        Move {
            phase: Phase::List,
            out: None,
            user: input.user,
            look,
            pinned: input.pinned,
            targets: mine.clone(),
            mine,
            keys: input.keys,
            stored: HashMap::new(),
            served: [0; 32],
            rows: HashMap::new(),
            account_moved: false,
            old: Vec::new(),
            asked: HashSet::new(),
            left: 0,
            round: 1,
            report: MoveReport::default(),
        }
    }

    /// The person's answer to [`MoveState::NeedsConfirm`].
    pub fn confirm(&mut self, hand_over: bool) {
        if self.phase != Phase::Ask {
            return;
        }
        if hand_over {
            self.report.pin = Some(self.served);
            self.start();
        } else {
            self.report.note = Some(NOT_MOVED);
            self.phase = Phase::Over;
        }
    }

    pub fn next(&mut self, vault: &UnlockedVault) -> Result<MoveState, SyncError> {
        if self.out.is_some() {
            return Err(SyncError::Protocol("a request is still out".into()));
        }
        loop {
            let request = match self.phase {
                Phase::List => Some(MoveRequest::List),
                Phase::Ask => {
                    return Ok(MoveState::NeedsConfirm {
                        fingerprint: pin::fingerprint(&self.served),
                    });
                }
                Phase::Pull { since } => Some(MoveRequest::Pull { since }),
                Phase::Keys => self.keys_to_store(vault),
                Phase::Register => self.key_to_hand_over()?,
                Phase::Items => self.items_to_seal(vault)?,
                Phase::Done => {
                    // Also for one another device just finished, to learn
                    // whether the account is moved.
                    let ws = self.targets.iter().find(|ws| {
                        !self.asked.contains(ws)
                            && self.rows.get(ws).is_some_and(|r| {
                                !self.account_moved || r.state != WorkspaceState::Moved
                            })
                    });
                    ws.map(|ws| MoveRequest::Done(ws.0))
                }
                Phase::Over => {
                    return Ok(MoveState::Finished(std::mem::take(&mut self.report)));
                }
            };
            if let Some(r) = request {
                self.out = Some(r.clone());
                return Ok(MoveState::Send(r));
            }
            self.phase = match self.phase {
                Phase::Keys => Phase::Register,
                Phase::Register => Phase::Items,
                Phase::Items => Phase::Done,
                _ => self.round_over(),
            };
        }
    }

    /// Applies the answer to the request [`Self::next`] returned.
    pub fn handle(&mut self, vault: &UnlockedVault, resp: MoveResponse) -> Result<(), SyncError> {
        match (self.out.take(), resp) {
            (Some(MoveRequest::List), MoveResponse::List(l)) => self.listed(l),
            (Some(MoveRequest::Pull { since }), MoveResponse::Pull(p)) => {
                self.pulled(vault, since, p)
            }
            (Some(MoveRequest::Push(sent)), MoveResponse::Push(r)) => {
                if sent.items.len() != r.results.len() {
                    return Err(SyncError::Protocol(
                        "a push answer of the wrong length".into(),
                    ));
                }
                if self.phase == Phase::Keys {
                    self.keys_stored(vault, &sent, r)?;
                }
                // An item that was not taken (another device changed it)
                // comes with the next round.
                Ok(())
            }
            (Some(MoveRequest::Register(ws, _)), MoveResponse::Register(r)) => {
                let ws = WorkspaceId(ws);
                match r {
                    Ok(row) => {
                        self.rows.insert(ws, row);
                    }
                    Err(e) if e.code == ErrorCode::WorkspaceTaken => {
                        self.keys.remove(&ws);
                        self.targets.remove(&ws);
                        self.report.new_keys.retain(|(w, ..)| *w != ws);
                        self.report.dropped.push(ws);
                    }
                    Err(e) => return Err(SyncError::Api(e)),
                }
                Ok(())
            }
            (Some(MoveRequest::Done(ws)), MoveResponse::Done(d)) => {
                let ws = WorkspaceId(ws);
                self.asked.insert(ws);
                self.left += d.left;
                self.account_moved = d.account_moved;
                if d.workspace_moved
                    && let Some(r) = self.rows.get_mut(&ws)
                {
                    r.state = WorkspaceState::Moved;
                }
                Ok(())
            }
            _ => Err(SyncError::Protocol("an answer to no request".into())),
        }
    }

    fn listed(&mut self, l: WorkspaceList) -> Result<(), SyncError> {
        self.account_moved = l.moved;
        self.rows = l
            .workspaces
            .into_iter()
            .map(|r| (WorkspaceId(r.id), r))
            .collect();
        let pinned = pin::check(self.pinned.as_ref(), Some(&l.sessions_key.0));
        // Told even when the server can open everything (it sealed the keys
        // again itself): the next hand-over would be refused.
        if let PinState::Changed {
            pinned,
            fingerprint,
            ..
        } = pinned
        {
            return Err(SyncError::SessionsKey(KeyProblem::Changed {
                pinned,
                served: fingerprint,
            }));
        }
        if l.moved
            && self.rows.values().all(|r| r.server_can_open)
            // One made after the account moved may have been cut off.
            && self.all_rows_moved()
            && self.mine.iter().all(|ws| self.rows.contains_key(ws))
        {
            self.report.moved = true;
            self.phase = Phase::Over;
            return Ok(());
        }
        let ask = match pinned {
            PinState::NoKey | PinState::Changed { .. } => {
                return Err(SyncError::SessionsKey(KeyProblem::NoKey));
            }
            PinState::New { key, .. } => {
                self.served = key;
                true
            }
            PinState::Matches { .. } => {
                self.served = self.pinned.expect("matches a pinned key");
                // Agreed to already once something was handed over.
                !l.moved && self.rows.is_empty()
            }
        };
        if ask {
            self.phase = Phase::Ask;
        } else {
            self.start();
        }
        Ok(())
    }

    /// After a lost sessions key the keys held here are handed over again
    /// and nothing else; anything else needs a look at the items.
    fn start(&mut self) {
        for (ws, r) in &self.rows {
            if !r.server_can_open {
                self.targets.insert(*ws);
            }
        }
        let only_keys = self.account_moved
            && self
                .targets
                .iter()
                .all(|ws| self.keys.contains_key(ws) && self.rows.contains_key(ws))
            && self.rows.values().all(|r| r.state == WorkspaceState::Moved);
        self.phase = if only_keys {
            Phase::Register
        } else {
            Phase::Pull { since: 0 }
        };
    }

    fn pulled(
        &mut self,
        vault: &UnlockedVault,
        since: u64,
        page: PullResponse,
    ) -> Result<(), SyncError> {
        let mut last = since;
        for item in page.items {
            if item.revision <= last {
                return Err(SyncError::Protocol("items out of order".into()));
            }
            last = item.revision;
            if item.seal == Seal::Workspace {
                continue;
            }
            let account = ItemKey::Account(vault);
            let (ws, deleted) = peek(account, item.id, item.version, &item.ciphertext.0)?;
            let ws = WorkspaceId(ws);
            if item.id == workspace_key_id(ws) {
                self.take_key(vault, ws, &item)?;
                continue;
            }
            self.old.push(Old {
                item,
                workspace: ws,
                deleted,
            });
        }
        if page.has_more {
            if last == since {
                return Err(SyncError::Protocol(
                    "an empty page with more to come".into(),
                ));
            }
            self.phase = Phase::Pull { since: last };
        } else {
            self.choose_targets();
            self.phase = Phase::Keys;
        }
        Ok(())
    }

    /// The key stored on the server is the workspace's key, whatever this
    /// device holds.
    fn take_key(
        &mut self,
        vault: &UnlockedVault,
        ws: WorkspaceId,
        item: &SyncItem,
    ) -> Result<(), SyncError> {
        let env = open(vault, item.id, item.version, &item.ciphertext.0)?;
        let key = env
            .payload
            .and_then(|p| serde_json::from_value::<WorkspaceKeyRecord>(p).ok())
            .and_then(|r| r.key())
            .filter(|_| env.workspace == ws.0)
            .ok_or_else(|| SyncError::Protocol("a workspace key is damaged".into()))?;
        self.keep_key(ws, key, item.version);
        Ok(())
    }

    fn keep_key(&mut self, ws: WorkspaceId, key: WorkspaceKey, version: u64) {
        self.stored.insert(ws, version);
        let held = self
            .keys
            .get(&ws)
            .is_some_and(|k| k.fingerprint() == key.fingerprint());
        if held {
            return;
        }
        // One of a workspace this device lacks comes with its next pull.
        if self.mine.contains(&ws) {
            self.report.new_keys.retain(|(w, ..)| *w != ws);
            self.report.new_keys.push((ws, key.duplicate(), version));
        }
        self.keys.insert(ws, key);
    }

    /// The workspaces to move: this device's and every other one with
    /// something in it, except the look and those a device deleted.
    fn choose_targets(&mut self) {
        let gone: HashSet<WorkspaceId> = self
            .old
            .iter()
            .filter(|o| o.deleted && o.item.id == workspace_info_id(o.workspace))
            .map(|o| o.workspace)
            .collect();
        self.targets
            .extend(self.old.iter().filter(|o| !o.deleted).map(|o| o.workspace));
        self.targets.remove(&self.look);
        self.targets.retain(|ws| !gone.contains(ws));
        // One another device started on is finished here.
        for (ws, r) in &self.rows {
            let open = r.state == WorkspaceState::Moving || !r.server_can_open;
            if open && self.keys.contains_key(ws) {
                self.targets.insert(*ws);
            }
        }
        for ws in &self.report.dropped {
            self.targets.remove(ws);
        }
    }

    fn keys_to_store(&mut self, vault: &UnlockedVault) -> Option<MoveRequest> {
        let missing: Vec<WorkspaceId> = self
            .targets
            .iter()
            .filter(|ws| !self.stored.contains_key(ws))
            .take(PAGE_MAX_ITEMS)
            .copied()
            .collect();
        let items: Vec<PushItem> = missing
            .into_iter()
            .map(|ws| {
                let key = self.keys.entry(ws).or_insert_with(|| {
                    let key = WorkspaceKey::generate();
                    if self.mine.contains(&ws) {
                        self.report.new_keys.push((ws, key.duplicate(), 1));
                    }
                    key
                });
                let id = workspace_key_id(ws);
                PushItem {
                    id,
                    base_version: 0,
                    version: 1,
                    deleted: false,
                    ciphertext: B64(seal(vault, id, 1, &envelope_of_key(ws, key))),
                    workspace: Some(ws.0),
                    seal: Seal::Account,
                }
            })
            .collect();
        (!items.is_empty()).then_some(MoveRequest::Push(PushRequest { items }))
    }

    fn keys_stored(
        &mut self,
        vault: &UnlockedVault,
        sent: &PushRequest,
        r: PushResponse,
    ) -> Result<(), SyncError> {
        for (item, res) in sent.items.iter().zip(r.results) {
            let ws = WorkspaceId(item.workspace.expect("a key item names its workspace"));
            match res {
                PushResult::Accepted { id, .. } if id == item.id => {
                    self.stored.insert(ws, item.version);
                }
                // Another device's key was first.
                PushResult::Conflict { current } if current.id == item.id => {
                    self.take_key(vault, ws, &current)?;
                }
                PushResult::Rejected { code, .. } => {
                    return Err(SyncError::Api(ApiError {
                        code,
                        message: "the server refused a workspace key".into(),
                        retry_after: None,
                        key_fp: None,
                    }));
                }
                _ => return Err(SyncError::Protocol("a push answer for another item".into())),
            }
        }
        Ok(())
    }

    fn key_to_hand_over(&self) -> Result<Option<MoveRequest>, SyncError> {
        for ws in &self.targets {
            let Some(key) = self.keys.get(ws) else {
                continue;
            };
            let key_fp = key.fingerprint();
            if self
                .rows
                .get(ws)
                .is_some_and(|r| r.server_can_open && r.key_fp == key_fp)
            {
                continue;
            }
            let sealed = seal_workspace_key(&self.served, self.user, ws.0, key.as_bytes())
                .map_err(|_| SyncError::SessionsKey(KeyProblem::Unusable))?;
            return Ok(Some(MoveRequest::Register(
                ws.0,
                RegisterRequest { key_fp, sealed },
            )));
        }
        Ok(None)
    }

    /// The next items sealed again: with their workspace's key; those of no
    /// workspace being moved keep the account key and name their workspace.
    fn items_to_seal(&mut self, vault: &UnlockedVault) -> Result<Option<MoveRequest>, SyncError> {
        let account = ItemKey::Account(vault);
        let mut items = Vec::new();
        let mut bytes = 0;
        while let Some(o) = self.old.last() {
            let (ws, id) = (o.workspace, o.item.id);
            let marker = o.deleted && id == workspace_info_id(ws);
            let key = self
                .keys
                .get(&ws)
                .filter(|_| !marker && self.targets.contains(&ws));
            if key.is_none() && o.item.workspace == Some(ws.0) {
                self.old.pop();
                continue;
            }
            let size = o.item.ciphertext.0.len();
            if items.len() >= PAGE_MAX_ITEMS || (!items.is_empty() && bytes + size > PAGE_MAX_BYTES)
            {
                break;
            }
            bytes += size;
            let version = o.item.version + 1;
            let to = key.map_or(account, |k| ItemKey::Workspace(ws.0, k));
            let ct = &o.item.ciphertext.0;
            let (ct, _) = reseal_raw(account, to, id, o.item.version, version, ct)?;
            items.push(PushItem {
                id,
                base_version: o.item.version,
                version,
                deleted: o.deleted,
                ciphertext: B64(ct),
                workspace: Some(ws.0),
                seal: if key.is_some() {
                    Seal::Workspace
                } else {
                    Seal::Account
                },
            });
            self.old.pop();
        }
        Ok((!items.is_empty()).then_some(MoveRequest::Push(PushRequest { items })))
    }

    fn all_rows_moved(&self) -> bool {
        self.rows.values().all(|r| r.state == WorkspaceState::Moved)
    }

    /// Every workspace was asked about: again while items are left, else over.
    fn round_over(&mut self) -> Phase {
        let left = std::mem::take(&mut self.left);
        self.asked.clear();
        if left > 0 && self.round < MAX_ROUNDS {
            self.round += 1;
            return Phase::Pull { since: 0 };
        }
        let nothing = self.targets.is_empty() && self.rows.is_empty();
        self.report.moved = self.account_moved
            && left == 0
            && self.all_rows_moved()
            && self.report.dropped.is_empty();
        self.report.note = (!self.report.moved && !nothing).then_some(NOT_FINISHED);
        Phase::Over
    }
}

/// Sends a move's requests.
pub trait MoveNet {
    fn send(&self, r: MoveRequest) -> impl Future<Output = Result<MoveResponse, SyncError>>;
}

/// [`MoveNet`] with a signed-in session.
pub struct HubNet<'a, T> {
    pub client: &'a ServerClient<T>,
    pub shared: &'a SharedSession,
}

impl<T: Transport> MoveNet for HubNet<'_, T> {
    async fn send(&self, r: MoveRequest) -> Result<MoveResponse, SyncError> {
        let (client, shared) = (self.client, self.shared);
        Ok(match r {
            MoveRequest::Pull { since } => {
                MoveResponse::Pull(pull_items(client, shared, since).await?)
            }
            MoveRequest::Push(p) => MoveResponse::Push(push_items(client, shared, &p).await?),
            MoveRequest::List => MoveResponse::List(list_workspaces(client, shared).await?),
            MoveRequest::Register(ws, req) => {
                MoveResponse::Register(match register_workspace(client, shared, ws, &req).await {
                    Ok(row) => Ok(row),
                    Err(SyncError::Api(e)) if e.code == ErrorCode::WorkspaceTaken => Err(e),
                    Err(e) => return Err(e),
                })
            }
            MoveRequest::Done(ws) => MoveResponse::Done(workspace_done(client, shared, ws).await?),
        })
    }
}

/// The workspaces the account handed to the server.
pub async fn list_workspaces<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<WorkspaceList, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.list_workspaces(access.expose()).await)
}

/// Hands a workspace's key over.
pub async fn register_workspace<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    ws: Uuid,
    req: &RegisterRequest,
) -> Result<WorkspaceRow, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.register_workspace(access.expose(), ws, req).await)
}

/// Says a workspace's items are all sealed with its key.
pub async fn workspace_done<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    ws: Uuid,
) -> Result<DoneResponse, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.workspace_done(access.expose(), ws).await)
}

/// Removes a workspace from the server with everything in it. Its deletion
/// marker must have been pushed.
pub async fn delete_workspace<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    ws: Uuid,
) -> Result<(), SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.delete_workspace(access.expose(), ws).await)
}

impl<T: Transport> ServerClient<T> {
    pub async fn list_workspaces(&self, access: &str) -> Result<WorkspaceList, SyncError> {
        self.authed(Method::Get, opnterm_proto::paths::WORKSPACES, None, access)
            .await
    }

    pub async fn register_workspace(
        &self,
        access: &str,
        ws: Uuid,
        req: &RegisterRequest,
    ) -> Result<WorkspaceRow, SyncError> {
        let body = serde_json::to_value(req).map_err(|e| SyncError::Protocol(e.to_string()))?;
        self.authed(Method::Put, &path_of(ws), Some(body), access)
            .await
    }

    pub async fn workspace_done(&self, access: &str, ws: Uuid) -> Result<DoneResponse, SyncError> {
        let path = format!("{}/done", path_of(ws));
        self.authed(Method::Post, &path, None, access).await
    }

    pub async fn delete_workspace(&self, access: &str, ws: Uuid) -> Result<(), SyncError> {
        self.authed::<opnterm_proto::Empty>(Method::Delete, &path_of(ws), None, access)
            .await
            .map(|_| ())
    }
}

fn path_of(ws: Uuid) -> String {
    format!("{}/{ws}", opnterm_proto::paths::WORKSPACES)
}
