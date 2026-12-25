// SPDX-License-Identifier: GPL-3.0-or-later
//! The account's items as the server stores them: id, version, revision and
//! ciphertext. Nothing here is readable without the vault key, so it can be
//! kept in the browser (IndexedDB) between visits, like the native apps'
//! encrypted database. The next visit pulls only what changed since.
//!
//! Changes made in the browser wait in `pending`, sealed the same way, until
//! the server accepts them (`crate::edit`), so a reload does not lose them;
//! conflict notices (which stay on this device, as in the apps) are sealed
//! too.

use opnterm_core::ids::WorkspaceId;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::sync_store::{RollbackNote, SkippedKinds};
use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
use opnterm_proto::{B64, PullResponse};
use opnterm_sync::{Envelope, SyncError, envelope, open_kept};
use opnterm_vault::{UnlockedVault, WorkspaceKey};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use uuid::Uuid;

use crate::shared::SharedPart;

/// Bumped when the stored shape changes; an older cache is dropped.
pub const CACHE_FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedItem {
    pub version: u64,
    pub revision: u64,
    pub ciphertext: B64,
    /// The workspace it is filed under, which says what key opens it.
    /// `None`: stored before workspaces had keys of their own.
    #[serde(default)]
    pub workspace: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemCache {
    pub format: u32,
    /// The account these items belong to.
    pub user: Uuid,
    /// Pull from here next.
    pub revision: u64,
    pub items: BTreeMap<Uuid, CachedItem>,
    /// Changed here, not accepted by the server yet: the record at its
    /// local version (`revision` unused). Older caches have none.
    #[serde(default)]
    pub pending: BTreeMap<Uuid, CachedItem>,
    /// Conflict notices, each sealed under its own id.
    #[serde(default)]
    pub notices: BTreeMap<Uuid, B64>,
    /// What pulls left out because this version does not know their kind
    /// (see `SkippedKinds`). Older caches have none.
    #[serde(default)]
    pub skipped: Option<SkippedKinds>,
    /// Which rollback of the server this browser has settled.
    #[serde(default)]
    pub rollback: RollbackNote,
    /// Deleted workspaces the server still has to be told to remove (#131).
    #[serde(default)]
    pub removing: BTreeSet<Uuid>,
    /// The shared workspaces (#131): each has a stream of its own.
    #[serde(default)]
    pub shared: BTreeMap<Uuid, SharedPart>,
}

impl ItemCache {
    pub fn new(user: Uuid) -> Self {
        ItemCache {
            format: CACHE_FORMAT,
            user,
            revision: 0,
            items: BTreeMap::new(),
            pending: BTreeMap::new(),
            notices: BTreeMap::new(),
            skipped: None,
            rollback: RollbackNote::default(),
            removing: BTreeSet::new(),
            shared: BTreeMap::new(),
        }
    }

    /// Whether `ws` was deleted and the server has the deletion.
    pub fn workspace_deleted(&self, vault: &UnlockedVault, ws: Uuid) -> bool {
        let id = workspace_info_id(WorkspaceId(ws));
        !self.pending.contains_key(&id)
            && self
                .items
                .get(&id)
                .and_then(|i| self.open(vault, id, i).ok())
                .is_some_and(|e| e.deleted)
    }

    /// The server removed `ws`: only its deletion marker is left.
    pub fn workspace_removed(&mut self, ws: Uuid) {
        let marker = workspace_info_id(WorkspaceId(ws));
        self.items
            .retain(|id, i| i.workspace != Some(ws) || *id == marker);
        self.pending.retain(|_, i| i.workspace != Some(ws));
        self.removing.remove(&ws);
    }

    /// Forgets every item filed under `ws`; its key stays with `keep_key`.
    pub(crate) fn forget_items(&mut self, ws: Uuid, keep_key: bool) {
        let key = keep_key.then(|| workspace_key_id(WorkspaceId(ws)));
        self.items
            .retain(|id, i| i.workspace != Some(ws) || Some(*id) == key);
        self.pending
            .retain(|id, i| i.workspace != Some(ws) || Some(*id) == key);
    }

    /// Whether the person may change what is in `ws`.
    pub fn can_edit(&self, ws: WorkspaceId) -> bool {
        (self.shared.get(&ws.0)).is_none_or(|p| p.mark.role.can_edit())
    }

    /// The item as this page has it: the change made here, else the
    /// server's copy.
    pub fn current(&self, id: &Uuid) -> Option<&CachedItem> {
        self.pending.get(id).or_else(|| self.items.get(id))
    }

    /// The key of `ws`, if it has one of its own (#131). The server's copy
    /// first: the workspace's items are sealed with that one.
    pub fn workspace_key(&self, vault: &UnlockedVault, ws: Uuid) -> Option<WorkspaceKey> {
        let id = workspace_key_id(WorkspaceId(ws));
        let item = self.items.get(&id).or_else(|| self.pending.get(&id))?;
        let env = envelope::open(vault, id, item.version, &item.ciphertext.0).ok()?;
        if env.workspace != ws {
            return None;
        }
        serde_json::from_value::<WorkspaceKeyRecord>(env.payload?)
            .ok()?
            .key()
    }

    /// The keys of every workspace that has one of its own.
    pub fn workspace_keys(&self, vault: &UnlockedVault) -> Vec<(WorkspaceId, WorkspaceKey)> {
        let filed: BTreeSet<Uuid> = self
            .items
            .values()
            .chain(self.pending.values())
            .filter_map(|i| i.workspace)
            .collect();
        filed
            .into_iter()
            .filter_map(|ws| Some((WorkspaceId(ws), self.workspace_key(vault, ws)?)))
            .collect()
    }

    /// Opens an item of this cache.
    pub fn open(
        &self,
        vault: &UnlockedVault,
        id: Uuid,
        item: &CachedItem,
    ) -> Result<Envelope, SyncError> {
        let ws = item.workspace.unwrap_or_default();
        let key = item.workspace.and_then(|ws| self.workspace_key(vault, ws));
        open_kept(
            vault,
            key.as_ref(),
            WorkspaceId(ws),
            id,
            item.version,
            &item.ciphertext.0,
        )
    }

    /// Whether there is anything this cache holds besides a fresh start.
    pub fn is_empty(&self) -> bool {
        self.revision == 0
            && self.items.is_empty()
            && self.pending.is_empty()
            && self.notices.is_empty()
    }

    /// A stored cache, if it is for `user` and in this format.
    pub fn from_json(json: &str, user: Uuid) -> Option<Self> {
        serde_json::from_str::<ItemCache>(json)
            .ok()
            .filter(|c| c.format == CACHE_FORMAT && c.user == user)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Adds one pull page; returns whether more pages follow. Refuses pages
    /// the server should never send, like the native sync does.
    pub fn apply_page(&mut self, page: &PullResponse) -> Result<bool, SyncError> {
        if page.has_more && page.items.is_empty() {
            return Err(SyncError::Protocol(
                "an empty page with more to come".into(),
            ));
        }
        let mut seen = HashSet::new();
        let mut last = self.revision;
        for item in &page.items {
            if !seen.insert(item.id) || item.revision <= last {
                return Err(SyncError::Protocol("items out of order".into()));
            }
            last = item.revision;
            if let Some(old) = self.items.get(&item.id)
                && item.version < old.version
            {
                return Err(SyncError::Protocol(
                    "the server sent an older version".into(),
                ));
            }
        }
        // Checked as a whole first: a refused page changes nothing.
        for item in &page.items {
            self.items.insert(
                item.id,
                CachedItem {
                    version: item.version,
                    revision: item.revision,
                    ciphertext: item.ciphertext.clone(),
                    workspace: item.workspace,
                },
            );
        }
        self.revision = if page.has_more {
            last
        } else {
            last.max(page.server_revision)
        };
        Ok(page.has_more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::SyncItem;

    fn item(id: u128, version: u64, revision: u64) -> SyncItem {
        SyncItem {
            id: Uuid::from_u128(id),
            version,
            revision,
            ciphertext: B64(vec![id as u8, version as u8]),
            workspace: None,
            seal: opnterm_proto::Seal::Account,
        }
    }

    fn page(items: Vec<SyncItem>, server_revision: u64, has_more: bool) -> PullResponse {
        PullResponse {
            items,
            server_revision,
            has_more,
            rolled_back: None,
        }
    }

    #[test]
    fn pages_add_up_and_newer_versions_replace() {
        let mut c = ItemCache::new(Uuid::from_u128(9));
        assert!(
            c.apply_page(&page(vec![item(1, 1, 1), item(2, 1, 2)], 5, true))
                .unwrap()
        );
        assert_eq!(c.revision, 2);
        assert!(!c.apply_page(&page(vec![item(1, 2, 4)], 5, false)).unwrap());
        assert_eq!(c.revision, 5);
        assert_eq!(c.items.len(), 2);
        assert_eq!(c.items[&Uuid::from_u128(1)].version, 2);
        // An empty last page still moves the revision on.
        assert!(!c.apply_page(&page(vec![], 7, false)).unwrap());
        assert_eq!(c.revision, 7);
    }

    #[test]
    fn bad_pages_are_refused() {
        let mut c = ItemCache::new(Uuid::nil());
        assert!(c.apply_page(&page(vec![], 3, true)).is_err());
        assert!(
            c.apply_page(&page(vec![item(1, 1, 2), item(2, 1, 2)], 3, false))
                .is_err()
        );
        assert!(
            c.apply_page(&page(vec![item(1, 1, 1), item(1, 2, 2)], 3, false))
                .is_err()
        );
        c.apply_page(&page(vec![item(1, 3, 1)], 1, false)).unwrap();
        assert!(c.apply_page(&page(vec![item(1, 2, 2)], 2, false)).is_err());
        // A refused page changes nothing.
        assert_eq!(c.revision, 1);
        assert_eq!(c.items[&Uuid::from_u128(1)].version, 3);
    }

    #[test]
    fn stored_cache_round_trips_for_its_user_only() {
        let user = Uuid::from_u128(4);
        let mut c = ItemCache::new(user);
        c.apply_page(&page(vec![item(1, 1, 1)], 1, false)).unwrap();
        let json = c.to_json();
        assert_eq!(ItemCache::from_json(&json, user), Some(c.clone()));
        assert_eq!(ItemCache::from_json(&json, Uuid::from_u128(5)), None);
        assert_eq!(ItemCache::from_json("not json", user), None);
        let old = json.replace("\"format\":1", "\"format\":0");
        assert_eq!(ItemCache::from_json(&old, user), None);
    }
}
