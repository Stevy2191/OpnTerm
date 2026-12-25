// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared workspaces (#131) in the app's data: the person's role in each,
//! the invitations waiting for an answer, and what a sync of them does here
//! ([`opnterm_sync::shared`]).

use std::collections::BTreeMap;

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::model::Workspace;
use opnterm_core::shared_store::SharedMark;
use opnterm_core::workspace_key::WorkspaceKeyRecord;
use opnterm_proto::PullResponse;
use opnterm_proto::sharing::{
    GoneWhy, Invitation, MemberList, READ_ONLY, Role, SharedList, SharedRow,
};
use opnterm_sync::shared::{SharedHome, StoreStep, gone_text};
use opnterm_sync::{SharedStore, SyncError};
use opnterm_vault::{UnlockedVault, WorkspaceKey};
use uuid::Uuid;

use crate::appdata::{AppData, DataError, RemoteWorkspace, RemovedWorkspace};

/// What the app says about a workspace a sync removed here.
pub fn removed_text(w: &RemovedWorkspace) -> String {
    gone_text(&w.name, w.why, w.unsent)
}

impl AppData {
    /// The shared workspace `ws` as this device last heard of it; `None`
    /// for one that is not shared.
    pub fn shared_mark(&self, ws: WorkspaceId) -> Option<&SharedMark> {
        self.shared.get(&ws).map(|(_, m)| m)
    }

    /// The person's role in `ws`; Owner of one that is not shared.
    pub fn role(&self, ws: WorkspaceId) -> Role {
        self.shared_mark(ws).map_or(Role::Owner, |m| m.role)
    }

    pub fn can_edit(&self, ws: WorkspaceId) -> bool {
        self.role(ws).can_edit()
    }

    pub(crate) fn check_edit(&self, ws: WorkspaceId) -> Result<(), DataError> {
        if self.can_edit(ws) {
            Ok(())
        } else {
            Err(DataError::Invalid(READ_ONLY.into()))
        }
    }

    /// Whether the account has a workspace of its own besides `ws`: sharing
    /// the last one is refused.
    pub fn has_other_private(&self, a: AccountId, ws: WorkspaceId) -> bool {
        (self.workspaces_of(a).into_iter()).any(|w| w != ws && !self.shared.contains_key(&w))
    }

    /// How many saved logins members of `ws` would see: the credentials,
    /// and the logins kept in hosts and folders.
    pub fn saved_logins(&self, ws: WorkspaceId) -> usize {
        use opnterm_core::model::CredentialChoice::Own;
        let Some(s) = self.snapshot(ws) else { return 0 };
        let own = |c: &opnterm_core::model::HostSettings| matches!(c.credential, Own(_));
        s.credentials.len()
            + s.hosts.iter().filter(|h| own(&h.settings)).count()
            + s.folders.iter().filter(|f| own(&f.defaults)).count()
            + usize::from(self.workspace(ws).is_some_and(|w| own(&w.defaults)))
    }

    /// The invitations to `a` waiting for an answer, as of the last sync.
    pub fn invitations(&self, a: AccountId) -> &[Invitation] {
        self.invitations.get(&a).map_or(&[], Vec::as_slice)
    }

    /// One was answered here: not shown again before the next sync.
    pub fn answered_invitation(&mut self, a: AccountId, id: Uuid) {
        if let Some(list) = self.invitations.get_mut(&a) {
            list.retain(|i| i.id != id);
            self.revision += 1;
        }
    }

    /// Who last changed a record of a shared workspace, by name.
    pub fn last_changed_by(&self, ws: WorkspaceId, id: Uuid) -> Option<String> {
        let (_, mark) = self.shared.get(&ws)?;
        let user = self.store.changed_by(ws, id).ok()??;
        mark.people.get(&user).cloned()
    }

