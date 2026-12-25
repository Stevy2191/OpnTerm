// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared workspaces (#131) in the web page: what the cache keeps of each
//! beside its items, and how a sync of them reads and writes the cache
//! ([`opnterm_sync::shared`]).

use std::collections::BTreeMap;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::shared_store::SharedMark;
use opnterm_core::store::{RecordKind, StoreError};
use opnterm_core::sync_store::{Applied, ConflictNotice, LocalRecord, RollbackNote, SkippedKinds};
use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
use opnterm_proto::PullResponse;
use opnterm_proto::sharing::{Invitation, MemberList, SharedList, SharedRow};
use opnterm_sync::engine::SyncStore;
use opnterm_sync::shared::{
    self as sync, SharedEnv, SharedHome, SharedRequest, SharedResponse, StoreStep, gone_text,
};
use opnterm_sync::{ServerClient, SharedSession, SyncError, Transport};
use opnterm_vault::{UnlockedVault, WorkspaceKey};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cache::ItemCache;
use crate::edit::{Live, save};
use crate::view::VaultView;

/// What the cache keeps of one shared workspace beside its items.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SharedPart {
    pub mark: SharedMark,
    /// Pull its items from here next.
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub skipped: Option<SkippedKinds>,
    #[serde(default)]
    pub rollback: RollbackNote,
    /// By item: who last changed it.
    #[serde(default)]
    pub changed_by: BTreeMap<Uuid, Uuid>,
}

impl SharedPart {
    pub fn new(mark: SharedMark) -> SharedPart {
        SharedPart {
            mark,
            revision: 0,
            skipped: None,
            rollback: RollbackNote::default(),
            changed_by: BTreeMap::new(),
        }
    }
}

/// The store of a shared workspace's rounds: its part of the cache.
struct SharedLive<'a> {
    live: Live<'a>,
    ws: WorkspaceId,
}

impl SharedLive<'_> {
    fn part(&self) -> Result<&SharedPart, StoreError> {
        self.live.cache.shared.get(&self.ws.0).ok_or_else(gone)
    }

    fn part_mut(&mut self) -> Result<&mut SharedPart, StoreError> {
        self.live.cache.shared.get_mut(&self.ws.0).ok_or_else(gone)
    }
}

fn gone() -> StoreError {
    StoreError::Corrupt("the shared workspace is not here".into())
}

impl SyncStore for SharedLive<'_> {
    fn server_revision(&self) -> Result<u64, StoreError> {
        Ok(self.part()?.revision)
    }

    fn dirty(&self) -> Result<Vec<LocalRecord>, StoreError> {
        let mut out = self.live.pending_of(|ws| ws == self.ws.0)?;
        out.retain(|r| r.kind != RecordKind::WorkspaceKey);
        Ok(out)
    }

    fn record(&self, id: Uuid) -> Result<Option<LocalRecord>, StoreError> {
        self.live.record(id)
    }

    fn base(&self, ws: WorkspaceId, id: Uuid) -> Result<Option<(u64, Vec<u8>)>, StoreError> {
        self.live.base(ws, id)
    }

    fn workspace_keys(&self) -> Result<Vec<(WorkspaceId, WorkspaceKey)>, StoreError> {
        let key = self.live.cache.workspace_key(self.live.vault, self.ws.0);
        Ok(key.map(|k| (self.ws, k)).into_iter().collect())
    }

    fn accepts_workspace(&self, ws: WorkspaceId) -> Result<bool, StoreError> {
        Ok(ws == self.ws)
    }

    fn apply(&mut self, batch: &[Applied], server_revision: Option<u64>) -> Result<(), StoreError> {
        self.live.apply(batch, None)?;
        if let Some(r) = server_revision {
            self.part_mut()?.revision = r;
        }
        Ok(())
    }

    fn save_conflict(
        &mut self,
        ws: WorkspaceId,
        notice: &ConflictNotice,
    ) -> Result<(), StoreError> {
        self.live.save_conflict(ws, notice)
    }

    fn skipped(&self) -> Result<Option<SkippedKinds>, StoreError> {
        Ok(self.part()?.skipped.clone())
    }

    fn set_skipped(&mut self, skipped: Option<&SkippedKinds>) -> Result<(), StoreError> {
        self.part_mut()?.skipped = skipped.filter(|s| !s.kinds.is_empty()).cloned();
        Ok(())
    }

    fn rollback_note(&self) -> Result<RollbackNote, StoreError> {
        Ok(self.part()?.rollback.clone())
    }

    fn set_rollback_note(&mut self, note: &RollbackNote) -> Result<(), StoreError> {
        self.part_mut()?.rollback = note.clone();
        Ok(())
    }

    fn follow(
        &mut self,
        batch: &[Applied],
        server_revision: u64,
        note: &RollbackNote,
    ) -> Result<Vec<WorkspaceId>, StoreError> {
        self.live.cache.forget_items(self.ws.0, true);
        self.apply(batch, Some(server_revision))?;
        self.part_mut()?.rollback = note.clone();
        Ok(batch.is_empty().then_some(self.ws).into_iter().collect())
    }

    fn forget(&mut self, ws: WorkspaceId, id: Uuid) -> Result<(), StoreError> {
        self.live.forget(ws, id)
    }
}

