// SPDX-License-Identifier: GPL-3.0-or-later
//! Changing the vault from the browser.
//!
//! An edit is sealed into the cache's `pending` items at once (ciphertext,
//! like everything kept in the browser) and sent by the sync round the apps
//! use (`opnterm_sync::engine`): [`Live`] is that round's store. So a change
//! made here merges with changes from other devices exactly as theirs do,
//! field by field, and a clash leaves a conflict notice on the device that
//! found it, which can put the losing copy back.
//!
//! Writes keep fields this version does not know (`opnterm_core::json::overlay`),
//! as the apps' writes do.

use crate::cache::{CachedItem, ItemCache};
use crate::view::VaultView;
use opnterm_core::ids::{FolderId, WorkspaceId};
use opnterm_core::json::overlay;
use opnterm_core::model::{Credential, CredentialChoice, Folder, Host, HostSettings, Snippet};
use opnterm_core::network::Network;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::store::{RECORD_FORMAT, RecordKind, StoreError};
use opnterm_core::sync_store::{Applied, ConflictNotice, LocalRecord, RollbackNote, SkippedKinds};
use opnterm_proto::B64;
use opnterm_sync::engine::SyncStore;
use opnterm_sync::{Envelope, SyncError, envelope};
use opnterm_vault::{UnlockedVault, WorkspaceKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use uuid::Uuid;
use zeroize::Zeroizing;

fn corrupt(e: impl std::fmt::Display) -> StoreError {
    StoreError::Corrupt(e.to_string())
}

fn local(
    cache: &ItemCache,
    vault: &UnlockedVault,
    id: Uuid,
    item: &CachedItem,
) -> Result<LocalRecord, StoreError> {
    cache
        .open(vault, id, item)
        .and_then(|e| e.to_local(id, item.version))
        .map_err(corrupt)
}

/// Kept here sealed with the account key; the sync round seals it as its
/// workspace needs.
fn sealed(vault: &UnlockedVault, id: Uuid, version: u64, env: &Envelope) -> CachedItem {
    CachedItem {
        version,
        revision: 0,
        ciphertext: B64(envelope::seal(vault, id, version, env)),
        workspace: Some(env.workspace),
    }
}

/// A conflict notice as kept in the cache (sealed under its own id).
#[derive(Serialize, Deserialize)]
struct StoredNotice {
    workspace: WorkspaceId,
    notice: ConflictNotice,
}

/// A conflict notice, opened.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub id: Uuid,
    pub workspace: WorkspaceId,
    pub notice: ConflictNotice,
}

/// Opens the cache's conflict notices, newest first (unreadable ones are
/// skipped).
pub fn notices(vault: &UnlockedVault, cache: &ItemCache) -> Vec<Notice> {
    let mut out: Vec<Notice> = cache
        .notices
        .iter()
        .filter_map(|(id, ct)| {
            let json = Zeroizing::new(vault.decrypt_item(*id, 1, &ct.0).ok()?);
            let s: StoredNotice = serde_json::from_slice(&json).ok()?;
            Some(Notice {
                id: *id,
                workspace: s.workspace,
                notice: s.notice,
            })
        })
        .collect();
    out.sort_by(|a, b| b.notice.at.cmp(&a.notice.at).then(a.id.cmp(&b.id)));
    out
}

/// The sync round's store: the cache, opened with the vault key.
pub struct Live<'a> {
    pub cache: &'a mut ItemCache,
    pub vault: &'a UnlockedVault,
}

impl Live<'_> {
    /// The changes made here in workspaces `of` picks.
    pub(crate) fn pending_of(
        &self,
        of: impl Fn(Uuid) -> bool,
    ) -> Result<Vec<LocalRecord>, StoreError> {
        (self.cache.pending.iter())
            .filter(|(_, i)| of(i.workspace.unwrap_or_default()))
            .map(|(id, item)| local(self.cache, self.vault, *id, item))
            .collect()
    }
}