    /// The account's data for a sync of its shared workspaces.
    pub fn shared_home(&mut self, a: AccountId) -> AccountHome<'_> {
        AccountHome { data: self, a }
    }

    /// Workspaces the last syncs removed here ([`SharedHome::take_list`]),
    /// for the app to close their tabs and say so.
    pub fn take_removed(&mut self) -> Vec<RemovedWorkspace> {
        std::mem::take(&mut self.removed)
    }

    /// The shared workspaces synced with account `a`.
    pub(crate) fn shared_of(&self, a: AccountId) -> Vec<WorkspaceId> {
        let mut v: Vec<WorkspaceId> = (self.shared.iter())
            .filter(|(_, (acct, _))| *acct == a)
            .map(|(ws, _)| *ws)
            .collect();
        v.sort();
        v
    }

    fn mark_shared(
        &mut self,
        a: AccountId,
        ws: WorkspaceId,
        mark: SharedMark,
    ) -> Result<(), DataError> {
        if self.shared.get(&ws) != Some(&(a, mark.clone())) {
            self.store.set_shared_mark(ws, a, &mark)?;
            self.shared.insert(ws, (a, mark));
            self.revision += 1;
        }
        Ok(())
    }

    /// Removes the copy of a workspace that is no longer the person's.
    fn remove_gone(
        &mut self,
        a: AccountId,
        ws: WorkspaceId,
        why: GoneWhy,
    ) -> Result<(), DataError> {
        let hers = |m: Option<AccountId>| m == Some(a);
        if !hers(self.account_of(ws)) && !hers(self.shared.get(&ws).map(|(a, _)| *a)) {
            return Ok(());
        }
        if let Some(w) = self.workspace(ws).cloned() {
            let gone = self.removed_workspace(&w, Some(why));
            self.removed.push(gone);
        }
        self.forget_workspace(ws)
    }

    pub(crate) fn removed_workspace(
        &self,
        w: &Workspace,
        why: Option<GoneWhy>,
    ) -> RemovedWorkspace {
        let unsent = match (why, self.vault(w.id)) {
            (Some(_), Some(v)) => (self.store.dirty_records(v, &[w.id])).map_or(0, |d| d.len()),
            _ => 0,
        };
        RemovedWorkspace {
            id: w.id,
            name: w.name.clone(),
            hosts: (self.snapshot(w.id))
                .map(|s| s.hosts.iter().map(|h| h.id).collect())
                .unwrap_or_default(),
            why,
            unsent,
        }
    }

    /// Whether `ws` is synced with account `a` here. Two accounts of this
    /// device can be in it: it shows once, with the higher role.
    fn claims(&mut self, a: AccountId, ws: WorkspaceId, role: Role) -> Result<bool, DataError> {
        let holder = (self.shared.get(&ws).map(|(o, m)| (*o, Some(m.role))))
            .or_else(|| self.account_of(ws).map(|o| (o, None)));
        match holder {
            Some((o, _)) if o == a => Ok(true),
            None => Ok(true),
            Some((_, Some(theirs))) if theirs < role && !self.has_unsent(ws) => {
                self.forget_workspace(ws)?;
                Ok(true)
            }
            // Its other account has yet to hear that it is shared.
            Some(_) => Ok(false),
        }
    }
}

/// [`SharedHome`] of one account (see [`AppData::shared_home`]).
pub struct AccountHome<'a> {
    data: &'a mut AppData,
    a: AccountId,
}

fn local(e: impl Into<DataError>) -> SyncError {
    SyncError::Protocol(format!("local data: {}", e.into()))
}

