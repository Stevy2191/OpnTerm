// SPDX-License-Identifier: GPL-3.0-or-later
//! The app's data service: the store, the unlocked vaults, and a decrypted
//! snapshot of every unlocked workspace, refreshed after each write.
//!
//! Every write goes through a [`WorkspaceRepo`] for the record's own
//! workspace, so records never cross workspaces.

use std::collections::HashMap;

use opnterm_core::ids::{FolderId, WorkspaceId};
use opnterm_core::model::{Credential, Folder, Host, HostSettings, Workspace, WorkspaceKind};
use opnterm_core::repo::{KnownHostEntry, WorkspaceRepo, WorkspaceSnapshot};
use opnterm_core::store::{Store, StoreError};
use opnterm_vault::{KdfParams, UnlockedVault, VaultError, create_vault};
use uuid::Uuid;

use crate::library::subtree;
use crate::sidebar::WorkspaceView;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataError {
    Store(StoreError),
    Vault(VaultError),
    /// The workspace is unknown or its vault is locked.
    Locked,
}

impl std::fmt::Display for DataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => e.fmt(f),
            Self::Vault(e) => e.fmt(f),
            Self::Locked => f.write_str("the workspace is locked"),
        }
    }
}

impl std::error::Error for DataError {}

impl From<StoreError> for DataError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<VaultError> for DataError {
    fn from(e: VaultError) -> Self {
        Self::Vault(e)
    }
}

pub struct AppData {
    store: Store,
    /// In store order, with `defaults` loaded for unlocked workspaces.
    workspaces: Vec<Workspace>,
    vaults: HashMap<WorkspaceId, UnlockedVault>,
    snapshots: HashMap<WorkspaceId, WorkspaceSnapshot>,
    revision: u64,
}

/// TEMP(task-23): throwaway password of the in-memory development vault.
/// Never shown or logged; Task 23 replaces the bootstrap with real unlock.
const DEV_VAULT_PASSWORD: &str = "temp-task-23-dev-only";

impl AppData {
    /// Opens the data service over `store`; every workspace starts locked.
    pub fn new(store: Store) -> Result<Self, DataError> {
        let workspaces = store.workspaces()?.into_iter().map(|(w, _)| w).collect();
        Ok(Self {
            store,
            workspaces,
            vaults: HashMap::new(),
            snapshots: HashMap::new(),
            revision: 0,
        })
    }

    /// TEMP(task-23): an in-memory store with one unlocked Local workspace
    /// and a throwaway vault (cheap KDF). Nothing persists across restarts.
    pub fn dev_bootstrap(workspace_name: &str) -> Result<Self, DataError> {
        let mut data = Self::new(Store::open_in_memory()?)?;
        data.create_workspace(
            workspace_name,
            WorkspaceKind::Local,
            DEV_VAULT_PASSWORD,
            KdfParams {
                m_kib: 64,
                t: 1,
                p: 1,
            },
        )?;
        Ok(data)
    }

    /// Creates a workspace with a new vault and leaves it unlocked.
    pub fn create_workspace(
        &mut self,
        name: &str,
        kind: WorkspaceKind,
        password: &str,
        kdf: KdfParams,
    ) -> Result<WorkspaceId, DataError> {
        let (vault, header, _recovery) = create_vault(password, kdf)?;
        let ws = Workspace {
            id: WorkspaceId::new(),
            name: name.to_string(),
            kind,
            defaults: HostSettings::default(),
        };
        self.store.create_workspace(&ws, &header)?;
        let id = ws.id;
        self.workspaces.push(ws);
        self.unlock_with(id, vault)?;
        Ok(id)
    }

    /// Unlocks `ws` with an already-derived vault key and loads its data.
    pub fn unlock_with(&mut self, ws: WorkspaceId, vault: UnlockedVault) -> Result<(), DataError> {
        if !self.workspaces.iter().any(|w| w.id == ws) {
            return Err(DataError::Locked);
        }
        self.vaults.insert(ws, vault);
        if let Err(e) = self.reload(ws) {
            self.vaults.remove(&ws);
            return Err(e);
        }
        Ok(())
    }