/// The account's own stream. Of a shared workspace only the key is in it;
/// the rest has a stream of its own ([`crate::shared`]).
impl SyncStore for Live<'_> {
    fn server_revision(&self) -> Result<u64, StoreError> {
        Ok(self.cache.revision)
    }

    fn skipped(&self) -> Result<Option<SkippedKinds>, StoreError> {
        Ok(self.cache.skipped.clone())
    }

    fn set_skipped(&mut self, skipped: Option<&SkippedKinds>) -> Result<(), StoreError> {
        self.cache.skipped = skipped.filter(|s| !s.kinds.is_empty()).cloned();
        Ok(())
    }

    fn rollback_note(&self) -> Result<RollbackNote, StoreError> {
        Ok(self.cache.rollback.clone())
    }

    fn set_rollback_note(&mut self, note: &RollbackNote) -> Result<(), StoreError> {
        self.cache.rollback = note.clone();
        Ok(())
    }

    fn follow(
        &mut self,
        batch: &[Applied],
        server_revision: u64,
        note: &RollbackNote,
    ) -> Result<Vec<WorkspaceId>, StoreError> {
        let before: std::collections::BTreeSet<Uuid> = self
            .cache
            .items
            .values()
            .filter_map(|i| i.workspace)
            .filter(|ws| !self.cache.shared.contains_key(ws))
            .collect();
        let shared = &self.cache.shared;
        let in_shared = |i: &CachedItem| i.workspace.is_some_and(|ws| shared.contains_key(&ws));
        self.cache.items.retain(|_, i| in_shared(i));
        self.cache.pending.retain(|_, i| in_shared(i));
        self.apply(batch, Some(server_revision))?;
        self.cache.rollback = note.clone();
        Ok(before
            .into_iter()
            .map(WorkspaceId)
            .filter(|ws| !batch.iter().any(|a| a.record.workspace == *ws))
            .collect())
    }

    fn dirty(&self) -> Result<Vec<LocalRecord>, StoreError> {
        let shared = |ws| self.cache.shared.contains_key(&ws);
        let mut out = self.pending_of(|ws| !shared(ws))?;
        let keys = self.pending_of(shared)?;
        out.extend((keys.into_iter()).filter(|r| r.kind == RecordKind::WorkspaceKey));
        Ok(out)
    }

    fn forget(&mut self, _ws: WorkspaceId, id: Uuid) -> Result<(), StoreError> {
        self.cache.pending.remove(&id);
        self.cache.items.remove(&id);
        Ok(())
    }

    fn record(&self, id: Uuid) -> Result<Option<LocalRecord>, StoreError> {
        if let Some(p) = self.cache.pending.get(&id) {
            return local(self.cache, self.vault, id, p).map(Some);
        }
        // A server copy this version cannot read (newer format) is simply
        // replaced by what the server sends now: nothing here changed it.
        Ok(self
            .cache
            .items
            .get(&id)
            .and_then(|i| local(self.cache, self.vault, id, i).ok()))
    }

    fn base(&self, _ws: WorkspaceId, id: Uuid) -> Result<Option<(u64, Vec<u8>)>, StoreError> {
        Ok(self
            .cache
            .items
            .get(&id)
            .map(|i| (i.version, i.ciphertext.0.clone())))
    }

    fn workspace_keys(&self) -> Result<Vec<(WorkspaceId, WorkspaceKey)>, StoreError> {
        Ok(self.cache.workspace_keys(self.vault))
    }

    fn accepts_workspace(&self, _ws: WorkspaceId) -> Result<bool, StoreError> {
        // Every item of the account is the account's: the page holds no
        // other account and no Local workspace.
        Ok(true)
    }

    fn apply(&mut self, batch: &[Applied], server_revision: Option<u64>) -> Result<(), StoreError> {
        let revision = server_revision.unwrap_or(self.cache.revision);
        for a in batch {
            let id = a.record.id;
            self.cache.items.insert(
                id,
                CachedItem {
                    version: a.synced_version,
                    revision,
                    ciphertext: B64(a.base_ciphertext.clone()),
                    workspace: Some(a.record.workspace.0),
                },
            );
            // A push answer: a change made here meanwhile stays pending.
            if let Some(v) = a.only_if_version
                && self.cache.pending.get(&id).is_some_and(|p| p.version != v)
            {
                continue;
            }
            if a.record.version == a.synced_version {
                self.cache.pending.remove(&id);
            } else {
                // Merged with the server's copy: still to be pushed.
                let env = Envelope::from_local(&a.record).map_err(corrupt)?;
                let item = sealed(self.vault, id, a.record.version, &env);
                self.cache.pending.insert(id, item);
            }
        }
        if let Some(r) = server_revision {
            self.cache.revision = r;
        }
        Ok(())
    }

    fn save_conflict(
        &mut self,
        workspace: WorkspaceId,
        notice: &ConflictNotice,
    ) -> Result<(), StoreError> {
        let id = Uuid::new_v4();
        let json = Zeroizing::new(
            serde_json::to_vec(&StoredNotice {
                workspace,
                notice: notice.clone(),
            })
            .map_err(corrupt)?,
        );
        self.cache
            .notices
            .insert(id, B64(self.vault.encrypt_item(id, 1, &json)));
        Ok(())
    }
}

/// A change to the vault, made in the page.
#[derive(Clone, Debug)]
pub enum Change {
    Host(Box<Host>),
    Folder(Box<Folder>),
    Credential(Box<Credential>),
    Snippet(Box<Snippet>),
    /// A script in the library (#18).
    Script(Box<opnterm_core::scripts::Script>),
    /// A backup destination (#21; never a folder, which is per device).
    Destination(Box<opnterm_core::destinations::Destination>),
    /// A WireGuard network from an imported file (never a device's key).
    Network(Box<Network>),
    KnownHost(WorkspaceId, KnownHostEntry),
    /// The workspace's defaults (what folders and hosts inherit).
    Defaults(WorkspaceId, Box<HostSettings>),
    /// The workspace's defaults for one device type (`None`: every host).
    /// The other types' stay as they are when it is saved.
    DefaultsFor(WorkspaceId, Option<String>, Box<HostSettings>),
    /// A host, credential or snippet.
    Delete(WorkspaceId, Uuid),
    /// A folder with every folder and host inside it.
    DeleteFolder(WorkspaceId, FolderId),
    /// Puts a conflict notice's losing copy back (it then syncs).
    Restore(Uuid),
    /// Drops a conflict notice.
    Dismiss(Uuid),
    /// A new, named workspace (an account made on the web page gets its
    /// first one this way).
    NewWorkspace(WorkspaceId, String),
    /// A workspace's new name; it syncs to every device (#96).
    RenameWorkspace(WorkspaceId, String),
    /// A workspace with everything in it: every record and then its name
    /// are deleted, so every device of the account removes it, as the
    /// apps delete a server workspace (#96).
    DeleteWorkspace(WorkspaceId),
    /// The account's look (#112): theme, accent, terminal theme.
    Look(Box<opnterm_core::look::Look>),
}

/// What went wrong with a change, in the user's words.
pub type ChangeError = String;

fn check_ws(view: &VaultView, ws: WorkspaceId, of: WorkspaceId) -> Result<(), ChangeError> {
    if ws != of {
        return Err("it belongs to another workspace".into());
    }
    if view.workspace(ws).is_none() {
        return Err("its workspace is not in this account".into());
    }
    Ok(())
}

fn check_settings(view: &VaultView, ws: WorkspaceId, s: &HostSettings) -> Result<(), ChangeError> {
    match &s.credential {
        CredentialChoice::Own(c) => check_ws(view, ws, c.workspace),
        _ => Ok(()),
    }
}

/// The person's role in a shared workspace may not allow changes.
fn check_role(cache: &ItemCache, ws: WorkspaceId) -> Result<(), ChangeError> {
    if cache.can_edit(ws) {
        Ok(())
    } else {
        Err(opnterm_proto::sharing::READ_ONLY.into())
    }
}