impl SharedHome for AccountHome<'_> {
    fn user(&self) -> Uuid {
        self.a.0
    }

    fn vault(&self) -> Result<UnlockedVault, SyncError> {
        let vault = self.data.account_vault(self.a);
        Ok(vault.ok_or(SyncError::SignedOut)?.duplicate())
    }

    fn pinned(&self) -> Option<[u8; 32]> {
        self.data.account_session(self.a).ok()??.sessions_key
    }

    fn check_rollback(&mut self, page: &PullResponse) -> Result<(), SyncError> {
        let store = self.data.account_store(self.a);
        let (mut store, _) = store.ok_or(SyncError::SignedOut)?;
        opnterm_sync::check_rollback(&mut store, page)
    }

    fn take_list(&mut self, list: &SharedList, follow: bool) -> Result<Vec<SharedRow>, SyncError> {
        let (d, a) = (&mut *self.data, self.a);
        if !d.is_account_unlocked(a) {
            return Err(SyncError::SignedOut);
        }
        for g in &list.gone {
            d.remove_gone(a, WorkspaceId(g.workspace), g.why)
                .map_err(local)?;
        }
        let mut mine = Vec::new();
        for row in &list.workspaces {
            let ws = WorkspaceId(row.id);
            if !d.claims(a, ws, row.role).map_err(local)? {
                continue;
            }
            let people = d.shared_mark(ws).map(|m| m.people.clone());
            let mark = SharedMark {
                people: people.unwrap_or_default(),
                ..SharedMark::new(row.role, row.members)
            };
            d.mark_shared(a, ws, mark).map_err(local)?;
            mine.push(row.clone());
        }
        if follow {
            for ws in d.shared_of(a) {
                if !mine.iter().any(|r| r.id == ws.0) {
                    d.store.drop_shared_mark(ws).map_err(local)?;
                    d.shared.remove(&ws);
                }
            }
        }
        if d.invitations(a) != list.invitations {
            d.invitations.insert(a, list.invitations.clone());
            d.revision += 1;
        }
        Ok(mine)
    }

    fn with_store(&mut self, ws: WorkspaceId, f: StoreStep<'_>) -> Result<(), SyncError> {
        let vault = self
            .data
            .account_vault(self.a)
            .ok_or(SyncError::SignedOut)?;
        let mut store = SharedStore {
            store: &self.data.store,
            vault,
            workspace: ws,
        };
        f(&mut store, vault)
    }

    fn keep_key(&mut self, ws: WorkspaceId, key: &WorkspaceKey) -> Result<(), SyncError> {
        let vault = self
            .data
            .account_vault(self.a)
            .ok_or(SyncError::SignedOut)?;
        let repo = opnterm_core::repo::WorkspaceRepo {
            store: &self.data.store,
            vault,
            workspace: ws,
        };
        (repo.save_workspace_key(&WorkspaceKeyRecord::new(key))).map_err(local)?;
        self.data.changed_accounts.insert(self.a);
        Ok(())
    }

    fn knows(&self, ws: WorkspaceId, users: &[Uuid]) -> bool {
        (self.data.shared_mark(ws)).is_some_and(|m| users.iter().all(|u| m.people.contains_key(u)))
    }

    fn keep_people(&mut self, ws: WorkspaceId, list: &MemberList) -> Result<(), SyncError> {
        let Some(mut mark) = self.data.shared_mark(ws).cloned() else {
            return Ok(());
        };
        mark.people
            .extend(list.members.iter().map(|m| (m.user, m.name.clone())));
        self.data.mark_shared(self.a, ws, mark).map_err(local)
    }

    fn synced(
        &mut self,
        ws: WorkspaceId,
        name: Option<&str>,
        changed_by: &BTreeMap<Uuid, Uuid>,
    ) -> Result<(), SyncError> {
        let (d, a) = (&mut *self.data, self.a);
        d.store.note_changed_by(ws, changed_by).map_err(local)?;
        match (d.workspace(ws).is_some(), name) {
            (false, Some(name)) => {
                let r = RemoteWorkspace {
                    id: ws,
                    name: name.to_string(),
                };
                d.add_remote(a, &r).map_err(local)?;
            }
            // Its name is still to come.
            (false, None) => return Ok(()),
            (true, _) => {}
        }
        d.follow_name(ws).map_err(local)?;
        d.reload(ws).map_err(local)
    }
}