/// The page's data for a sync of its shared workspaces.
pub(crate) struct WebHome<'a> {
    pub cache: &'a mut ItemCache,
    pub vault: &'a UnlockedVault,
    /// As shown before the sync, for the names of those that go.
    pub view: &'a VaultView,
    pub user: Uuid,
    pub pinned: Option<[u8; 32]>,
    pub invitations: &'a mut Vec<Invitation>,
    /// What to tell the person.
    pub told: &'a mut Vec<String>,
    pub now_ms: i64,
}

impl WebHome<'_> {
    fn live(&mut self) -> Live<'_> {
        Live {
            cache: self.cache,
            vault: self.vault,
        }
    }

    fn remove_gone(&mut self, g: &opnterm_proto::sharing::Gone) {
        let ws = g.workspace;
        let known = self.cache.shared.contains_key(&ws)
            || self.cache.items.values().any(|i| i.workspace == Some(ws));
        if !known {
            return;
        }
        let key = workspace_key_id(WorkspaceId(ws));
        let mine =
            |(id, i): &(&Uuid, &crate::cache::CachedItem)| i.workspace == Some(ws) && **id != key;
        let unsent = self.cache.pending.iter().filter(mine).count();
        if let Some(w) = self.view.workspace(WorkspaceId(ws)) {
            self.told.push(gone_text(w.name(), Some(g.why), unsent));
        }
        self.cache.forget_items(ws, false);
        self.cache.shared.remove(&ws);
        self.cache.removing.remove(&ws);
    }
}

impl SharedHome for WebHome<'_> {
    fn user(&self) -> Uuid {
        self.user
    }

    fn vault(&self) -> Result<UnlockedVault, SyncError> {
        Ok(self.vault.duplicate())
    }

    fn pinned(&self) -> Option<[u8; 32]> {
        self.pinned
    }

    fn check_rollback(&mut self, page: &PullResponse) -> Result<(), SyncError> {
        opnterm_sync::check_rollback(&mut self.live(), page)
    }

    fn take_list(&mut self, list: &SharedList, follow: bool) -> Result<Vec<SharedRow>, SyncError> {
        for g in &list.gone {
            self.remove_gone(g);
        }
        for row in &list.workspaces {
            let mark = SharedMark::new(row.role, row.members);
            let part = (self.cache.shared.entry(row.id)).or_insert_with(|| SharedPart::new(mark));
            part.mark.role = row.role;
            part.mark.members = row.members;
        }
        if follow {
            let listed = |ws: &Uuid| list.workspaces.iter().any(|r| r.id == *ws);
            self.cache.shared.retain(|ws, _| listed(ws));
        }
        self.invitations.clone_from(&list.invitations);
        Ok(list.workspaces.clone())
    }

    fn with_store(&mut self, ws: WorkspaceId, f: StoreStep<'_>) -> Result<(), SyncError> {
        let vault = self.vault;
        f(
            &mut SharedLive {
                live: self.live(),
                ws,
            },
            vault,
        )
    }

    fn keep_key(&mut self, ws: WorkspaceId, key: &WorkspaceKey) -> Result<(), SyncError> {
        let record = serde_json::to_value(WorkspaceKeyRecord::new(key))
            .map_err(|e| SyncError::Protocol(e.to_string()))?;
        let id = workspace_key_id(ws);
        save(
            self.cache,
            self.vault,
            ws,
            RecordKind::WorkspaceKey,
            id,
            record,
            self.now_ms,
        )
        .map_err(SyncError::Protocol)
    }

    fn knows(&self, ws: WorkspaceId, users: &[Uuid]) -> bool {
        (self.cache.shared.get(&ws.0))
            .is_some_and(|p| users.iter().all(|u| p.mark.people.contains_key(u)))
    }

    fn keep_people(&mut self, ws: WorkspaceId, list: &MemberList) -> Result<(), SyncError> {
        if let Some(p) = self.cache.shared.get_mut(&ws.0) {
            let names = list.members.iter().map(|m| (m.user, m.name.clone()));
            p.mark.people.extend(names);
        }
        Ok(())
    }

    fn synced(
        &mut self,
        ws: WorkspaceId,
        _name: Option<&str>,
        changed_by: &BTreeMap<Uuid, Uuid>,
    ) -> Result<(), SyncError> {
        // The view is made from the cache after the sync.
        if let Some(p) = self.cache.shared.get_mut(&ws.0) {
            p.changed_by.extend(changed_by);
        }
        Ok(())
    }
}

pub(crate) struct WebEnv<'a, T> {
    pub client: &'a ServerClient<T>,
    pub session: &'a SharedSession,
    pub home: WebHome<'a>,
}

impl<T: Transport> SharedEnv for WebEnv<'_, T> {
    fn with<R>(&mut self, f: impl FnOnce(&mut dyn SharedHome) -> R) -> R {
        f(&mut self.home)
    }

    async fn send(&mut self, r: SharedRequest) -> Result<SharedResponse, SyncError> {
        sync::send(self.client, self.session, r).await
    }
}