/// Applies `change` to the cache (as a pending change). `view` is the
/// vault as the page shows it, for the checks and to find what a folder
/// holds.
pub fn apply(
    cache: &mut ItemCache,
    vault: &UnlockedVault,
    view: &VaultView,
    change: Change,
    now_ms: i64,
) -> Result<(), ChangeError> {
    let put = |cache: &mut ItemCache, ws: WorkspaceId, kind: RecordKind, id: Uuid, v: Value| {
        check_role(cache, ws)?;
        save(cache, vault, ws, kind, id, v, now_ms)
    };
    match change {
        Change::Look(l) => {
            let ws = opnterm_core::look::account_look_workspace(opnterm_core::ids::AccountId(
                cache.user,
            ));
            if view.look.as_ref() == Some(&*l) {
                return Ok(());
            }
            put(
                cache,
                ws,
                RecordKind::Look,
                opnterm_core::look::look_id(ws),
                json(&*l)?,
            )
        }
        Change::Host(h) => {
            check_ws(view, h.workspace, h.workspace)?;
            check_settings(view, h.workspace, &h.settings)?;
            put(cache, h.workspace, RecordKind::Host, h.id.0, json(&*h)?)
        }
        Change::Folder(f) => {
            check_ws(view, f.workspace, f.workspace)?;
            check_settings(view, f.workspace, &f.defaults)?;
            if f.parent
                .is_some_and(|p| p == f.id || ancestors(view, f.workspace, p).contains(&f.id))
            {
                return Err("a folder cannot go inside itself".into());
            }
            put(cache, f.workspace, RecordKind::Folder, f.id.0, json(&*f)?)
        }
        Change::Credential(c) => {
            check_ws(view, c.workspace, c.workspace)?;
            put(
                cache,
                c.workspace,
                RecordKind::Credential,
                c.id.0,
                json(&*c)?,
            )
        }
        Change::Snippet(s) => {
            check_ws(view, s.workspace, s.workspace)?;
            put(cache, s.workspace, RecordKind::Snippet, s.id.0, json(&*s)?)
        }
        Change::Script(s) => {
            check_ws(view, s.workspace, s.workspace)?;
            opnterm_core::scripts::check(&s).map_err(|e| e.to_string())?;
            put(cache, s.workspace, RecordKind::Script, s.id.0, json(&*s)?)
        }
        Change::Destination(d) => {
            check_ws(view, d.workspace, d.workspace)?;
            if matches!(d.place, opnterm_core::destinations::Place::Folder { .. }) {
                return Err("A folder destination is kept on a device.".into());
            }
            opnterm_core::destinations::check(&d)?;
            put(
                cache,
                d.workspace,
                RecordKind::Destination,
                d.id.0,
                json(&*d)?,
            )
        }
        Change::Network(n) => {
            check_ws(view, n.workspace, n.workspace)?;
            put(cache, n.workspace, RecordKind::Network, n.id.0, json(&*n)?)
        }
        Change::KnownHost(ws, k) => {
            check_ws(view, ws, ws)?;
            if !cache.can_edit(ws) {
                // Trusted for this one connection only.
                return Ok(());
            }
            // A replaced key updates the record of its host, port and key
            // type (as the apps do); a new one gets a random id.
            let id = known_host_id(cache, vault, ws, &k).unwrap_or_else(Uuid::new_v4);
            put(cache, ws, RecordKind::KnownHost, id, json(&k)?)
        }
        Change::NewWorkspace(ws, name) => {
            let name = opnterm_core::workspace_names::validate_workspace_name(&name)
                .map_err(name_error)?;
            if view.workspace(ws).is_some() {
                return Err("that workspace exists already".into());
            }
            let info = opnterm_core::repo::WorkspaceInfo { name };
            let id = opnterm_core::repo::workspace_info_id(ws);
            put(cache, ws, RecordKind::WorkspaceInfo, id, json(&info)?)
        }
        Change::RenameWorkspace(ws, name) => {
            check_ws(view, ws, ws)?;
            let name = opnterm_core::workspace_names::validate_workspace_name(&name)
                .map_err(name_error)?;
            if view.workspace(ws).is_some_and(|w| w.name() == name) {
                return Ok(());
            }
            let info = opnterm_core::repo::WorkspaceInfo { name };
            let id = opnterm_core::repo::workspace_info_id(ws);
            put(cache, ws, RecordKind::WorkspaceInfo, id, json(&info)?)
        }
        Change::DeleteWorkspace(ws) => {
            check_ws(view, ws, ws)?;
            if cache.shared.contains_key(&ws.0) {
                return Err("a shared workspace is deleted, or left, on its Members page".into());
            }
            let info = opnterm_core::repo::workspace_info_id(ws);
            let key = opnterm_core::workspace_key::workspace_key_id(ws);
            let ids: std::collections::BTreeSet<Uuid> = cache
                .items
                .keys()
                .chain(cache.pending.keys())
                .copied()
                .filter(|id| *id != info && *id != key)
                .collect();
            for id in ids {
                let ours = cache
                    .current(&id)
                    .and_then(|item| cache.open(vault, id, item).ok())
                    .is_some_and(|env| env.workspace == ws.0 && !env.deleted);
                if ours {
                    delete(cache, vault, ws, id, now_ms)?;
                }
            }
            // The name last, as the apps do.
            delete(cache, vault, ws, info, now_ms)
        }
        Change::Defaults(ws, d) => {
            check_ws(view, ws, ws)?;
            check_settings(view, ws, &d)?;
            put(cache, ws, RecordKind::WorkspaceDefaults, ws.0, json(&*d)?)
        }
        Change::DefaultsFor(ws, kind, d) => {
            check_ws(view, ws, ws)?;
            check_settings(view, ws, &d)?;
            let now = view
                .workspace(ws)
                .map(|w| w.workspace_ref().defaults.clone())
                .unwrap_or_default();
            let all = opnterm_core::inherit::with_defaults_for(&now, kind.as_deref(), *d);
            put(cache, ws, RecordKind::WorkspaceDefaults, ws.0, json(&all)?)
        }
        Change::Delete(ws, id) => {
            check_ws(view, ws, ws)?;
            delete(cache, vault, ws, id, now_ms)
        }
        Change::DeleteFolder(ws, folder) => {
            check_ws(view, ws, ws)?;
            let w = view.workspace(ws).expect("checked above");
            let folders: HashSet<FolderId> = w
                .folders
                .iter()
                .filter(|f| f.id == folder || ancestors(view, ws, f.id).contains(&folder))
                .map(|f| f.id)
                .collect();
            for h in w
                .hosts
                .iter()
                .filter(|h| h.folder.is_some_and(|f| folders.contains(&f)))
            {
                delete(cache, vault, ws, h.id.0, now_ms)?;
            }
            for f in folders {
                delete(cache, vault, ws, f.0, now_ms)?;
            }
            Ok(())
        }
        Change::Restore(id) => {
            let n = notices(vault, cache)
                .into_iter()
                .find(|n| n.id == id)
                .ok_or("that notice is gone")?;
            check_role(cache, n.workspace)?;
            let kind = RecordKind::parse(&n.notice.kind)
                .filter(|k| k.is_synced())
                .ok_or("it is of a kind this version cannot restore")?;
            if n.notice.lost_payload.is_null() {
                delete(cache, vault, n.workspace, n.notice.record_id, now_ms)?;
            } else {
                save(
                    cache,
                    vault,
                    n.workspace,
                    kind,
                    n.notice.record_id,
                    n.notice.lost_payload,
                    now_ms,
                )?;
            }
            cache.notices.remove(&id);
            Ok(())
        }
        Change::Dismiss(id) => {
            cache.notices.remove(&id);
            Ok(())
        }
    }
}

