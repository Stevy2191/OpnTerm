// SPDX-License-Identifier: GPL-3.0-or-later
//! The app's data service: the store, the unlocked vaults, and a decrypted
//! snapshot of every unlocked workspace, refreshed after each write.
//!
//! Every write goes through a [`WorkspaceRepo`] for the record's own
//! workspace, so records never cross workspaces.

use std::collections::HashMap;
use std::path::Path;

use opnterm_core::export::{
    ConflictPolicy, ExportBundle, ExportError, ImportPreview, apply_import,
};
use opnterm_core::ids::{FolderId, SnippetId, WorkspaceId};
use opnterm_core::model::{
    Credential, Folder, Host, HostSettings, Snippet, Workspace, WorkspaceKind,
};
use opnterm_core::repo::{KnownHostEntry, WorkspaceRepo, WorkspaceSnapshot};
use opnterm_core::store::{Store, StoreError};
use opnterm_vault::{KdfParams, RecoveryKey, UnlockedVault, VaultError, VaultHeader, create_vault};
use uuid::Uuid;

use crate::library::subtree;
use crate::sidebar::WorkspaceView;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataError {
    Store(StoreError),
    Vault(VaultError),
    Import(ExportError),
    /// The workspace is unknown or its vault is locked.
    Locked,
}

impl std::fmt::Display for DataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => e.fmt(f),
            Self::Vault(e) => e.fmt(f),
            Self::Import(e) => e.fmt(f),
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

/// Locking drops a workspace's [`UnlockedVault`] (the account key) and its
/// decrypted snapshot; every read or write then fails with
/// [`DataError::Locked`] until it is unlocked again. Sessions that are
/// already open keep running: they hold no vault data.
pub struct AppData {
    store: Store,
    /// In store order, with `defaults` loaded for unlocked workspaces.
    workspaces: Vec<Workspace>,
    headers: HashMap<WorkspaceId, VaultHeader>,
    vaults: HashMap<WorkspaceId, UnlockedVault>,
    snapshots: HashMap<WorkspaceId, WorkspaceSnapshot>,
    revision: u64,
}

impl AppData {
    /// Opens (or creates) the database at `path`; every workspace starts
    /// locked.
    ///
    /// The file and its `-wal` / `-shm` files are private to the user
    /// (0600). A database from a newer OpnTerm is refused untouched.
    pub fn open(path: &Path) -> Result<Self, DataError> {
        let io = |e: std::io::Error| DataError::Store(StoreError::Sql(e.to_string()));
        crate::paths::create_private_file(path).map_err(io)?;
        let store = Store::open(path)?;
        crate::paths::restrict_db_files(path).map_err(io)?;
        Self::new(store)
    }

    /// Opens the data service over `store`; every workspace starts locked.
    pub fn new(store: Store) -> Result<Self, DataError> {
        let mut workspaces = Vec::new();
        let mut headers = HashMap::new();
        for (w, h) in store.workspaces()? {
            headers.insert(w.id, h);
            workspaces.push(w);
        }
        Ok(Self {
            store,
            workspaces,
            headers,
            vaults: HashMap::new(),
            snapshots: HashMap::new(),
            revision: 0,
        })
    }

    /// Creates a workspace with a new vault and leaves it unlocked. Runs the
    /// key derivation on the calling thread; the app derives on its runtime
    /// with [`create_vault`] and calls [`AppData::add_workspace`].
    pub fn create_workspace(
        &mut self,
        name: &str,
        kind: WorkspaceKind,
        password: &str,
        kdf: KdfParams,
    ) -> Result<(WorkspaceId, RecoveryKey), DataError> {
        let (vault, header, recovery) = create_vault(password, kdf)?;
        let id = self.add_workspace(name, kind, vault, header)?;
        Ok((id, recovery))
    }

    /// Stores a new workspace whose vault was created by [`create_vault`],
    /// and leaves it unlocked.
    pub fn add_workspace(
        &mut self,
        name: &str,
        kind: WorkspaceKind,
        vault: UnlockedVault,
        header: VaultHeader,
    ) -> Result<WorkspaceId, DataError> {
        let ws = Workspace {
            id: WorkspaceId::new(),
            name: name.to_string(),
            kind,
            defaults: HostSettings::default(),
        };
        self.store.create_workspace(&ws, &header)?;
        let id = ws.id;
        self.workspaces.push(ws);
        self.headers.insert(id, header);
        self.unlock_with(id, vault)?;
        Ok(id)
    }

    /// The vault header of `ws` (to unlock it, or to change its password).
    pub fn header(&self, ws: WorkspaceId) -> Option<&VaultHeader> {
        self.headers.get(&ws)
    }

    /// Saves a new vault header for `ws` (a changed master password).
    pub fn set_vault_header(
        &mut self,
        ws: WorkspaceId,
        header: VaultHeader,
    ) -> Result<(), DataError> {
        if !self.headers.contains_key(&ws) {
            return Err(DataError::Locked);
        }
        self.store.set_vault_header(ws, &header)?;
        self.headers.insert(ws, header);
        self.revision += 1;
        Ok(())
    }

    /// Whether no workspace exists yet (first run).
    pub fn needs_setup(&self) -> bool {
        self.workspaces.is_empty()
    }

    /// Locks `ws`: drops its vault key and decrypted data.
    pub fn lock(&mut self, ws: WorkspaceId) {
        let had = self.vaults.remove(&ws).is_some();
        self.snapshots.remove(&ws);
        if had {
            self.revision += 1;
        }
    }

    /// Locks every workspace. Returns whether anything was unlocked.
    pub fn lock_all(&mut self) -> bool {
        let any = !self.vaults.is_empty();
        self.vaults.clear();
        self.snapshots.clear();
        if any {
            self.revision += 1;
        }
        any
    }

    /// Whether any workspace is unlocked.
    pub fn any_unlocked(&self) -> bool {
        !self.vaults.is_empty()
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

    pub fn save_snippet(&mut self, sn: &Snippet) -> Result<(), DataError> {
        self.write(sn.workspace, |r| r.save_snippet(sn))
    }

    pub fn delete_snippet(&mut self, ws: WorkspaceId, id: SnippetId) -> Result<(), DataError> {
        self.write(ws, |r| r.delete(id.0))
    }

    /// The workspace's snippets in their saved order (empty while locked).
    pub fn snippets(&self, ws: WorkspaceId) -> &[Snippet] {
        self.snapshot(ws).map_or(&[], |s| s.snippets.as_slice())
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

    /// Imports `bundle` into `ws` (under `target`, or at the top level).
    /// The file's host keys are trusted only with `trust_host_keys`.
    pub fn import(
        &mut self,
        ws: WorkspaceId,
        bundle: ExportBundle,
        target: Option<FolderId>,
        policy: ConflictPolicy,
        trust_host_keys: bool,
    ) -> Result<ImportPreview, DataError> {
        let result = apply_import(bundle, &self.repo(ws)?, target, policy, trust_host_keys);
        // Reload even after a failure: part of the bundle may be saved. The
        // import's own error is the one to report.
        let reloaded = self.reload(ws);
        let preview = result.map_err(DataError::Import)?;
        reloaded.map(|()| preview)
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
