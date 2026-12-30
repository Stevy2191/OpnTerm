// SPDX-License-Identifier: GPL-3.0-or-later
//! The app's data service: the store, the unlocked vaults, and a decrypted
//! snapshot of every unlocked workspace, refreshed after each write.
//!
//! Every write goes through a [`WorkspaceRepo`] for the record's own
//! workspace, so records never cross workspaces.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use opnterm_core::accounts::{AccountRow, open_session, seal_session};
use opnterm_core::export::{
    ConflictPolicy, ExportBundle, ExportError, ImportMaps, ImportPreview, Selection, apply_import,
    apply_import_mapped, export_bundle,
};
use opnterm_core::ids::{AccountId, FolderId, HostId, SnippetId, WorkspaceId};
use opnterm_core::look::{Look, SyncedSkin};
use opnterm_core::model::{
    Credential, Folder, Host, HostSettings, Snippet, Workspace, WorkspaceKind,
};
use opnterm_core::repo::{
    KnownHostEntry, WorkspaceInfo, WorkspaceRepo, WorkspaceSnapshot, workspace_info_id,
};
use opnterm_core::save_login::{self, Changed, SaveOffer, TypedLogin};
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::shared_store::SharedMark;
use opnterm_core::store::{RecordKind, Store, StoreError};
use opnterm_core::sync_store::{Applied, ConflictNotice, LocalRecord};
use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
use opnterm_proto::sharing::{GoneWhy, Invitation};
use opnterm_sync::AccountStore;
use opnterm_sync::envelope::{Envelope, seal};
use opnterm_sync::hub_move::{MoveInput, MoveReport};
use opnterm_vault::{KdfParams, RecoveryKey, UnlockedVault, VaultError, VaultHeader, create_vault};
use uuid::Uuid;

use crate::library::subtree;
use crate::server_flow::ServerStatus;
use crate::sidebar::{AccountLabel, WorkspaceView, server_host};
use crate::workspace_names::validate_workspace_name;

/// A shared workspace is deleted on the server, for all its members.
pub const SHARED_ON_SERVER: &str =
    "A shared workspace is deleted, or left, on its Members page while connected.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataError {
    Store(StoreError),
    Vault(VaultError),
    Import(ExportError),
    /// The workspace is unknown or its vault is locked.
    Locked,
    /// Not allowed (the text says why).
    Invalid(String),
}

impl std::fmt::Display for DataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => e.fmt(f),
            Self::Vault(e) => e.fmt(f),
            Self::Import(e) => e.fmt(f),
            Self::Locked => f.write_str("the workspace is locked"),
            Self::Invalid(t) => f.write_str(t),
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
///
/// A Local workspace has its own vault. The server workspaces of one
/// account share the account's vault: they unlock and lock together, and
/// the account has one sign-in and one status.
pub struct AppData {
    pub(crate) store: Store,
    /// In store order, with `defaults` loaded for unlocked workspaces.
    workspaces: Vec<Workspace>,
    headers: HashMap<WorkspaceId, VaultHeader>,
    /// Server accounts on this device, in store order.
    accounts: Vec<AccountRow>,
    /// The account of each server workspace (a 3.1 workspace gets one on
    /// its first unlock).
    ws_account: HashMap<WorkspaceId, AccountId>,
    local_vaults: HashMap<WorkspaceId, UnlockedVault>,
    account_vaults: HashMap<AccountId, UnlockedVault>,
    snapshots: HashMap<WorkspaceId, WorkspaceSnapshot>,
    /// Sign-in state of unlocked accounts (not stored).
    server_status: HashMap<AccountId, ServerStatus>,
    /// A new number for every unlock (forgotten on lock), so background
    /// work started during one unlock can tell it is stale. All workspaces
    /// of an account share their account's number.
    unlock_gen: HashMap<WorkspaceId, u64>,
    account_gen: HashMap<AccountId, u64>,
    /// Accounts with a change made on this device since the sync driver
    /// last asked (sync's own writes do not count).
    pub(crate) changed_accounts: HashSet<AccountId>,
    /// The shared workspaces (#131) and the account each is synced with.
    /// One whose first pull is still to come is not in `workspaces` yet.
    pub(crate) shared: HashMap<WorkspaceId, (AccountId, SharedMark)>,
    /// Invitations to an account, as of its last sync.
    pub(crate) invitations: HashMap<AccountId, Vec<Invitation>>,
    /// See [`Self::take_removed`].
    pub(crate) removed: Vec<RemovedWorkspace>,
    /// Server workspaces deleted on this device whose deletion has not
    /// reached the server yet: hidden, kept until a round pushes it.
    pending_delete: HashMap<WorkspaceId, (AccountId, Workspace)>,
    next_gen: u64,
    pub(crate) revision: u64,
}

/// A workspace deleted on another device, or a shared one the person is no
/// longer in, removed here (the app closes the tabs of its hosts and says
/// so: [`crate::shared::removed_text`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedWorkspace {
    pub id: WorkspaceId,
    pub name: String,
    pub hosts: Vec<opnterm_core::ids::HostId>,
    /// Why, for a shared one.
    pub why: Option<GoneWhy>,
    /// Changes made here that went with it.
    pub unsent: usize,
}