/// What is wrong with a workspace name, in the words of a change error.
fn name_error(e: opnterm_core::workspace_names::NameError) -> ChangeError {
    use opnterm_core::workspace_names::NameError;
    match e {
        NameError::Empty => "the workspace needs a name".into(),
        NameError::TooLong => "a workspace name has at most 64 characters".into(),
        NameError::BadCharacter => "a workspace name cannot hold control characters".into(),
    }
}

fn json<T: Serialize>(v: &T) -> Result<Value, ChangeError> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// The folders above `start` (its parent first), bounded so a cycle ends.
fn ancestors(view: &VaultView, ws: WorkspaceId, start: FolderId) -> Vec<FolderId> {
    let Some(w) = view.workspace(ws) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut cur = w
        .folders
        .iter()
        .find(|f| f.id == start)
        .and_then(|f| f.parent);
    while let Some(id) = cur {
        if out.contains(&id) || out.len() > w.folders.len() {
            break;
        }
        out.push(id);
        cur = w.folders.iter().find(|f| f.id == id).and_then(|f| f.parent);
    }
    out
}

/// The record in `ws` that keeps the key of `k`'s host, port and key type.
fn known_host_id(
    cache: &ItemCache,
    vault: &UnlockedVault,
    ws: WorkspaceId,
    k: &KnownHostEntry,
) -> Option<Uuid> {
    let ids: HashSet<Uuid> = cache
        .items
        .keys()
        .chain(cache.pending.keys())
        .copied()
        .collect();
    ids.into_iter().find(|id| {
        let Some(env) = cache
            .current(id)
            .and_then(|i| cache.open(vault, *id, i).ok())
        else {
            return false;
        };
        env.workspace == ws.0
            && !env.deleted
            && RecordKind::parse(&env.kind) == Some(RecordKind::KnownHost)
            && env
                .payload
                .and_then(|p| serde_json::from_value::<KnownHostEntry>(p).ok())
                .is_some_and(|e| {
                    e.host.eq_ignore_ascii_case(&k.host)
                        && e.port == k.port
                        && e.algorithm == k.algorithm
                })
    })
}

fn readable(
    cache: &ItemCache,
    vault: &UnlockedVault,
    id: Uuid,
    item: &CachedItem,
) -> Result<Envelope, ChangeError> {
    cache.open(vault, id, item).map_err(|e| match e {
        SyncError::NewerFormat { .. } => {
            "it was saved by a newer OpnTerm; update the app that serves this page".to_string()
        }
        _ => "it could not be read".to_string(),
    })
}

/// Writes one record as a pending change, keeping the fields of the copy
/// this page has that `value` does not know.
pub(crate) fn save(
    cache: &mut ItemCache,
    vault: &UnlockedVault,
    ws: WorkspaceId,
    kind: RecordKind,
    id: Uuid,
    value: Value,
    now_ms: i64,
) -> Result<(), ChangeError> {
    let (version, payload) = match cache.current(&id) {
        Some(item) => {
            let env = readable(cache, vault, id, item)?;
            if env.workspace != ws.0 || env.kind != kind.as_str() {
                return Err("its id belongs to another item".into());
            }
            let payload = match &env.payload {
                Some(old) => overlay(old, value),
                None => value,
            };
            (item.version + 1, payload)
        }
        None => (1, value),
    };
    let env = Envelope {
        workspace: ws.0,
        kind: kind.as_str().to_string(),
        format: RECORD_FORMAT,
        deleted: false,
        updated_at_ms: now_ms,
        payload: Some(payload),
    };
    cache.pending.insert(id, sealed(vault, id, version, &env));
    Ok(())
}