    fn repo(&self, ws: WorkspaceId) -> Result<WorkspaceRepo<'_>, DataError> {
        let vault = self.vaults.get(&ws).ok_or(DataError::Locked)?;
        Ok(WorkspaceRepo {
            store: &self.store,
            vault,
            workspace: ws,
        })
    }

    fn reload(&mut self, ws: WorkspaceId) -> Result<(), DataError> {
        let repo = self.repo(ws)?;
        let snapshot = repo.snapshot()?;
        let defaults = repo.workspace_defaults()?.unwrap_or_default();
        if let Some(w) = self.workspaces.iter_mut().find(|w| w.id == ws) {
            w.defaults = defaults;
        }
        self.snapshots.insert(ws, snapshot);
        self.revision += 1;
        Ok(())
    }

    /// Bumped after every successful write, so views can tell data changed.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn workspaces(&self) -> &[Workspace] {
        &self.workspaces
    }

    pub fn workspace(&self, ws: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.id == ws)
    }

    pub fn is_unlocked(&self, ws: WorkspaceId) -> bool {
        self.vaults.contains_key(&ws)
    }

    /// The decrypted data of an unlocked workspace.
    pub fn snapshot(&self, ws: WorkspaceId) -> Option<&WorkspaceSnapshot> {
        self.snapshots.get(&ws)
    }

    /// Input for [`crate::build_rows`].
    pub fn views(&self) -> Vec<WorkspaceView> {
        self.workspaces
            .iter()
            .map(|w| WorkspaceView {
                workspace: w.clone(),
                locked: !self.is_unlocked(w.id),
                snapshot: self.snapshots.get(&w.id).cloned(),
            })
            .collect()
    }

    fn write(
        &mut self,
        ws: WorkspaceId,
        f: impl FnOnce(&WorkspaceRepo<'_>) -> Result<(), StoreError>,
    ) -> Result<(), DataError> {
        f(&self.repo(ws)?)?;
        self.reload(ws)
    }

    pub fn save_host(&mut self, h: &Host) -> Result<(), DataError> {
        self.write(h.workspace, |r| r.save_host(h))
    }

    /// Saves several hosts of one workspace, then reloads once.
    pub fn save_hosts(&mut self, ws: WorkspaceId, hosts: &[Host]) -> Result<(), DataError> {
        self.write(ws, |r| hosts.iter().try_for_each(|h| r.save_host(h)))
    }

    pub fn save_folder(&mut self, f: &Folder) -> Result<(), DataError> {
        self.write(f.workspace, |r| r.save_folder(f))
    }

    pub fn save_credential(&mut self, c: &Credential) -> Result<(), DataError> {
        self.write(c.workspace, |r| r.save_credential(c))
    }

    pub fn save_known_host(
        &mut self,
        ws: WorkspaceId,
        k: &KnownHostEntry,
    ) -> Result<(), DataError> {
        self.write(ws, |r| r.save_known_host(k))
    }

    pub fn save_workspace_defaults(
        &mut self,
        ws: WorkspaceId,
        d: &HostSettings,
    ) -> Result<(), DataError> {
        self.write(ws, |r| r.save_workspace_defaults(d))
    }

    /// Deletes one record (host, folder or credential) of `ws`.
    pub fn delete(&mut self, ws: WorkspaceId, id: Uuid) -> Result<(), DataError> {
        self.write(ws, |r| r.delete(id))
    }

    /// Deletes a folder with every folder and host inside it.
    pub fn delete_folder_tree(
        &mut self,
        ws: WorkspaceId,
        folder: FolderId,
    ) -> Result<(), DataError> {
        let (folders, hosts) = match self.snapshot(ws) {
            Some(s) => subtree(s, folder),
            None => return Err(DataError::Locked),
        };
        self.write(ws, |r| {
            for h in &hosts {
                r.delete(h.0)?;
            }
            for f in &folders {
                r.delete(f.0)?;
            }
            Ok(())
        })
    }
}