/// A workspace of the account as the server knows it (its synced name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteWorkspace {
    pub id: WorkspaceId,
    pub name: String,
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
        let ws_account: HashMap<WorkspaceId, AccountId> = store
            .workspace_accounts()?
            .into_iter()
            .filter_map(|(w, a)| Some((w, a?)))
            .collect();
        let accounts = store.accounts()?;
        // A server workspace whose name record is deleted is on its way out.
        let mut pending_delete = HashMap::new();
        let mut kept = Vec::new();
        for w in workspaces {
            match ws_account.get(&w.id) {
                Some(a) if store.workspace_info_deleted(w.id)? => {
                    pending_delete.insert(w.id, (*a, w));
                }
                _ => kept.push(w),
            }
        }
        let workspaces = kept;
        let shared = (store.shared_marks()?.into_iter())
            .map(|(ws, a, mark)| (ws, (a, mark)))
            .collect();
        Ok(Self {
            shared,
            invitations: HashMap::new(),
            removed: Vec::new(),
            store,
            workspaces,
            headers,
            accounts,
            ws_account,
            local_vaults: HashMap::new(),
            account_vaults: HashMap::new(),
            snapshots: HashMap::new(),
            server_status: HashMap::new(),
            unlock_gen: HashMap::new(),
            account_gen: HashMap::new(),
            changed_accounts: HashSet::new(),
            pending_delete,
            next_gen: 0,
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
        let id = self.insert_workspace_row(WorkspaceId::new(), name, kind, header, None)?;
        self.unlock_with(id, vault)?;
        Ok(id)
    }

    /// A new Local workspace with the same master password (and recovery
    /// key) as the unlocked Local workspace `like`, left unlocked. Used to
    /// restore several workspaces from a backup under one password. Other
    /// new Local workspaces get their own vault; these share `like`'s
    /// header, and [`AppData::set_vault_header`] changes the password of
    /// every workspace sharing it.
    pub fn add_local_workspace_like(
        &mut self,
        name: &str,
        like: WorkspaceId,
    ) -> Result<WorkspaceId, DataError> {
        if self.account_of(like).is_some() {
            return Err(DataError::Invalid(
                "a server workspace\u{2019}s password cannot be shared".into(),
            ));
        }
        let vault = self.local_vaults.get(&like).ok_or(DataError::Locked)?;
        let header = self.headers.get(&like).ok_or(DataError::Locked)?.clone();
        let vault = vault.duplicate();
        self.add_workspace(name, WorkspaceKind::Local, vault, header)
    }

    fn insert_workspace_row(
        &mut self,
        id: WorkspaceId,
        name: &str,
        kind: WorkspaceKind,
        header: VaultHeader,
        account: Option<AccountId>,
    ) -> Result<WorkspaceId, DataError> {
        let ws = Workspace {
            id,
            name: name.to_string(),
            kind,
            defaults: HostSettings::default(),
        };
        self.store.create_workspace(&ws, &header)?;
        if let Some(a) = account {
            if let Err(e) = self.store.set_workspace_account(id, Some(a.0)) {
                let _ = self.store.remove_workspace(id);
                return Err(e.into());
            }
            self.ws_account.insert(id, a);
        }
        self.workspaces.push(ws);
        self.headers.insert(id, header);
        self.revision += 1;
        Ok(id)
    }

    /// Stores a new server account (format-2 header, cached here so it
    /// unlocks offline) with its sign-in and a first workspace, and leaves
    /// it unlocked and signed in.
    pub fn add_server_workspace(
        &mut self,
        name: &str,
        url: &str,
        vault: UnlockedVault,
        header: VaultHeader,
        session: &ServerSessionRecord,
    ) -> Result<WorkspaceId, DataError> {
        if !header.is_server() {
            return Err(DataError::Vault(VaultError::Malformed));
        }
        let account = AccountId(session.user_id);
        if self.account(account).is_some() {
            return Err(DataError::Store(StoreError::Corrupt(
                "this account is already on this computer".into(),
            )));
        }
        let row = AccountRow {
            id: account,
            url: url.to_string(),
            email: session.email.clone(),
            vault_header: header.clone(),
            session: Some(seal_session(&vault, account, session)?),
        };
        self.store.save_account(&row)?;
        self.accounts.push(row);
        let kind = WorkspaceKind::Server {
            url: url.to_string(),
        };
        let id = match self.insert_workspace_row(
            WorkspaceId::new(),
            name,
            kind,
            header,
            Some(account),
        ) {
            Ok(id) => id,
            Err(e) => {
                let _ = self.store.delete_account(account);
                self.accounts.retain(|a| a.id != account);
                return Err(e);
            }
        };
        self.unlock_account_with(account, vault)?;
        self.set_account_status(account, ServerStatus::SignedIn);
        Ok(id)
    }

    // ----- accounts -----

    /// The server accounts on this device.
    pub fn accounts(&self) -> &[AccountRow] {
        &self.accounts
    }

    pub fn account(&self, a: AccountId) -> Option<&AccountRow> {
        self.accounts.iter().find(|r| r.id == a)
    }

    /// The account a server workspace belongs to (`None` for Local ones,
    /// and for a 3.1 server workspace until its first unlock).
    pub fn account_of(&self, ws: WorkspaceId) -> Option<AccountId> {
        self.ws_account.get(&ws).copied()
    }

    /// The account's workspaces, in store order.
    pub fn workspaces_of(&self, a: AccountId) -> Vec<WorkspaceId> {
        self.workspaces
            .iter()
            .map(|w| w.id)
            .filter(|w| self.ws_account.get(w) == Some(&a))
            .collect()
    }

    /// The account's workspaces including those deleted here whose
    /// deletion still has to be pushed.
    fn sync_workspaces_of(&self, a: AccountId) -> Vec<WorkspaceId> {
        let mut v = self.workspaces_of(a);
        // The account's look and skins (#112), under their hidden id.
        v.push(opnterm_core::look::account_look_workspace(a));
        v.extend(
            self.pending_delete
                .iter()
                .filter(|(_, (acct, _))| *acct == a)
                .map(|(w, _)| *w),
        );
        v
    }

    /// (server base URL, email) of every account here, for refusing the
    /// same account twice.
    pub fn account_pairs(&self) -> Vec<(String, String)> {
        self.accounts
            .iter()
            .map(|a| (a.url.clone(), a.email.clone()))
            .collect()
    }

    pub fn is_account_unlocked(&self, a: AccountId) -> bool {
        self.account_vaults.contains_key(&a)
    }

    // ----- the account's look (#112) -----

    fn look_repo(&self, a: AccountId) -> Result<WorkspaceRepo<'_>, DataError> {
        let vault = self.account_vaults.get(&a).ok_or(DataError::Locked)?;
        Ok(WorkspaceRepo {
            store: &self.store,
            vault,
            workspace: opnterm_core::look::account_look_workspace(a),
        })
    }

    /// The account's synced look; `None` until a device saved one.
    pub fn account_look(&self, a: AccountId) -> Result<Option<Look>, DataError> {
        Ok(self.look_repo(a)?.look()?)
    }

    /// Saves the account's look (it syncs to the account's devices).
    pub fn save_account_look(&mut self, a: AccountId, look: &Look) -> Result<(), DataError> {
        if self.account_look(a)?.as_ref() == Some(look) {
            return Ok(());
        }
        self.look_repo(a)?.save_look(look)?;
        self.changed_accounts.insert(a);
        Ok(())
    }

    /// The imported skins the account syncs.
    pub fn account_skins(&self, a: AccountId) -> Result<Vec<SyncedSkin>, DataError> {
        Ok(self.look_repo(a)?.synced_skins()?)
    }

    /// Syncs an imported skin's text files; `false` when they are too
    /// large to sync (the skin stays on this device).
    pub fn save_account_skin(
        &mut self,
        a: AccountId,
        skin: &SyncedSkin,
    ) -> Result<bool, DataError> {
        if self.account_skins(a)?.iter().any(|s| s == skin) {
            return Ok(true);
        }
        let saved = self.look_repo(a)?.save_synced_skin(skin)?;
        if saved {
            self.changed_accounts.insert(a);
        }
        Ok(saved)
    }

    /// Stops syncing an imported skin (deleted here: it goes everywhere).
    pub fn delete_account_skin(&mut self, a: AccountId, id: &str) -> Result<(), DataError> {
        self.look_repo(a)?.delete_synced_skin(id)?;
        self.changed_accounts.insert(a);
        Ok(())
    }

    /// The vault of an unlocked account (sync seals and opens items with it).
    pub fn account_vault(&self, a: AccountId) -> Option<&UnlockedVault> {
        self.account_vaults.get(&a)
    }

    /// The store, for sync rounds (they only run while the account is
    /// unlocked, on the app's thread).
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The stored sign-in of an unlocked account.
    pub fn account_session(&self, a: AccountId) -> Result<Option<ServerSessionRecord>, DataError> {
        let vault = self.account_vaults.get(&a).ok_or(DataError::Locked)?;
        let row = self.account(a).ok_or(DataError::Locked)?;
        match &row.session {
            Some(sealed) => Ok(Some(open_session(vault, a, sealed)?)),
            None => Ok(None),
        }
    }

    /// Stores the account's sign-in (e.g. a rotated refresh token). A
    /// sign-in for a different user id gives the account that id (a 3.1
    /// workspace upgraded while signed out had a stand-in id).
    pub fn save_account_session(
        &mut self,
        a: AccountId,
        s: &ServerSessionRecord,
    ) -> Result<AccountId, DataError> {
        if !self.account_vaults.contains_key(&a) {
            return Err(DataError::Locked);
        }
        let real = AccountId(s.user_id);
        let a = if real != a {
            self.rekey_account(a, real)?;
            real
        } else {
            a
        };
        let vault = self.account_vaults.get(&a).ok_or(DataError::Locked)?;
        let sealed = seal_session(vault, a, s)?;
        self.store.set_account_session(a, Some(&sealed))?;
        if let Some(row) = self.accounts.iter_mut().find(|r| r.id == a) {
            row.session = Some(sealed);
            if row.email != s.email {
                row.email = s.email.clone();
                self.store.save_account(row)?;
            }
        }
        Ok(a)
    }

    /// Forgets the account's sign-in (signed out).
    pub fn clear_account_session(&mut self, a: AccountId) -> Result<(), DataError> {
        if !self.account_vaults.contains_key(&a) {
            return Err(DataError::Locked);
        }
        self.store.set_account_session(a, None)?;
        if let Some(row) = self.accounts.iter_mut().find(|r| r.id == a) {
            row.session = None;
        }
        Ok(())
    }

    fn rekey_account(&mut self, old: AccountId, new: AccountId) -> Result<(), DataError> {
        self.store.rekey_account(old, new)?;
        for row in self.accounts.iter_mut().filter(|r| r.id == old) {
            row.id = new;
            row.session = None;
        }
        for v in self.ws_account.values_mut().filter(|v| **v == old) {
            *v = new;
        }
        for (a, _) in self.shared.values_mut().filter(|(a, _)| *a == old) {
            *a = new;
        }
        if let Some(v) = self.account_vaults.remove(&old) {
            self.account_vaults.insert(new, v);
        }
        if let Some(s) = self.server_status.remove(&old) {
            self.server_status.insert(new, s);
        }
        if let Some(g) = self.account_gen.remove(&old) {
            self.account_gen.insert(new, g);
        }
        self.revision += 1;
        Ok(())
    }

    /// Which unlock of the account this is (`None` while locked).
    pub fn account_generation(&self, a: AccountId) -> Option<u64> {
        self.account_gen.get(&a).copied()
    }

    pub fn account_status(&self, a: AccountId) -> Option<ServerStatus> {
        self.server_status.get(&a).copied()
    }

    /// Ignored while the account is locked (locking forgets the state).
    pub fn set_account_status(&mut self, a: AccountId, status: ServerStatus) {
        if self.is_account_unlocked(a) && self.server_status.insert(a, status) != Some(status) {
            self.revision += 1;
        }
    }

    /// Unlocks every workspace of the account with its (already derived)
    /// vault, and loads their data.
    pub fn unlock_account_with(
        &mut self,
        a: AccountId,
        vault: UnlockedVault,
    ) -> Result<(), DataError> {
        if self.account(a).is_none() {
            return Err(DataError::Locked);
        }
        self.account_vaults.insert(a, vault);
        let list = self.workspaces_of(a);
        for ws in &list {
            if let Err(e) = self.reload(*ws) {
                self.account_vaults.remove(&a);
                for w in &list {
                    self.snapshots.remove(w);
                }
                return Err(e);
            }
        }
        self.next_gen += 1;
        self.account_gen.insert(a, self.next_gen);
        for ws in list {
            self.unlock_gen.insert(ws, self.next_gen);
        }
        self.revision += 1;
        Ok(())
    }

    /// Gives a 3.1 server workspace (its sign-in kept as a record of the
    /// workspace) an account row: the sign-in moves into the row, sealed
    /// with the account key, and the record is deleted. A workspace that
    /// was signed out gets a stand-in account id until the next sign-in.
    fn migrate_3_1(
        &mut self,
        ws: WorkspaceId,
        vault: &UnlockedVault,
    ) -> Result<AccountId, DataError> {
        let w = self.workspace(ws).ok_or(DataError::Locked)?.clone();
        let WorkspaceKind::Server { url } = &w.kind else {
            return Err(DataError::Locked);
        };
        let header = self.headers.get(&ws).ok_or(DataError::Locked)?.clone();
        let repo = WorkspaceRepo {
            store: &self.store,
            vault,
            workspace: ws,
        };
        let record = repo.server_session()?;
        let (id, email) = match &record {
            Some(r) => (AccountId(r.user_id), r.email.clone()),
            None => (AccountId(ws.0), w.name.clone()),
        };
        if self.account(id).is_none() {
            let row = AccountRow {
                id,
                url: url.clone(),
                email,
                vault_header: header,
                session: record
                    .as_ref()
                    .map(|r| seal_session(vault, id, r))
                    .transpose()?,
            };
            self.store.save_account(&row)?;
            self.accounts.push(row);
        }
        self.store.set_workspace_account(ws, Some(id.0))?;
        self.ws_account.insert(ws, id);
        repo.delete_server_session()?;
        Ok(id)
    }

    /// After the first pull of a device: adds the account's workspaces this
    /// device does not have yet, and drops a workspace of the account that
    /// never synced and holds nothing (the empty one a sign-in created) in
    /// favour of them. A workspace with records is kept, and uploaded as one
    /// more workspace of the account by the next push.
    pub fn adopt_remote_workspaces(
        &mut self,
        a: AccountId,
        remote: &[RemoteWorkspace],
    ) -> Result<(), DataError> {
        self.account(a).ok_or(DataError::Locked)?;
        for r in remote {
            if self.workspace(r.id).is_some() {
                continue;
            }
            // Deleted here, but renamed on another device meanwhile (an
            // edit beats a delete): it stays.
            if let Some((acct, w)) = self.pending_delete.remove(&r.id) {
                self.ws_account.insert(w.id, acct);
                self.workspaces.push(w);
                if self.is_account_unlocked(a) {
                    self.reload(r.id)?;
                    if let Some(g) = self.account_gen.get(&a) {
                        self.unlock_gen.insert(r.id, *g);
                    }
                }
                continue;
            }
            self.add_remote(a, r)?;
        }
        if !remote.is_empty() {
            for ws in self.workspaces_of(a) {
                if remote.iter().any(|r| r.id == ws) {
                    continue;
                }
                if !self.store.workspace_ever_synced(ws)?
                    && !self.store.workspace_has_records(ws)?
                {
                    self.forget_workspace(ws)?;
                }
            }
        }
        Ok(())
    }

    /// Adds a workspace of the account this device does not have.
    pub(crate) fn add_remote(
        &mut self,
        a: AccountId,
        r: &RemoteWorkspace,
    ) -> Result<(), DataError> {
        let row = self.account(a).ok_or(DataError::Locked)?.clone();
        let kind = WorkspaceKind::Server { url: row.url };
        self.insert_workspace_row(r.id, &r.name, kind, row.vault_header, Some(a))?;
        if self.is_account_unlocked(a) {
            self.reload(r.id)?;
            if let Some(g) = self.account_gen.get(&a) {
                self.unlock_gen.insert(r.id, *g);
            }
        }
        Ok(())
    }

    /// Removes a workspace from this device (its records too).
    pub(crate) fn forget_workspace(&mut self, ws: WorkspaceId) -> Result<(), DataError> {
        self.store.remove_workspace(ws)?;
        opnterm_vault::biometric::forget(ws.0);
        self.workspaces.retain(|w| w.id != ws);
        self.headers.remove(&ws);
        self.ws_account.remove(&ws);
        self.local_vaults.remove(&ws);
        self.snapshots.remove(&ws);
        self.unlock_gen.remove(&ws);
        self.shared.remove(&ws);
        self.pending_delete.remove(&ws);
        self.revision += 1;
        Ok(())
    }

    // ----- sync -----

    /// The accounts changed on this device since the last call.
    pub fn take_changed_accounts(&mut self) -> Vec<AccountId> {
        self.changed_accounts.drain().collect()
    }

    fn note_change(&mut self, ws: WorkspaceId) {
        if let Some(a) = self.account_of(ws) {
            self.changed_accounts.insert(a);
        }
    }

    /// The account's data for a sync round (`None` while locked). Its shared
    /// workspaces have rounds of their own ([`Self::shared_home`]).
    pub fn account_store(&self, a: AccountId) -> Option<(AccountStore<'_>, &UnlockedVault)> {
        let vault = self.account_vaults.get(&a)?;
        let mut workspaces = self.sync_workspaces_of(a);
        workspaces.retain(|ws| !self.shared.contains_key(ws));
        Some((
            AccountStore {
                store: &self.store,
                vault,
                account: a,
                workspaces,
                shared: self.shared_of(a),
            },
            vault,
        ))
    }

    /// Whether `ws` has changes its server doesn't have yet.
    pub fn has_unsent(&self, ws: WorkspaceId) -> bool {
        self.account_of(ws)
            .and_then(|a| self.account_vaults.get(&a))
            .and_then(|vault| self.store.dirty_records(vault, &[ws]).ok())
            .is_some_and(|d| !d.is_empty())
    }

    /// Between a round's pull and its push: adds the account's workspaces
    /// pulled in this round that this device lacks (dropping an empty,
    /// never-synced one in their favour), then gives every workspace of the
    /// account its synced name record if it has none yet.
    pub fn sync_pull_done(
        &mut self,
        a: AccountId,
        infos: &[(WorkspaceId, Option<String>)],
    ) -> Result<(), DataError> {
        let remote: Vec<RemoteWorkspace> = infos
            .iter()
            .filter_map(|(id, name)| {
                Some(RemoteWorkspace {
                    id: *id,
                    name: name.clone()?,
                })
            })
            .collect();
        self.adopt_remote_workspaces(a, &remote)?;
        for ws in self.workspaces_of(a) {
            // Deleted (here or elsewhere): never named again. A shared one
            // gets its name with its own round.
            if self.store.workspace_info_deleted(ws)? || self.shared.contains_key(&ws) {
                continue;
            }
            let name = self
                .workspace(ws)
                .map(|w| w.name.clone())
                .unwrap_or_default();
            let repo = self.repo(ws)?;
            if repo.workspace_info()?.is_none() {
                repo.save_workspace_info(&WorkspaceInfo { name })?;
            }
        }
        Ok(())
    }

    /// Before this device takes the data of a server that went back: a copy
    /// of its whole database next to it (`before-rollback/`; the newest
    /// three stay). `None` for a database in memory.
    pub fn copy_before_following(&self) -> Result<Option<std::path::PathBuf>, DataError> {
        let Some(dir) = (self.store.path()).and_then(|p| Some(p.parent()?.join("before-rollback")))
        else {
            return Ok(None);
        };
        let io = |e: std::io::Error| {
            DataError::Store(StoreError::Corrupt(format!(
                "cannot write {}: {e}",
                dir.display()
            )))
        };
        std::fs::create_dir_all(&dir).map_err(io)?;
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%.3fZ");
        let to = dir.join(format!("opnterm-{stamp}.db"));
        self.store.copy_to(&to)?;
        let mut all: Vec<_> = std::fs::read_dir(&dir)
            .map_err(io)?
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "db"))
            .collect();
        // Named by time.
        all.sort();
        for old in all.iter().rev().skip(3) {
            let _ = std::fs::remove_file(old);
        }
        Ok(Some(to))
    }

    /// The workspaces a server that went back knows nothing of
    /// (`RoundReport::vanished`): gone from this device, before
    /// [`Self::sync_pull_done`] could name them again. Returns what the
    /// caller has tabs of.
    pub fn drop_vanished(
        &mut self,
        a: AccountId,
        vanished: &[WorkspaceId],
    ) -> Result<Vec<RemovedWorkspace>, DataError> {
        let mut removed = Vec::new();
        for ws in vanished {
            if self.ws_account.get(ws) != Some(&a) {
                continue;
            }
            if let Some(w) = self.workspace(*ws) {
                removed.push(self.removed_workspace(w, None));
            }
            self.store.remove_workspace(*ws)?;
            opnterm_vault::biometric::forget(ws.0);
            self.pending_delete.remove(ws);
            self.workspaces.retain(|w| w.id != *ws);
            self.headers.remove(ws);
            self.ws_account.remove(ws);
            self.snapshots.remove(ws);
            self.unlock_gen.remove(ws);
            self.revision += 1;
        }
        Ok(removed)
    }

    /// The account's workspaces whose deletion (made here or on another
    /// device) the server has: it can be told to remove what is left of
    /// them. Whatever else of them was not pushed yet no longer matters.
    pub fn deleted_workspaces(&self, a: AccountId) -> Result<Vec<WorkspaceId>, DataError> {
        let vault = self.account_vaults.get(&a).ok_or(DataError::Locked)?;
        let mut out = Vec::new();
        for ws in self.sync_workspaces_of(a) {
            let id = workspace_info_id(ws);
            let pushed = match self.store.sync_record(vault, ws, id)? {
                Some(r) if r.deleted => self
                    .store
                    .sync_base(ws, id)?
                    .is_some_and(|(v, _)| v >= r.version),
                _ => false,
            };
            if pushed {
                out.push(ws);
            }
        }
        Ok(out)
    }

    // ----- handing workspaces to the server (#131) -----

    /// The account's workspaces to hand over. Not the empty one a sign-in
    /// makes, as long as nothing was saved in it: the account's own may
    /// still arrive and take its place. Nor a shared one: the server has it.
    fn server_workspaces(&self, a: AccountId) -> Result<Vec<WorkspaceId>, DataError> {
        let mut out = Vec::new();
        for ws in self.workspaces_of(a) {
            if self.shared.contains_key(&ws) {
                continue;
            }
            if self.store.workspace_ever_synced(ws)? || self.store.workspace_has_records(ws)? {
                out.push(ws);
            }
        }
        Ok(out)
    }

    /// What a move of the (unlocked, signed-in) account starts from.
    pub fn move_input(&self, a: AccountId) -> Result<MoveInput, DataError> {
        let session = self.account_session(a)?.ok_or(DataError::Locked)?;
        let server_workspaces = self.server_workspaces(a)?;
        let mut keys = HashMap::new();
        for ws in &server_workspaces {
            if let Some(k) = self.repo(*ws)?.workspace_key()?.and_then(|r| r.key()) {
                keys.insert(*ws, k);
            }
        }
        Ok(MoveInput {
            user: session.user_id,
            pinned: session.sessions_key,
            server_workspaces,
            keys,
        })
    }

    /// Keeps what a move ended with: the keys (as synced: the server has
    /// them), the server's key the person agreed to, and not the keys it
    /// refused.
    pub fn finish_move(&mut self, a: AccountId, r: MoveReport) -> Result<(), DataError> {
        for (ws, key, version) in &r.new_keys {
            let vault = self.account_vaults.get(&a).ok_or(DataError::Locked)?;
            let record = LocalRecord {
                workspace: *ws,
                id: workspace_key_id(*ws),
                kind: RecordKind::WorkspaceKey,
                version: *version,
                deleted: false,
                payload: serde_json::to_vec(&WorkspaceKeyRecord::new(key))
                    .map_err(|e| StoreError::Corrupt(e.to_string()))?,
                updated_at_ms: crate::now_ms(),
            };
            let env =
                Envelope::from_local(&record).map_err(|e| StoreError::Corrupt(e.user_message()))?;
            let base = seal(vault, record.id, *version, &env);
            let batch = [Applied::agreed(record, base)];
            self.store.apply_synced(vault, &batch, None)?;
        }
        for ws in &r.dropped {
            self.store.forget_record(*ws, workspace_key_id(*ws))?;
        }
        if let Some(pin) = r.pin {
            let mut session = self.account_session(a)?.ok_or(DataError::Locked)?;
            session.sessions_key = Some(pin);
            self.save_account_session(a, &session)?;
        }
        Ok(())
    }

    /// The account's workspaces that still have to be handed over.
    pub fn unregistered(&self, a: AccountId) -> Result<Vec<WorkspaceId>, DataError> {
        let mut out = Vec::new();
        for ws in self.server_workspaces(a)? {
            if self.repo(ws)?.workspace_key()?.is_none() {
                out.push(ws);
            }
        }
        Ok(out)
    }

    /// After a round: workspaces deleted on another device go (returned,
    /// so the app can close their tabs), deletions made here that reached
    /// the server are finished, names follow their synced records, and
    /// changed workspaces are reloaded. `kept`: those of
    /// [`Self::deleted_workspaces`] the server could not be told to remove;
    /// they wait here for the next round.
    pub fn sync_round_done(
        &mut self,
        a: AccountId,
        changed: &[WorkspaceId],
        kept: &[WorkspaceId],
    ) -> Result<Vec<RemovedWorkspace>, DataError> {
        let mut removed = Vec::new();
        if !self.account_vaults.contains_key(&a) {
            return Err(DataError::Locked);
        }
        for ws in self.workspaces_of(a) {
            if self.store.workspace_info_deleted(ws)? {
                let w = self.workspace(ws).cloned().ok_or(DataError::Locked)?;
                removed.push(self.removed_workspace(&w, None));
                self.workspaces.retain(|x| x.id != ws);
                self.snapshots.remove(&ws);
                self.unlock_gen.remove(&ws);
                self.pending_delete.insert(ws, (a, w));
                opnterm_vault::biometric::forget(ws.0);
                self.revision += 1;
            }
        }
        for ws in self.deleted_workspaces(a)? {
            if !kept.contains(&ws) {
                self.store.remove_workspace(ws)?;
                self.pending_delete.remove(&ws);
                self.ws_account.remove(&ws);
                self.headers.remove(&ws);
            }
        }
        for ws in self.workspaces_of(a) {
            self.follow_name(ws)?;
        }
        for ws in changed {
            if self.ws_account.get(ws) == Some(&a) && self.is_unlocked(*ws) {
                self.reload(*ws)?;
            }
        }
        Ok(removed)
    }

    /// A workspace is called what its synced name record says.
    pub(crate) fn follow_name(&mut self, ws: WorkspaceId) -> Result<(), DataError> {
        let Ok(repo) = self.repo(ws) else {
            return Ok(());
        };
        if let Some(info) = repo.workspace_info()?
            && self.workspace(ws).is_some_and(|w| w.name != info.name)
        {
            self.store.rename_workspace(ws, &info.name)?;
            if let Some(w) = self.workspaces.iter_mut().find(|w| w.id == ws) {
                w.name = info.name;
            }
            self.revision += 1;
        }
        Ok(())
    }

    // ----- managing workspaces -----

    /// A new Local workspace (its own vault and master password), any time.
    /// Derives the key on the calling thread; the app uses
    /// [`AppData::add_workspace`] with a vault made on its runtime.
    pub fn create_local_workspace(
        &mut self,
        name: &str,
        password: &str,
        kdf: KdfParams,
    ) -> Result<(WorkspaceId, RecoveryKey), DataError> {
        let name =
            validate_workspace_name(name).map_err(|e| DataError::Invalid(e.text().into()))?;
        self.create_workspace(&name, WorkspaceKind::Local, password, kdf)
    }

    /// A new workspace of an unlocked account; it syncs (offline, it
    /// waits).
    pub fn create_server_workspace(
        &mut self,
        a: AccountId,
        name: &str,
    ) -> Result<WorkspaceId, DataError> {
        let name =
            validate_workspace_name(name).map_err(|e| DataError::Invalid(e.text().into()))?;
        if !self.is_account_unlocked(a) {
            return Err(DataError::Locked);
        }
        let row = self.account(a).ok_or(DataError::Locked)?.clone();
        let kind = WorkspaceKind::Server { url: row.url };
        let ws =
            self.insert_workspace_row(WorkspaceId::new(), &name, kind, row.vault_header, Some(a))?;
        if let Some(g) = self.account_gen.get(&a) {
            self.unlock_gen.insert(ws, *g);
        }
        self.write(ws, |r| {
            r.save_workspace_info(&WorkspaceInfo { name: name.clone() })
        })?;
        Ok(ws)
    }

    /// Renames a workspace. A server workspace's name syncs (it must be
    /// unlocked; offline the rename waits); a Local one's stays here.
    pub fn rename_workspace(&mut self, ws: WorkspaceId, name: &str) -> Result<(), DataError> {
        let name =
            validate_workspace_name(name).map_err(|e| DataError::Invalid(e.text().into()))?;
        if self.workspace(ws).is_none() {
            return Err(DataError::Locked);
        }
        if self.account_of(ws).is_some() {
            self.write(ws, |r| {
                r.save_workspace_info(&WorkspaceInfo { name: name.clone() })
            })?;
        }
        self.store.rename_workspace(ws, &name)?;
        if let Some(w) = self.workspaces.iter_mut().find(|w| w.id == ws) {
            w.name = name;
        }
        self.revision += 1;
        Ok(())
    }

    /// Deletes a workspace. Local: its row and every record, now, for
    /// good. Server: every record and its name are deleted (that syncs, so
    /// every device of the account removes it); it disappears here at once
    /// and leaves the store once the deletion reached the server. The last
    /// workspace of an account can go (the account stays signed in).
    pub fn delete_workspace(&mut self, ws: WorkspaceId) -> Result<(), DataError> {
        if self.workspace(ws).is_none() {
            return Err(DataError::Locked);
        }
        if self.shared.contains_key(&ws) {
            return Err(DataError::Invalid(SHARED_ON_SERVER.into()));
        }
        let Some(a) = self.account_of(ws) else {
            return self.forget_workspace(ws);
        };
        if !self.store.workspace_ever_synced(ws)? {
            // The server never heard of it.
            if !self.is_account_unlocked(a) {
                return Err(DataError::Locked);
            }
            return self.forget_workspace(ws);
        }
        let ids = self.store.live_synced_ids(ws)?;
        let repo = self.repo(ws)?;
        let info = workspace_info_id(ws);
        // The name last, so a stop half-way leaves a workspace, not a
        // deleted name over live records. The workspace's key stays until
        // the deletions, sealed with it, are pushed.
        let key = workspace_key_id(ws);
        for id in ids.iter().filter(|id| ![info, key].contains(id)) {
            repo.delete(*id)?;
        }
        repo.delete(info)?;
        // Make sure a deletion marker exists even if the name was never
        // saved (it was, on any device that synced it).
        if !self.store.workspace_info_deleted(ws)? {
            repo.save_workspace_info(&WorkspaceInfo {
                name: String::new(),
            })?;
            repo.delete(info)?;
        }
        // A deletion of something never pushed is not pushed either. This
        // one must be, when only the workspace's key reached the server.
        if self.store.sync_base(ws, info)?.is_none() {
            let vault = self.account_vaults.get(&a).ok_or(DataError::Locked)?;
            if let Some(record) = self.store.sync_record(vault, ws, info)? {
                let env = Envelope::from_local(&record)
                    .map_err(|e| StoreError::Corrupt(e.user_message()))?;
                let nothing = Applied {
                    synced_version: 0,
                    base_ciphertext: seal(vault, info, 0, &env),
                    record,
                    only_if_version: None,
                };
                self.store.apply_synced(vault, &[nothing], None)?;
            }
        }
        self.note_change(ws);
        let w = self.workspace(ws).cloned().ok_or(DataError::Locked)?;
        self.workspaces.retain(|x| x.id != ws);
        self.snapshots.remove(&ws);
        self.unlock_gen.remove(&ws);
        self.pending_delete.insert(ws, (a, w));
        opnterm_vault::biometric::forget(ws.0);
        self.revision += 1;
        Ok(())
    }

    /// Removes an account and all its workspaces from this computer only
    /// (the server keeps everything; signing in again brings it back).
    pub fn remove_account(&mut self, a: AccountId) -> Result<(), DataError> {
        let mut all = self.sync_workspaces_of(a);
        // One whose first pull did not come yet too.
        all.extend(self.shared_of(a));
        self.invitations.remove(&a);
        for ws in all {
            self.shared.remove(&ws);
            self.store.remove_workspace(ws)?;
            opnterm_vault::biometric::forget(ws.0);
            self.pending_delete.remove(&ws);
            self.workspaces.retain(|w| w.id != ws);
            self.headers.remove(&ws);
            self.ws_account.remove(&ws);
            self.snapshots.remove(&ws);
            self.unlock_gen.remove(&ws);
        }
        self.store.delete_account(a)?;
        self.accounts.retain(|r| r.id != a);
        self.account_vaults.remove(&a);
        self.server_status.remove(&a);
        self.account_gen.remove(&a);
        self.revision += 1;
        Ok(())
    }

    /// The workspace's conflict notices, newest first.
    pub fn conflicts(&self, ws: WorkspaceId) -> Result<Vec<(Uuid, ConflictNotice)>, DataError> {
        Ok(self.repo(ws)?.conflicts()?)
    }

    /// Writes a notice's losing copy back (it then syncs) and drops the
    /// notice.
    pub fn restore_conflict(&mut self, ws: WorkspaceId, notice: Uuid) -> Result<(), DataError> {
        self.write(ws, |r| r.restore_conflict(notice))
    }

    pub fn dismiss_conflict(&mut self, ws: WorkspaceId, notice: Uuid) -> Result<(), DataError> {
        self.repo(ws)?.dismiss_conflict(notice)?;
        self.revision += 1;
        Ok(())
    }

    /// What Settings calls a record of the account: its name, else "an
    /// item".
    pub fn record_label(&self, a: AccountId, id: Uuid) -> String {
        for ws in self.workspaces_of(a) {
            let Some(s) = self.snapshot(ws) else { continue };
            let name = s
                .hosts
                .iter()
                .find(|h| h.id.0 == id)
                .map(|h| h.name.clone())
                .or_else(|| {
                    s.folders
                        .iter()
                        .find(|f| f.id.0 == id)
                        .map(|f| f.name.clone())
                })
                .or_else(|| {
                    s.credentials
                        .iter()
                        .find(|c| c.id.0 == id)
                        .map(|c| c.name.clone())
                })
                .or_else(|| {
                    s.snippets
                        .iter()
                        .find(|x| x.id.0 == id)
                        .map(|x| x.name.clone())
                });
            if let Some(n) = name {
                return n;
            }
        }
        "an item".into()
    }

    /// How many records of the account the server holds (Settings).
    pub fn synced_count(&self, a: AccountId) -> u64 {
        self.store.synced_count(&self.workspaces_of(a)).unwrap_or(0)
    }

    /// Copies the hosts of Local workspace `source` (all of it, or the
    /// selection) into server workspace `target`, with their folders,
    /// credentials (secrets included), snippets and host keys. New ids;
    /// references follow; a host that clashes with one already there is
    /// left out (the one there stays). Nothing is written to disk and `source` is
    /// left as it is.
    pub fn copy_from_local(
        &mut self,
        source: WorkspaceId,
        target: WorkspaceId,
        selection: &Selection,
    ) -> Result<ImportPreview, DataError> {
        if self.account_of(source).is_some() || self.account_of(target).is_none() {
            return Err(DataError::Store(StoreError::Corrupt(
                "copy from a Local workspace into a server workspace".into(),
            )));
        }
        let snap = self.snapshot(source).ok_or(DataError::Locked)?;
        let bundle = export_bundle(snap, selection, true);
        // A host with the same name and address is the same machine: the
        // one already there stays, rather than a second "(imported)" copy.
        self.import(target, bundle, None, ConflictPolicy::Skip, true)
    }

    /// Moves the hosts and folders of `selection` (everything when empty)
    /// from `source` into `target` (in folder `into`), with what they need
    /// (credentials, host keys, networks), then deletes them from
    /// `source` (#88). Credentials and snippets stay in `source` too.
    /// Returns how many hosts moved.
    pub fn move_to(
        &mut self,
        source: WorkspaceId,
        target: WorkspaceId,
        selection: &Selection,
        into: Option<FolderId>,
    ) -> Result<usize, DataError> {
        if source == target {
            return Err(DataError::Invalid("Choose another workspace.".into()));
        }
        if !self.is_unlocked(target) {
            return Err(DataError::Locked);
        }
        // Before anything is copied: it is deleted from there after.
        self.check_edit(source)?;
        let ws = self.workspace(source).ok_or(DataError::Locked)?.clone();
        let snap = self.snapshot(source).ok_or(DataError::Locked)?;
        let plan =
            opnterm_core::moving::plan_move(&ws, snap, selection).map_err(DataError::Invalid)?;
        // As copy_from_local: the same host already there is kept, not doubled.
        self.import(target, plan.bundle, into, ConflictPolicy::Skip, true)?;
        self.write(source, |r| {
            for h in &plan.hosts {
                r.delete(h.0)?;
            }
            for f in &plan.folders {
                r.delete(f.0)?;
            }
            Ok(())
        })?;
        self.forget_samples(source, &plan.hosts);
        Ok(plan.hosts.len())
    }

    // ----- per workspace (server workspaces act on their account) -----

    /// The stored sign-in of an unlocked server workspace's account.
    pub fn server_session(
        &self,
        ws: WorkspaceId,
    ) -> Result<Option<ServerSessionRecord>, DataError> {
        self.account_session(self.account_of(ws).ok_or(DataError::Locked)?)
    }

    /// Stores the sign-in of the workspace's account.
    pub fn save_server_session(
        &mut self,
        ws: WorkspaceId,
        s: &ServerSessionRecord,
    ) -> Result<(), DataError> {
        let a = self.account_of(ws).ok_or(DataError::Locked)?;
        self.save_account_session(a, s).map(|_| ())
    }

    /// Forgets the sign-in of the workspace's account (signed out).
    pub fn clear_server_session(&mut self, ws: WorkspaceId) -> Result<(), DataError> {
        self.clear_account_session(self.account_of(ws).ok_or(DataError::Locked)?)
    }

    /// Which unlock of `ws` this is (`None` while locked). Each unlock gets
    /// a new number.
    pub fn unlock_generation(&self, ws: WorkspaceId) -> Option<u64> {
        self.unlock_gen.get(&ws).copied()
    }

    /// The sign-in state of an unlocked server workspace's account.
    pub fn server_status(&self, ws: WorkspaceId) -> Option<ServerStatus> {
        self.account_status(self.account_of(ws)?)
    }

    /// Ignored while `ws` is locked (locking forgets the state).
    pub fn set_server_status(&mut self, ws: WorkspaceId, status: ServerStatus) {
        if let Some(a) = self.account_of(ws) {
            self.set_account_status(a, status);
        }
    }

    /// The vault header of `ws` (to unlock it, or to change its password).
    pub fn header(&self, ws: WorkspaceId) -> Option<&VaultHeader> {
        self.headers.get(&ws)
    }

    /// Saves a new vault header for `ws` (a changed master password); for a
    /// server workspace, for its whole account.
    pub fn set_vault_header(
        &mut self,
        ws: WorkspaceId,
        header: VaultHeader,
    ) -> Result<(), DataError> {
        if !self.headers.contains_key(&ws) {
            return Err(DataError::Locked);
        }
        match self.account_of(ws) {
            Some(a) => {
                self.store.set_account_header(a, &header)?;
                for w in self.workspaces_of(a) {
                    self.headers.insert(w, header.clone());
                    // The password kept behind Touch ID is out of date.
                    opnterm_vault::biometric::forget(w.0);
                }
                if let Some(row) = self.accounts.iter_mut().find(|r| r.id == a) {
                    row.vault_header = header;
                }
            }
            None => {
                // Local workspaces restored from one backup share a master
                // password (the same key and recovery seal, see
                // `add_local_workspace_like`): a new password applies to
                // all of them, so the old one unlocks none.
                let old = self.headers.get(&ws).cloned();
                let siblings: Vec<WorkspaceId> = self
                    .headers
                    .iter()
                    .filter(|(w, h)| {
                        **w != ws
                            && self.account_of(**w).is_none()
                            && old.as_ref().is_some_and(|o| shares_local_key(o, h))
                    })
                    .map(|(w, _)| *w)
                    .collect();
                self.store.set_vault_header(ws, &header)?;
                self.headers.insert(ws, header.clone());
                opnterm_vault::biometric::forget(ws.0);
                // The password kept for the computer-login unlock is stale
                // too; the dialog that changed it stores the new one.
                opnterm_vault::login_unlock::forget(ws.0);
                for w in siblings {
                    self.store.set_vault_header(w, &header)?;
                    self.headers.insert(w, header.clone());
                    opnterm_vault::biometric::forget(w.0);
                    opnterm_vault::login_unlock::forget(w.0);
                }
            }
        }
        self.revision += 1;
        Ok(())
    }

    /// Whether no workspace exists yet (first run).
    pub fn needs_setup(&self) -> bool {
        self.workspaces.is_empty()
    }

    /// Locks `ws` (a server workspace: its whole account): drops the vault
    /// key and decrypted data.
    pub fn lock(&mut self, ws: WorkspaceId) {
        if let Some(a) = self.account_of(ws) {
            self.lock_account(a);
            return;
        }
        let had = self.local_vaults.remove(&ws).is_some();
        self.snapshots.remove(&ws);
        self.unlock_gen.remove(&ws);
        if had {
            self.revision += 1;
        }
    }

    /// Locks every workspace of the account.
    pub fn lock_account(&mut self, a: AccountId) {
        let had = self.account_vaults.remove(&a).is_some();
        for ws in self.workspaces_of(a) {
            self.snapshots.remove(&ws);
            self.unlock_gen.remove(&ws);
        }
        self.server_status.remove(&a);
        self.account_gen.remove(&a);
        if had {
            self.revision += 1;
        }
    }

    /// Locks every workspace. Returns whether anything was unlocked.
    pub fn lock_all(&mut self) -> bool {
        let any = self.any_unlocked();
        self.local_vaults.clear();
        self.account_vaults.clear();
        self.snapshots.clear();
        self.server_status.clear();
        self.unlock_gen.clear();
        self.account_gen.clear();
        if any {
            self.revision += 1;
        }
        any
    }

    /// Whether any workspace is unlocked.
    pub fn any_unlocked(&self) -> bool {
        !self.local_vaults.is_empty() || !self.account_vaults.is_empty()
    }

    /// Unlocks `ws` with an already-derived vault key and loads its data. A
    /// server workspace unlocks its whole account (one vault); a 3.1 one is
    /// given its account row first.
    pub fn unlock_with(&mut self, ws: WorkspaceId, vault: UnlockedVault) -> Result<(), DataError> {
        let Some(w) = self.workspace(ws) else {
            return Err(DataError::Locked);
        };
        let server = matches!(w.kind, WorkspaceKind::Server { .. });
        let account = match self.account_of(ws) {
            Some(a) => Some(a),
            None if server => Some(self.migrate_3_1(ws, &vault)?),
            None => None,
        };
        if let Some(a) = account {
            return self.unlock_account_with(a, vault);
        }
        self.local_vaults.insert(ws, vault);
        if let Err(e) = self.reload(ws) {
            self.local_vaults.remove(&ws);
            return Err(e);
        }
        self.next_gen += 1;
        self.unlock_gen.insert(ws, self.next_gen);
        Ok(())
    }

    /// Command history (#105) for `ws`, sealed with its vault; `None`
    /// while it is locked.
    pub fn seal_history(
        &self,
        ws: WorkspaceId,
        history: &opnterm_core::cmd_history::CommandHistory,
    ) -> Option<Vec<u8>> {
        self.vault(ws)
            .map(|v| crate::cmd_history::seal(v, ws, history))
    }

    /// A sealed command history file of `ws` read back; `None` while it is
    /// locked or if the file doesn't open.
    pub fn open_history(
        &self,
        ws: WorkspaceId,
        sealed: &[u8],
    ) -> Option<opnterm_core::cmd_history::CommandHistory> {
        crate::cmd_history::open(self.vault(ws)?, ws, sealed)
    }

    /// What only the unlocked workspace may read of an open tab (#147),
    /// sealed; `None` while it is locked.
    pub fn seal_open_tab(
        &self,
        ws: WorkspaceId,
        tab: &crate::open_tabs::HostDetails,
    ) -> Option<opnterm_proto::B64> {
        self.vault(ws).map(|v| crate::open_tabs::seal(v, ws, tab))
    }

    /// What [`Self::seal_open_tab`] made; `None` while the workspace is
    /// locked or if it doesn't open.
    pub fn open_open_tab(
        &self,
        ws: WorkspaceId,
        sealed: &opnterm_proto::B64,
    ) -> Option<crate::open_tabs::HostDetails> {
        crate::open_tabs::open(self.vault(ws)?, ws, sealed)
    }

    pub(crate) fn vault(&self, ws: WorkspaceId) -> Option<&UnlockedVault> {
        match self.account_of(ws) {
            Some(a) => self.account_vaults.get(&a),
            None => self.local_vaults.get(&ws),
        }
    }

    fn repo(&self, ws: WorkspaceId) -> Result<WorkspaceRepo<'_>, DataError> {
        let vault = self.vault(ws).ok_or(DataError::Locked)?;
        Ok(WorkspaceRepo {
            store: &self.store,
            vault,
            workspace: ws,
        })
    }

    /// Reloads a workspace's decrypted data (after a sync round wrote to it).
    pub fn reload(&mut self, ws: WorkspaceId) -> Result<(), DataError> {
        let repo = self.repo(ws)?;
        let snapshot = repo.snapshot()?;
        let defaults = repo.workspace_defaults()?.unwrap_or_default();
        if let Some(w) = self.workspaces.iter_mut().find(|w| w.id == ws) {
            w.defaults = defaults;
        }
        // Hosts gone from the data (deleted on another device and removed
        // by a sync) leave no device-local metrics behind.
        let live = snapshot.hosts.iter().map(|h| h.id).collect();
        if let Err(e) = self.store.prune_metrics(ws, &live) {
            eprintln!("opnterm: could not forget removed hosts' metrics: {e}");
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
        self.vault(ws).is_some()
    }

    /// The decrypted data of an unlocked workspace.
    pub fn snapshot(&self, ws: WorkspaceId) -> Option<&WorkspaceSnapshot> {
        self.snapshots.get(&ws)
    }

    /// The hosts of the other unlocked workspaces that are the same
    /// machine as `host` (#89), which may be a draft not saved yet in
    /// workspace `own`. Compared on this device only.
    pub fn same_machine_elsewhere(
        &self,
        own: WorkspaceId,
        host: &opnterm_core::model::Host,
    ) -> Vec<opnterm_core::same_machine::Elsewhere> {
        use opnterm_core::same_machine::{find_elsewhere, machine_key};
        let Some(mine) = self.workspace(own).and_then(|w| unlocked_space(self, w)) else {
            return Vec::new();
        };
        let key = machine_key(&mine, host);
        find_elsewhere(&self.unlocked_spaces(), own, &key)
    }

    fn unlocked_spaces(&self) -> Vec<opnterm_core::same_machine::Space<'_>> {
        self.workspaces
            .iter()
            .filter_map(|w| unlocked_space(self, w))
            .collect()
    }

    /// The other unlocked workspaces with a host that reaches `address`
    /// and `port` as `user` (#89): for an import's rows, by name.
    pub fn also_in(
        &self,
        own: WorkspaceId,
        protocol: opnterm_core::model::Protocol,
        address: &str,
        port: Option<u16>,
        user: &str,
    ) -> Vec<String> {
        let found = opnterm_core::same_machine::find_target_elsewhere(
            &self.unlocked_spaces(),
            own,
            protocol,
            address,
            port,
            user,
        );
        let mut names: Vec<String> = Vec::new();
        for e in found {
            if !names.contains(&e.workspace_name) {
                names.push(e.workspace_name);
            }
        }
        names
    }

    /// Input for [`crate::build_rows`].
    pub fn views(&self) -> Vec<WorkspaceView> {
        self.workspaces
            .iter()
            .map(|w| WorkspaceView {
                workspace: w.clone(),
                locked: !self.is_unlocked(w.id),
                snapshot: self.snapshots.get(&w.id).cloned(),
                account: self
                    .account_of(w.id)
                    .and_then(|a| self.account(a))
                    .map(|a| AccountLabel {
                        id: a.id,
                        email: a.email.clone(),
                        host: server_host(&a.url),
                    }),
            })
            .collect()
    }

    fn write(
        &mut self,
        ws: WorkspaceId,
        f: impl FnOnce(&WorkspaceRepo<'_>) -> Result<(), StoreError>,
    ) -> Result<(), DataError> {
        self.check_edit(ws)?;
        self.write_anyway(ws, f)
    }

    fn write_anyway(
        &mut self,
        ws: WorkspaceId,
        f: impl FnOnce(&WorkspaceRepo<'_>) -> Result<(), StoreError>,
    ) -> Result<(), DataError> {
        let r = f(&self.repo(ws)?);
        // Part of a batch may be saved even when it failed.
        self.note_change(ws);
        r?;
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

    /// Where the login of `host`, asked for when connecting, can be saved
    /// (`None`: nowhere, or its workspace is locked).
    pub fn offer_to_save_login(&self, host: HostId) -> Option<SaveOffer> {
        self.workspaces().iter().find_map(|w| {
            let s = self.snapshot(w.id)?;
            save_login::offer(host, &s.hosts, &s.folders, w)
        })
    }

    /// Saves a login that worked where the user chose. False: the host or
    /// its folder is gone, or its workspace was locked meanwhile.
    pub fn save_typed_login(&mut self, login: &TypedLogin) -> Result<bool, DataError> {
        let changed = self.workspaces().iter().find_map(|w| {
            let s = self.snapshot(w.id)?;
            save_login::with_login(login, &s.hosts, &s.folders)
        });
        match changed {
            Some(Changed::Host(h)) => self.save_host(&h).map(|()| true),
            Some(Changed::Folder(f)) => self.save_folder(&f).map(|()| true),
            None => Ok(false),
        }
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

    /// Saves a script of the library (#18), after checking it has a name
    /// and is small enough to sync.
    pub fn save_script(&mut self, s: &opnterm_core::scripts::Script) -> Result<(), DataError> {
        opnterm_core::scripts::check(s).map_err(|e| DataError::Invalid(e.to_string()))?;
        self.write(s.workspace, |r| r.save_script(s))
    }

    pub fn delete_script(
        &mut self,
        ws: WorkspaceId,
        id: opnterm_core::ids::ScriptId,
    ) -> Result<(), DataError> {
        self.write(ws, |r| r.delete(id.0))
    }

    /// Saves a backup destination (#21) after checking it. Folder
    /// destinations are kept on the device, not here.
    pub fn save_destination(
        &mut self,
        d: &opnterm_core::destinations::Destination,
    ) -> Result<(), DataError> {
        if matches!(d.place, opnterm_core::destinations::Place::Folder { .. }) {
            return Err(DataError::Invalid(
                "A folder destination is kept on this device.".into(),
            ));
        }
        opnterm_core::destinations::check(d).map_err(DataError::Invalid)?;
        self.write(d.workspace, |r| r.save_destination(d))
    }

    pub fn delete_destination(
        &mut self,
        ws: WorkspaceId,
        id: opnterm_core::ids::DestinationId,
    ) -> Result<(), DataError> {
        self.write(ws, |r| r.delete(id.0))
    }

    /// The workspace's SFTP and SMB destinations, by name (empty while
    /// locked).
    pub fn destinations(&self, ws: WorkspaceId) -> &[opnterm_core::destinations::Destination] {
        self.snapshot(ws).map_or(&[], |s| s.destinations.as_slice())
    }

    /// The workspace's scripts, by name (empty while locked).
    pub fn scripts(&self, ws: WorkspaceId) -> &[opnterm_core::scripts::Script] {
        self.snapshot(ws).map_or(&[], |s| s.scripts.as_slice())
    }

    /// The workspace's networks, by name (empty while locked).
    pub fn networks(&self, ws: WorkspaceId) -> &[opnterm_core::network::Network] {
        self.snapshot(ws).map_or(&[], |s| s.networks.as_slice())
    }

    pub fn save_network(&mut self, n: &opnterm_core::network::Network) -> Result<(), DataError> {
        self.write(n.workspace, |r| r.save_network(n))
    }

    /// Deletes the network and this device's key for it. Hosts set to it
    /// read as set to "None" (with a note) until changed.
    pub fn delete_network(
        &mut self,
        ws: WorkspaceId,
        id: opnterm_core::ids::NetworkId,
    ) -> Result<(), DataError> {
        self.write(ws, |r| r.delete_network(id))
    }

    /// Saves this device's key for a network (never synced or exported).
    pub fn save_network_key(
        &mut self,
        ws: WorkspaceId,
        key: &opnterm_core::network::NetworkKey,
    ) -> Result<(), DataError> {
        // Also for someone who may not change the workspace: it stays here.
        self.write_anyway(ws, |r| r.save_network_key(key))
    }

    /// This device's key for `network`, if it has made or imported one.
    /// Read from the vault each time; it is never in the snapshot.
    pub fn network_key(
        &self,
        ws: WorkspaceId,
        network: opnterm_core::ids::NetworkId,
    ) -> Result<Option<opnterm_core::network::NetworkKey>, DataError> {
        Ok(self.repo(ws)?.network_key(network)?)
    }

    /// Someone who may not change the workspace trusts a key for that one
    /// connection only: nothing is saved.
    pub fn save_known_host(
        &mut self,
        ws: WorkspaceId,
        k: &KnownHostEntry,
    ) -> Result<(), DataError> {
        if !self.can_edit(ws) {
            return Ok(());
        }
        self.write(ws, |r| r.save_known_host(k))
    }

    /// Forgets the saved host key of `host`:`port` (any algorithm).
    pub fn forget_known_host(
        &mut self,
        ws: WorkspaceId,
        host: &str,
        port: u16,
    ) -> Result<(), DataError> {
        self.write(ws, |r| r.forget_known_host(host, port).map(|_| ()))
    }

    /// Saves the workspace's Host defaults. Saving what is already there
    /// writes nothing: no new revision, so nothing to sync.
    pub fn save_workspace_defaults(
        &mut self,
        ws: WorkspaceId,
        d: &HostSettings,
    ) -> Result<(), DataError> {
        if self.workspace(ws).is_some_and(|w| w.defaults == *d) {
            return Ok(());
        }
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
        self.check_edit(ws)?;
        let result = apply_import(bundle, &self.repo(ws)?, target, policy, trust_host_keys);
        self.note_change(ws);
        // Reload even after a failure: part of the bundle may be saved. The
        // import's own error is the one to report.
        let reloaded = self.reload(ws);
        let preview = result.map_err(DataError::Import)?;
        reloaded.map(|()| preview)
    }

    /// [`AppData::import`], also returning where the file's records went
    /// (a restore rewrites the workspace defaults with it).
    pub fn import_mapped(
        &mut self,
        ws: WorkspaceId,
        bundle: ExportBundle,
        policy: ConflictPolicy,
        trust_host_keys: bool,
    ) -> Result<(ImportPreview, ImportMaps), DataError> {
        self.check_edit(ws)?;
        let result = apply_import_mapped(bundle, &self.repo(ws)?, None, policy, trust_host_keys);
        self.note_change(ws);
        let reloaded = self.reload(ws);
        let r = result.map_err(DataError::Import)?;
        reloaded.map(|()| r)
    }

    /// Deletes one record (host, folder or credential) of `ws`.
    pub fn delete(&mut self, ws: WorkspaceId, id: Uuid) -> Result<(), DataError> {
        self.write(ws, |r| r.delete(id))?;
        // A deleted host's Dashboard sample goes too (a no-op for other ids).
        self.forget_samples(ws, &[HostId(id)]);
        Ok(())
    }

    /// Drops the device-local Dashboard samples, metrics history and
    /// latest detail of deleted hosts. A failure only leaves stale figures
    /// behind, so it never fails the delete.
    fn forget_samples(&self, ws: WorkspaceId, hosts: &[HostId]) {
        for h in hosts {
            // Each is tried even if the other failed.
            let samples = self.store.delete_samples_for_host(ws, *h);
            let history = self.store.delete_history_for_host(ws, *h);
            for e in [samples.err(), history.err()].into_iter().flatten() {
                eprintln!("opnterm: could not forget a deleted host's metrics: {e}");
            }
        }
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
        })?;
        self.forget_samples(ws, &hosts);
        Ok(())
    }
}

/// Whether two Local vault headers hold the same key: workspaces restored
/// together share the recovery seal (a random nonce makes it unique).
fn shares_local_key(a: &VaultHeader, b: &VaultHeader) -> bool {
    a.format == b.format && !a.by_recovery.is_empty() && a.by_recovery == b.by_recovery
}

/// An unlocked workspace's records, for comparing hosts across workspaces.
fn unlocked_space<'a>(
    d: &'a AppData,
    w: &'a Workspace,
) -> Option<opnterm_core::same_machine::Space<'a>> {
    d.snapshot(w.id).map(|s| opnterm_core::same_machine::Space {
        workspace: w,
        folders: &s.folders,
        hosts: &s.hosts,
        credentials: &s.credentials,
    })
}