/// Deletes one record: a tombstone to push, or nothing at all for a record
/// the server never had.
fn delete(
    cache: &mut ItemCache,
    vault: &UnlockedVault,
    ws: WorkspaceId,
    id: Uuid,
    now_ms: i64,
) -> Result<(), ChangeError> {
    check_role(cache, ws)?;
    if !cache.items.contains_key(&id) {
        cache.pending.remove(&id);
        return Ok(());
    }
    let item = cache.current(&id).expect("the server has it");
    let env = readable(cache, vault, id, item)?;
    if env.workspace != ws.0 {
        return Err("it belongs to another workspace".into());
    }
    if env.deleted {
        return Ok(());
    }
    let version = item.version + 1;
    let tomb = Envelope {
        deleted: true,
        payload: None,
        updated_at_ms: now_ms,
        format: RECORD_FORMAT,
        ..env
    };
    cache.pending.insert(id, sealed(vault, id, version, &tomb));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::{CredentialId, HostId, SnippetId};
    use opnterm_core::model::{CredentialKind, Protocol, SortMode};
    use opnterm_core::order::OrderKey;
    use opnterm_core::repo::{WorkspaceInfo, workspace_info_id};
    use opnterm_proto::{ErrorCode, PullResponse, PushRequest, PushResponse, PushResult, SyncItem};
    use opnterm_sync::{NetRequest, NetResponse, Round, RoundReport};
    use opnterm_vault::{KdfParams, create_server_vault};
    use std::collections::BTreeMap;

    /// A server that stores in order and answers a stale base with the
    /// copy it holds (as the real one does).
    #[derive(Default)]
    struct Server {
        items: BTreeMap<Uuid, (u64, u64, Vec<u8>)>,
        revision: u64,
    }

    impl Server {
        fn answer(&mut self, req: NetRequest) -> NetResponse {
            match req {
                NetRequest::Pull { since } => {
                    let mut items: Vec<SyncItem> = self
                        .items
                        .iter()
                        .filter(|(_, (_, r, _))| *r > since)
                        .map(|(id, (v, r, c))| SyncItem {
                            id: *id,
                            version: *v,
                            revision: *r,
                            ciphertext: B64(c.clone()),
                            workspace: None,
                            seal: opnterm_proto::Seal::Account,
                        })
                        .collect();
                    items.sort_by_key(|i| i.revision);
                    NetResponse::Pull(PullResponse {
                        items,
                        server_revision: self.revision,
                        has_more: false,
                        rolled_back: None,
                    })
                }
                NetRequest::Push(PushRequest { items }) => {
                    let mut results = Vec::new();
                    for i in items {
                        let held = self.items.get(&i.id).map(|(v, ..)| *v).unwrap_or(0);
                        if held != i.base_version {
                            let (v, r, c) = self.items[&i.id].clone();
                            results.push(PushResult::Conflict {
                                current: SyncItem {
                                    id: i.id,
                                    version: v,
                                    revision: r,
                                    ciphertext: B64(c),
                                    workspace: None,
                                    seal: opnterm_proto::Seal::Account,
                                },
                            });
                            continue;
                        }
                        if i.ciphertext.0.is_empty() {
                            results.push(PushResult::Rejected {
                                id: i.id,
                                code: ErrorCode::BadRequest,
                            });
                            continue;
                        }
                        self.revision += 1;
                        self.items
                            .insert(i.id, (i.version, self.revision, i.ciphertext.0));
                        results.push(PushResult::Accepted {
                            id: i.id,
                            revision: self.revision,
                        });
                    }
                    NetResponse::Push(PushResponse {
                        results,
                        server_revision: self.revision,
                    })
                }
            }
        }
    }

    struct Device {
        cache: ItemCache,
    }

    impl Device {
        fn new() -> Self {
            Device {
                cache: ItemCache::new(Uuid::nil()),
            }
        }

        fn round(&mut self, vault: &UnlockedVault, s: &mut Server) -> RoundReport {
            let mut round = Round::new();
            let mut live = Live {
                cache: &mut self.cache,
                vault,
            };
            while let Some(req) = round.next(&mut live, vault).unwrap() {
                let resp = s.answer(req);
                round.handle(&mut live, vault, resp).unwrap();
            }
            round.into_report()
        }

        fn view(&self, vault: &UnlockedVault) -> VaultView {
            VaultView::decrypt(vault, &self.cache, "https://s")
        }

        fn change(&mut self, vault: &UnlockedVault, c: Change, at: i64) -> Result<(), String> {
            let view = self.view(vault);
            apply(&mut self.cache, vault, &view, c, at)
        }
    }

    fn vault() -> UnlockedVault {
        let kdf = KdfParams {
            m_kib: 64,
            t: 1,
            p: 1,
        };
        create_server_vault("pw", kdf).unwrap().0
    }

    const WS: WorkspaceId = WorkspaceId(Uuid::from_u128(0xa000));

    fn host(n: u128, name: &str) -> Host {
        Host {
            id: HostId(Uuid::from_u128(n)),
            workspace: WS,
            folder: None,
            name: name.into(),
            protocol: Protocol::Ssh,
            address: format!("{name}.lan"),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        }
    }

    /// A device that pulled a workspace (named, so it shows).
    fn seeded(vault: &UnlockedVault, s: &mut Server) -> Device {
        let mut d = Device::new();
        let env = Envelope {
            workspace: WS.0,
            kind: RecordKind::WorkspaceInfo.as_str().into(),
            format: RECORD_FORMAT,
            deleted: false,
            updated_at_ms: 1,
            payload: Some(
                serde_json::to_value(WorkspaceInfo {
                    name: "Home".into(),
                })
                .unwrap(),
            ),
        };
        let id = workspace_info_id(WS);
        s.revision += 1;
        s.items
            .insert(id, (1, s.revision, envelope::seal(vault, id, 1, &env)));
        d.round(vault, s);
        d
    }

    #[test]
    fn a_replaced_host_key_updates_its_record() {
        let v = vault();
        let mut s = Server::default();
        let mut d = seeded(&v, &mut s);
        let key = |host: &str, alg: &str, fp: &str| KnownHostEntry {
            host: host.into(),
            port: 22,
            algorithm: alg.into(),
            fingerprint_sha256: fp.into(),
        };
        d.change(
            &v,
            Change::KnownHost(WS, key("box.lan", "ssh-ed25519", "SHA256:old")),
            1,
        )
        .unwrap();
        d.change(
            &v,
            Change::KnownHost(WS, key("box.lan", "ssh-rsa", "SHA256:rsa")),
            2,
        )
        .unwrap();
        d.round(&v, &mut s);
        // The changed key, from another device's spelling of the host.
        d.change(
            &v,
            Change::KnownHost(WS, key("BOX.lan", "ssh-ed25519", "SHA256:new")),
            3,
        )
        .unwrap();
        d.round(&v, &mut s);
        let mut known: Vec<String> = d.view(&v).workspaces[0]
            .known_hosts
            .iter()
            .map(|k| format!("{} {}", k.algorithm, k.fingerprint_sha256))
            .collect();
        known.sort();
        assert_eq!(known, ["ssh-ed25519 SHA256:new", "ssh-rsa SHA256:rsa"]);
    }

    #[test]
    fn new_workspace_shows_and_takes_hosts() {
        let v = vault();
        let mut d = Device::new();
        assert!(d.view(&v).workspaces.is_empty());
        // A host needs its workspace first.
        assert!(
            d.change(&v, Change::Host(Box::new(host(1, "a"))), 1)
                .is_err()
        );
        assert!(
            d.change(&v, Change::NewWorkspace(WS, "  ".into()), 1)
                .is_err()
        );
        // The same rules as a rename: at most 64 characters, no control
        // characters.
        assert!(
            d.change(&v, Change::NewWorkspace(WS, "x".repeat(65)), 1)
                .is_err()
        );
        assert!(
            d.change(&v, Change::NewWorkspace(WS, "a\tb".into()), 1)
                .is_err()
        );
        d.change(&v, Change::NewWorkspace(WS, "me@example.net".into()), 1)
            .unwrap();
        let view = d.view(&v);
        assert_eq!(view.workspaces.len(), 1);
        assert_eq!(view.workspaces[0].name(), "me@example.net");
        assert!(
            d.change(&v, Change::NewWorkspace(WS, "again".into()), 2)
                .is_err()
        );
        d.change(&v, Change::Host(Box::new(host(1, "a"))), 3)
            .unwrap();
        assert_eq!(d.view(&v).workspaces[0].hosts.len(), 1);
    }

    #[test]
    fn a_workspace_renamed_and_deleted_on_the_web_reaches_another_device() {
        let v = vault();
        let mut s = Server::default();
        let mut a = seeded(&v, &mut s);
        let mut b = seeded(&v, &mut s);
        a.change(&v, Change::Host(Box::new(host(1, "nas"))), 10)
            .unwrap();
        a.round(&v, &mut s);
        b.round(&v, &mut s);

        assert!(
            a.change(&v, Change::RenameWorkspace(WS, " ".into()), 11)
                .is_err()
        );
        let long = "x".repeat(65);
        assert!(a.change(&v, Change::RenameWorkspace(WS, long), 11).is_err());
        a.change(&v, Change::RenameWorkspace(WS, "  Office ".into()), 11)
            .unwrap();
        assert_eq!(a.view(&v).workspaces[0].name(), "Office");
        a.round(&v, &mut s);
        b.round(&v, &mut s);
        assert_eq!(b.view(&v).workspaces[0].name(), "Office");
        // The rename kept the hosts.
        assert_eq!(b.view(&v).workspaces[0].hosts.len(), 1);

        // A host added on b, not pushed yet, goes with the workspace too.
        b.change(&v, Change::Host(Box::new(host(2, "web"))), 12)
            .unwrap();
        b.change(&v, Change::DeleteWorkspace(WS), 13).unwrap();
        assert!(b.view(&v).workspaces.is_empty());
        b.round(&v, &mut s);
        a.round(&v, &mut s);
        assert!(a.view(&v).workspaces.is_empty());
        assert!(a.cache.pending.is_empty() && b.cache.pending.is_empty());
        // Gone: nothing more to change in it.
        assert!(a.change(&v, Change::DeleteWorkspace(WS), 14).is_err());
    }

    #[test]
    fn a_workspace_made_and_deleted_before_a_sync_leaves_nothing() {
        let v = vault();
        let mut s = Server::default();
        let mut d = seeded(&v, &mut s);
        let other = WorkspaceId(Uuid::from_u128(0xb000));
        d.change(&v, Change::NewWorkspace(other, "Lab".into()), 1)
            .unwrap();
        assert_eq!(d.view(&v).workspaces.len(), 2);
        d.change(&v, Change::DeleteWorkspace(other), 2).unwrap();
        assert_eq!(d.view(&v).workspaces.len(), 1);
        assert!(d.cache.pending.is_empty());
        // Home was not touched.
        assert_eq!(d.view(&v).workspaces[0].name(), "Home");
    }

    #[test]
    fn edits_push_and_reach_another_device() {
        let v = vault();
        let mut s = Server::default();
        let mut a = seeded(&v, &mut s);
        let mut b = seeded(&v, &mut s);
        a.change(&v, Change::Host(Box::new(host(1, "nas"))), 10)
            .unwrap();
        // Shown at once, before any sync.
        assert_eq!(a.view(&v).workspaces[0].hosts[0].name, "nas");
        assert_eq!(a.cache.pending.len(), 1);
        let r = a.round(&v, &mut s);
        assert_eq!(r.pushed, 1);
        assert!(a.cache.pending.is_empty());
        b.round(&v, &mut s);
        assert_eq!(b.view(&v).workspaces[0].hosts[0].address, "nas.lan");

        // A delete reaches b too.
        b.change(&v, Change::Delete(WS, Uuid::from_u128(1)), 20)
            .unwrap();
        assert!(b.view(&v).workspaces[0].hosts.is_empty());
        b.round(&v, &mut s);
        a.round(&v, &mut s);
        assert!(a.view(&v).workspaces[0].hosts.is_empty());
    }

    #[test]
    fn different_fields_merge_and_the_same_field_leaves_a_notice() {
        let v = vault();
        let mut s = Server::default();
        let mut a = seeded(&v, &mut s);
        let mut b = seeded(&v, &mut s);
        a.change(&v, Change::Host(Box::new(host(1, "nas"))), 10)
            .unwrap();
        a.round(&v, &mut s);
        b.round(&v, &mut s);

        // a renames, b changes the address: both stay.
        let mut ha = host(1, "nas-renamed");
        ha.address = "nas.lan".into();
        let mut hb = host(1, "nas");
        hb.address = "10.0.0.9".into();
        a.change(&v, Change::Host(Box::new(ha)), 20).unwrap();
        b.change(&v, Change::Host(Box::new(hb)), 21).unwrap();
        a.round(&v, &mut s);
        let r = b.round(&v, &mut s);
        assert_eq!(r.conflicts, 0);
        a.round(&v, &mut s);
        for d in [&a, &b] {
            let h = &d.view(&v).workspaces[0].hosts[0];
            assert_eq!(
                (h.name.as_str(), h.address.as_str()),
                ("nas-renamed", "10.0.0.9")
            );
        }

        // Both rename: the later edit wins; the device that found the clash
        // keeps a notice, and Restore puts its copy back.
        a.change(
            &v,
            Change::Host(Box::new(Host {
                name: "from-a".into(),
                ..a.view(&v).workspaces[0].hosts[0].clone()
            })),
            30,
        )
        .unwrap();
        b.change(
            &v,
            Change::Host(Box::new(Host {
                name: "from-b".into(),
                ..b.view(&v).workspaces[0].hosts[0].clone()
            })),
            40,
        )
        .unwrap();
        a.round(&v, &mut s);
        let r = b.round(&v, &mut s);
        assert_eq!(r.conflicts, 1);
        assert_eq!(b.view(&v).workspaces[0].hosts[0].name, "from-b");
        let n = notices(&v, &b.cache);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].workspace, WS);
        assert_eq!(n[0].notice.lost_payload["name"], "from-a");
        b.change(&v, Change::Restore(n[0].id), 50).unwrap();
        assert!(b.cache.notices.is_empty());
        b.round(&v, &mut s);
        a.round(&v, &mut s);
        assert_eq!(a.view(&v).workspaces[0].hosts[0].name, "from-a");
    }

    #[test]
    fn unknown_fields_survive_a_web_edit() {
        let v = vault();
        let mut s = Server::default();
        let mut d = seeded(&v, &mut s);
        // A newer app stored the host with a field this one does not know.
        let mut json = serde_json::to_value(host(1, "nas")).unwrap();
        json["from_the_future"] = serde_json::json!({"x": 1});
        json["settings"]["also_new"] = serde_json::json!(true);
        let env = Envelope {
            workspace: WS.0,
            kind: "host".into(),
            format: RECORD_FORMAT,
            deleted: false,
            updated_at_ms: 1,
            payload: Some(json),
        };
        let id = Uuid::from_u128(1);
        s.revision += 1;
        s.items
            .insert(id, (1, s.revision, envelope::seal(&v, id, 1, &env)));
        d.round(&v, &mut s);
        let mut h = d.view(&v).workspaces[0].hosts[0].clone();
        h.name = "renamed".into();
        d.change(&v, Change::Host(Box::new(h)), 5).unwrap();
        d.round(&v, &mut s);
        let (ver, _, ct) = s.items[&id].clone();
        let back = envelope::open(&v, id, ver, &ct).unwrap().payload.unwrap();
        assert_eq!(back["name"], "renamed");
        assert_eq!(back["from_the_future"]["x"], 1);
        assert_eq!(back["settings"]["also_new"], true);
    }

    #[test]
    fn folders_credentials_snippets_and_defaults() {
        let v = vault();
        let mut s = Server::default();
        let mut d = seeded(&v, &mut s);
        let folder = |n: u128, parent: Option<u128>| Folder {
            id: FolderId(Uuid::from_u128(n)),
            workspace: WS,
            parent: parent.map(|p| FolderId(Uuid::from_u128(p))),
            name: format!("f{n}"),
            sort_mode: SortMode::Custom,
            order_key: OrderKey::first(),
            defaults: HostSettings::default(),
        };
        d.change(&v, Change::Folder(Box::new(folder(1, None))), 1)
            .unwrap();
        d.change(&v, Change::Folder(Box::new(folder(2, Some(1)))), 1)
            .unwrap();
        // Not into itself, nor below its own child.
        assert!(
            d.change(&v, Change::Folder(Box::new(folder(1, Some(2)))), 1)
                .is_err()
        );
        assert!(
            d.change(&v, Change::Folder(Box::new(folder(1, Some(1)))), 1)
                .is_err()
        );
        let mut h = host(10, "inner");
        h.folder = Some(FolderId(Uuid::from_u128(2)));
        d.change(&v, Change::Host(Box::new(h)), 1).unwrap();
        d.change(&v, Change::Host(Box::new(host(11, "outer"))), 1)
            .unwrap();
        let cred = Credential {
            notes: String::new(),
            id: CredentialId(Uuid::from_u128(20)),
            workspace: WS,
            name: "Admin".into(),
            username: "root".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: "pw".into(),
            },
        };
        d.change(&v, Change::Credential(Box::new(cred.clone())), 1)
            .unwrap();
        let defaults = HostSettings {
            credential: CredentialChoice::Saved(cred.id),
            ..HostSettings::default()
        };
        d.change(&v, Change::Defaults(WS, Box::new(defaults)), 1)
            .unwrap();
        let sn = Snippet {
            save_output: false,
            hosts: Vec::new(),
            id: SnippetId(Uuid::from_u128(30)),
            workspace: WS,
            name: "uptime".into(),
            body: "uptime".into(),
            profile: None,
            order_key: OrderKey::first(),
            folder: String::new(),
        };
        d.change(&v, Change::Snippet(Box::new(sn)), 1).unwrap();
        // A host of another workspace is refused.
        let mut other = host(12, "x");
        other.workspace = WorkspaceId(Uuid::from_u128(0xb));
        assert!(d.change(&v, Change::Host(Box::new(other)), 1).is_err());
        let r = d.round(&v, &mut s);
        assert_eq!(r.pushed, 7);

        let fresh = {
            let mut f = Device::new();
            f.round(&v, &mut s);
            f
        };
        let w = &fresh.view(&v).workspaces[0];
        assert_eq!(
            (
                w.folders.len(),
                w.hosts.len(),
                w.credentials.len(),
                w.snippets.len()
            ),
            (2, 2, 1, 1)
        );
        assert_eq!(
            w.workspace_ref().defaults.credential,
            CredentialChoice::Saved(cred.id)
        );

        // Deleting the top folder takes the folder inside it and its host.
        d.change(
            &v,
            Change::DeleteFolder(WS, FolderId(Uuid::from_u128(1))),
            2,
        )
        .unwrap();
        let w = &d.view(&v).workspaces[0];
        assert!(w.folders.is_empty());
        assert_eq!(w.hosts.len(), 1);
        assert_eq!(d.round(&v, &mut s).pushed, 3);
    }

    #[test]
    fn a_record_made_and_deleted_here_never_reaches_the_server() {
        let v = vault();
        let mut s = Server::default();
        let mut d = seeded(&v, &mut s);
        d.change(&v, Change::Host(Box::new(host(1, "temp"))), 1)
            .unwrap();
        d.change(&v, Change::Delete(WS, Uuid::from_u128(1)), 2)
            .unwrap();
        assert!(d.cache.pending.is_empty());
        assert_eq!(d.round(&v, &mut s).pushed, 0);
    }

    #[test]
    fn pending_changes_and_notices_are_sealed_and_kept() {
        let v = vault();
        let mut s = Server::default();
        let mut d = seeded(&v, &mut s);
        let mut h = host(1, "secret-name");
        h.settings.credential = CredentialChoice::Own(Box::new(Credential {
            notes: String::new(),
            id: CredentialId(Uuid::from_u128(2)),
            workspace: WS,
            name: String::new(),
            username: "u".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: "hunter2".into(),
            },
        }));
        d.change(&v, Change::Host(Box::new(h)), 1).unwrap();
        let json = d.cache.to_json();
        assert!(!json.contains("secret-name") && !json.contains("hunter2"));
        let back = ItemCache::from_json(&json, Uuid::nil()).unwrap();
        assert_eq!(back.pending.len(), 1);
        assert_eq!(
            VaultView::decrypt(&v, &back, "https://s").workspaces[0].hosts[0].name,
            "secret-name"
        );
        // An older cache (before W4) still loads.
        let old =
            r#"{"format":1,"user":"00000000-0000-0000-0000-000000000000","revision":3,"items":{}}"#;
        assert_eq!(ItemCache::from_json(old, Uuid::nil()).unwrap().revision, 3);
    }

    /// A workspace with a key of its own: what the page changes in it goes
    /// out sealed with that key, and deleting the workspace leaves its key
    /// alone (the rest needs it).
    #[test]
    fn edits_in_a_moved_workspace_use_its_key() {
        use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
        use opnterm_proto::Seal;
        use opnterm_sync::envelope::ItemKey;
        let v = vault();
        let mut d = seeded(&v, &mut Server::default());
        let key = WorkspaceKey::generate();
        let env = |kind: RecordKind, payload: Value| Envelope {
            workspace: WS.0,
            kind: kind.as_str().into(),
            format: RECORD_FORMAT,
            deleted: false,
            updated_at_ms: 1,
            payload: Some(payload),
        };
        let h = host(1, "web");
        let k = json(&WorkspaceKeyRecord::new(&key)).unwrap();
        let kid = workspace_key_id(WS);
        let kept = [
            (
                kid,
                envelope::seal(&v, kid, 1, &env(RecordKind::WorkspaceKey, k)),
            ),
            (
                h.id.0,
                envelope::seal_with(
                    ItemKey::Workspace(WS.0, &key),
                    h.id.0,
                    1,
                    &env(RecordKind::Host, json(&h).unwrap()),
                ),
            ),
        ];
        for (id, ct) in kept {
            let item = CachedItem {
                version: 1,
                revision: 1,
                ciphertext: B64(ct),
                workspace: Some(WS.0),
            };
            d.cache.items.insert(id, item);
        }
        let mut edited = h.clone();
        edited.name = "web-2".into();
        d.change(&v, Change::Host(Box::new(edited)), 5).unwrap();
        let push = |d: &mut Device| {
            let mut live = Live {
                cache: &mut d.cache,
                vault: &v,
            };
            let mut round = Round::new();
            round.next(&mut live, &v).unwrap();
            let page = PullResponse {
                items: vec![],
                server_revision: 1,
                has_more: false,
                rolled_back: None,
            };
            round
                .handle(&mut live, &v, NetResponse::Pull(page))
                .unwrap();
            match round.next(&mut live, &v).unwrap() {
                Some(NetRequest::Push(p)) => p.items,
                other => panic!("{other:?}"),
            }
        };
        let items = push(&mut d);
        assert_eq!(items.len(), 1);
        assert_eq!(
            (items[0].workspace, items[0].seal),
            (Some(WS.0), Seal::Workspace)
        );
        let sent = envelope::open_with(
            ItemKey::Workspace(WS.0, &key),
            h.id.0,
            2,
            &items[0].ciphertext.0,
        )
        .unwrap();
        assert_eq!(sent.payload.unwrap()["name"], "web-2");

        d.change(&v, Change::DeleteWorkspace(WS), 6).unwrap();
        assert!(!d.cache.pending.contains_key(&kid));
        let items = push(&mut d);
        let seals: BTreeMap<Uuid, (bool, Seal)> =
            items.iter().map(|i| (i.id, (i.deleted, i.seal))).collect();
        assert_eq!(seals[&h.id.0], (true, Seal::Workspace));
        assert_eq!(seals[&workspace_info_id(WS)], (true, Seal::Account));
    }
}
