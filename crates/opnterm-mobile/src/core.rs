// SPDX-License-Identifier: GPL-3.0-or-later
//! The app's data: one database, its Local workspace and vault, the
//! workspaces of linked servers (server.rs), and hosts.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use opnterm_connect::Target;
use opnterm_core::ids::{CredentialId, HostId, NetworkId, WorkspaceId};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, Host, HostSettings, Protocol, WorkspaceKind,
};
use opnterm_core::network::NetworkKey;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_state::{AppData, connect_plan};
use opnterm_vault::{KdfParams, RecoveryKey};
use uuid::Uuid;

use crate::error::MobileError;
use crate::networks::{NetworkChoice, host_choice, setting_of};
use crate::session::{Session, SessionListener};

/// The database file inside the app's private data folder.
const DB_FILE: &str = "opnterm.db";
const LOCAL_NAME: &str = "Local workspace";

/// A host as the host list shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostInfo {
    pub id: String,
    pub name: String,
    pub address: String,
    pub port: u16,
    /// "ssh", "telnet", "serial", "rdp" or "vnc".
    pub protocol: String,
    /// The folder path ("Datacenter / Core"), `None` at the top level.
    pub folder: Option<String>,
    /// The username of the host's own credential, if it has one.
    pub username: Option<String>,
    /// Phones can open SSH and Telnet hosts.
    pub can_connect: bool,
    /// The host's own Network setting.
    pub network: NetworkChoice,
    /// The workspace the host is in.
    pub workspace_id: String,
    pub workspace: String,
    /// The workspace syncs with a server.
    pub synced: bool,
    /// "Start in tmux" (its own or inherited from its folder; SSH only):
    /// its running tmux sessions are offered before a terminal opens.
    pub tmux: bool,
    /// The public key of the host's own SSH key, when it signs in with one.
    pub public_key: Option<String>,
    /// The host's own jump host (SSH), when it sets one.
    pub jump_host_id: Option<String>,
    /// Server sessions are on for the host (its own setting or its
    /// folder's): it runs on its server, which keeps it going while the
    /// phone sleeps.
    pub on_server: bool,
    /// Its folder, tags, colour and icon, parent host, Features, notes...
    /// (#103).
    pub about: crate::hosts_about::HostAboutInfo,
}

/// A new host, or changes to one (`id` set). Saved with its own credential:
/// its SSH key when it has one, otherwise the password when given,
/// otherwise "ask every time".
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostInput {
    pub id: Option<String>,
    pub name: String,
    pub address: String,
    pub port: Option<u16>,
    /// "ssh" or "telnet".
    pub protocol: String,
    pub username: String,
    /// `None` keeps the saved password when editing; `Some("")` removes it.
    pub password: Option<String>,
    /// Reach the host through a WireGuard network, or inherit.
    pub network: NetworkChoice,
    /// Where a new host goes (`None`: the Local workspace). Ignored when
    /// editing: a host stays in its workspace.
    pub workspace_id: Option<String>,
    /// Turn "Start in tmux" on or off for the host; `None` leaves it.
    pub tmux: Option<bool>,
    /// SSH key to sign in with, instead of a password: `None` keeps the
    /// host's key (if any), `Some("")` removes it.
    #[uniffi(default = None)]
    pub private_key: Option<String>,
    /// The key's passphrase: `None` keeps the saved one, `Some("")` none.
    #[uniffi(default = None)]
    pub key_passphrase: Option<String>,
    /// Connect through another SSH host of the same workspace: `None`
    /// leaves the setting, `Some("")` connects directly.
    #[uniffi(default = None)]
    pub jump_host_id: Option<String>,
    /// Run the host's sessions on its server (a synced workspace): `None`
    /// leaves the setting.
    #[uniffi(default = None)]
    pub on_server: Option<bool>,
    /// Its folder, tags, colour and icon, parent, Features, notes, sudo
    /// password, further jump hosts and Connect from (#103): `None` leaves
    /// them.
    #[uniffi(default = None)]
    pub about: Option<crate::hosts_about::HostAboutInput>,
    /// Sign in with a saved credential of the workspace (SSH): its id, or
    /// `Some("")` for none of its own (its folder's or workspace's, else
    /// asked when connecting). `None`: its own password or key, as above.
    #[uniffi(default = None)]
    pub credential_id: Option<String>,
    /// Terminal and keepalive, Tunnels and Metrics (#103): `None` leaves
    /// them.
    #[uniffi(default = None)]
    pub sections: Option<crate::host_sections::HostSectionsInput>,
}

#[derive(uniffi::Object)]
pub struct Core {
    data: Mutex<AppData>,
    pub(crate) runtime: tokio::runtime::Runtime,
    /// Keys made for "Add this device to your router" and not saved yet,
    /// so the public key shown stays the same until the user saves.
    pending_keys: Mutex<HashMap<NetworkId, NetworkKey>>,
    /// Linked servers: live sessions and a sign-in in progress.
    pub(crate) servers: Mutex<crate::server::Servers>,
    pub(crate) server_work: Mutex<()>,
    /// The server session each host last ran in (server sessions), to
    /// attach to it again when reconnecting.
    pub(crate) on_server: Mutex<HashMap<String, uuid::Uuid>>,
    /// Hosts whose next terminal connects from the phone, not the server
    /// ("Connect from this device" at the session limit, #116).
    direct_once: Mutex<std::collections::HashSet<String>>,
    /// Quick connect with a password or key, not saved (#103): the host
    /// by its "quick:" id, in memory only.
    pub(crate) quick_hosts: Mutex<HashMap<String, Host>>,
    /// Scripts run on hosts (#19), kept in the files folder.
    runs: Mutex<crate::runs::Runs>,
    /// Server accounts' run history (#108).
    pub(crate) books: Mutex<crate::run_book::Books>,
    /// Server accounts' notices (#111).
    pub(crate) inboxes: Mutex<crate::notices::Inboxes>,
    /// Server accounts' approvals (#110).
    pub(crate) approvals: Mutex<crate::approvals::Approvals>,
    /// Tunnels this phone started (#109), by host id.
    pub(crate) tunnels: Mutex<crate::tunnels::Tunnels>,
    /// The scopes handed to the server after a host save, for tests.
    #[cfg(test)]
    pub(crate) scope_log: Mutex<Vec<(uuid::Uuid, opnterm_proto::level2::ScopeRequest)>>,
}

fn protocol_name(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "ssh",
        Protocol::Telnet => "telnet",
        Protocol::Serial => "serial",
        Protocol::Rdp => "rdp",
        Protocol::Vnc => "vnc",
    }
}

fn parse_protocol(s: &str) -> Result<Protocol, MobileError> {
    match s {
        "ssh" => Ok(Protocol::Ssh),
        "telnet" => Ok(Protocol::Telnet),
        other => Err(MobileError::Invalid(format!(
            "unsupported protocol: {other}"
        ))),
    }
}

/// Ids of quick-connect hosts (not saved): this, then what was typed.
pub(crate) const QUICK: &str = "quick:";

pub(crate) fn parse_id(id: &str) -> Result<Uuid, MobileError> {
    Uuid::parse_str(id).map_err(|_| MobileError::NotFound)
}

impl Core {
    /// Tells the server what it should alert on and how often to check
    /// `host` (every Monitoring setting, as resolved here), when the host's
    /// credential is kept there (#127). Best effort and off the caller's
    /// thread: a phone that is not signed in, or a server that keeps
    /// nothing for the host, changes nothing.
    pub(crate) fn push_host_scope(&self, host: &Host) {
        let scope = {
            let data = self.data();
            let (Some(snap), Some(w)) = (
                data.snapshot(host.workspace),
                data.workspace(host.workspace),
            ) else {
                return;
            };
            opnterm_core::inherit::keeps_credential(host, &snap.folders, &w.defaults)
                .then(|| opnterm_core::inherit::monitor_scope(host, &snap.folders, &w.defaults))
        };
        if let Some(scope) = scope {
            self.push_scope(host.id.0, &scope);
        }
    }

    /// Tells the server the scope of each kept host of workspace `ws` whose
    /// Collect metrics or Ignore mounts a save of a folder's Host settings
    /// or of the Host defaults changed (`before`: taken ahead of the save).
    /// Hosts that override the setting are left alone. Best effort.
    pub(crate) fn push_changed_scopes(
        &self,
        ws: WorkspaceId,
        before: &opnterm_core::inherit::ScopeSnapshot,
    ) {
        let scopes = {
            let data = self.data();
            let (Some(snap), Some(w)) = (data.snapshot(ws), data.workspace(ws)) else {
                return;
            };
            opnterm_core::inherit::changed_scopes(before, (&snap.hosts, &snap.folders, &w.defaults))
        };
        for (id, scope) in scopes {
            self.push_scope(id.0, &scope);
        }
    }

    /// The workspace as it is now, for [`Self::push_changed_scopes`].
    pub(crate) fn scopes_before(
        data: &AppData,
        ws: WorkspaceId,
    ) -> Option<opnterm_core::inherit::ScopeSnapshot> {
        let (snap, w) = (data.snapshot(ws)?, data.workspace(ws)?);
        Some(opnterm_core::inherit::ScopeSnapshot::new(
            &snap.hosts,
            &snap.folders,
            &w.defaults,
        ))
    }

    fn push_scope(&self, id: uuid::Uuid, scope: &opnterm_core::inherit::MonitorScope) {
        let req = opnterm_sync::level2::scope_request(scope);
        #[cfg(test)]
        self.scope_log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((id, req.clone()));
        let Ok((client, shared)) = self.host_account(&id.to_string()) else {
            return;
        };
        self.runtime.spawn(async move {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(8),
                opnterm_sync::level2::set_scope(&client, &shared, id, &req),
            )
            .await;
        });
    }

    pub(crate) fn runs_state(&self) -> MutexGuard<'_, crate::runs::Runs> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn data(&self) -> MutexGuard<'_, AppData> {
        // A panic while holding the lock leaves the data intact (every write
        // is one transaction), so a poisoned lock is still usable.
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn pending_keys(&self) -> MutexGuard<'_, HashMap<NetworkId, NetworkKey>> {
        self.pending_keys.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The Local workspace (the only one on a phone until sync).
    fn local(data: &AppData) -> Option<WorkspaceId> {
        data.workspaces()
            .iter()
            .find(|w| w.kind == WorkspaceKind::Local)
            .map(|w| w.id)
    }

    pub(crate) fn unlocked_local(data: &AppData) -> Result<WorkspaceId, MobileError> {
        Self::local_or_locked(data)
    }

    fn local_or_locked(data: &AppData) -> Result<WorkspaceId, MobileError> {
        let ws = Self::local(data).ok_or(MobileError::Locked)?;
        if data.is_unlocked(ws) {
            Ok(ws)
        } else {
            Err(MobileError::Locked)
        }
    }

    /// The unlocked workspace holding host `id`.
    pub(crate) fn host_workspace(data: &AppData, id: Uuid) -> Result<WorkspaceId, MobileError> {
        if !data.any_unlocked() {
            return Err(MobileError::Locked);
        }
        data.workspaces()
            .iter()
            .filter(|w| data.is_unlocked(w.id))
            .find(|w| {
                data.snapshot(w.id)
                    .is_some_and(|s| s.hosts.iter().any(|h| h.id.0 == id))
            })
            .map(|w| w.id)
            .ok_or(MobileError::NotFound)
    }

    fn hosts_of(data: &AppData, ws: WorkspaceId, name: &str) -> Result<Vec<HostInfo>, MobileError> {
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let path = |mut folder: Option<opnterm_core::ids::FolderId>| {
            let mut names = Vec::new();
            // Bounded: a broken tree with a cycle must not hang the UI.
            while let Some(id) = folder {
                if names.len() > 64 {
                    break;
                }
                let Some(f) = snap.folders.iter().find(|f| f.id == id) else {
                    break;
                };
                names.push(f.name.clone());
                folder = f.parent;
            }
            names.reverse();
            (!names.is_empty()).then(|| names.join(" / "))
        };
        let space = data.workspace(ws).ok_or(MobileError::Locked)?;
        let mut list: Vec<HostInfo> = snap
            .hosts
            .iter()
            .map(|h| HostInfo {
                tmux: h.protocol == Protocol::Ssh
                    && connect_plan(h, snap, space).settings.tmux.value,
                id: h.id.0.to_string(),
                name: h.name.clone(),
                address: h.address.clone(),
                port: h.effective_port().unwrap_or(0),
                protocol: protocol_name(h.protocol).into(),
                folder: path(h.folder),
                username: match &h.settings.credential {
                    CredentialChoice::Own(c) if !c.username.is_empty() => Some(c.username.clone()),
                    CredentialChoice::Saved(id) => snap
                        .credentials
                        .iter()
                        .find(|c| c.id == *id)
                        .map(|c| c.username.clone())
                        .filter(|u| !u.is_empty()),
                    _ => None,
                },
                can_connect: matches!(h.protocol, Protocol::Ssh | Protocol::Telnet),
                network: host_choice(h),
                workspace_id: ws.0.to_string(),
                workspace: name.to_string(),
                synced: data.account_of(ws).is_some(),
                public_key: match &h.settings.credential {
                    CredentialChoice::Own(c) => match &c.kind {
                        CredentialKind::VaultKey { private_key, .. } => {
                            opnterm_ssh::keys::public_key_shown(private_key.expose())
                        }
                        _ => None,
                    },
                    _ => None,
                },
                on_server: connect_plan(h, snap, space)
                    .settings
                    .server_sessions
                    .value
                    .is_on(),
                jump_host_id: match h.settings.jump_host {
                    opnterm_core::model::Inheritable::Value(Some(j)) => Some(j.0.to_string()),
                    _ => None,
                },
                about: crate::hosts_about::about_info(
                    h,
                    &snap.hosts,
                    h.protocol == Protocol::Ssh && connect_plan(h, snap, space).settings.tmux.value,
                ),
            })
            .collect();
        list.sort_by(|a, b| {
            (a.folder.as_deref().unwrap_or(""), a.name.to_lowercase())
                .cmp(&(b.folder.as_deref().unwrap_or(""), b.name.to_lowercase()))
        });
        Ok(list)
    }

    pub(crate) fn save_known_host(&self, ws: WorkspaceId, entry: &KnownHostEntry) {
        let mut data = self.data();
        if let Err(e) = data.save_known_host(ws, entry) {
            eprintln!("OpnTerm: could not save the host key: {e}");
        }
    }
}

#[uniffi::export]
impl Core {
    /// Opens (or creates) the database in `data_dir`, the app's private
    /// files folder. Every workspace starts locked.
    #[uniffi::constructor]
    pub fn open(data_dir: String) -> Result<Arc<Self>, MobileError> {
        let dir = PathBuf::from(data_dir);
        let path = dir.join(DB_FILE);
        let data = AppData::open(&path)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("opnterm")
            .enable_all()
            .build()
            .map_err(|e| MobileError::Storage(e.to_string()))?;
        Ok(Arc::new(Self {
            data: Mutex::new(data),
            runtime,
            pending_keys: Mutex::default(),
            servers: Mutex::default(),
            server_work: Mutex::default(),
            on_server: Mutex::default(),
            direct_once: Mutex::default(),
            quick_hosts: Mutex::default(),
            runs: Mutex::new(crate::runs::Runs::new(dir)),
            books: Mutex::default(),
            inboxes: Mutex::default(),
            approvals: Mutex::default(),
            tunnels: Mutex::default(),
            #[cfg(test)]
            scope_log: Mutex::default(),
        }))
    }

    /// True until a vault has been created on this device.
    pub fn needs_setup(&self) -> bool {
        Self::local(&self.data()).is_none()
    }

    /// Creates the Local workspace and its vault, and leaves it unlocked.
    /// Returns the recovery key, to show to the user once.
    pub fn create_vault(&self, password: String) -> Result<String, MobileError> {
        if password.chars().count() < 8 {
            return Err(MobileError::Invalid(
                "Use at least 8 characters for the master password".into(),
            ));
        }
        let mut data = self.data();
        if Self::local(&data).is_some() {
            return Err(MobileError::Invalid("A vault already exists".into()));
        }
        let (_, recovery) = data.create_workspace(
            LOCAL_NAME,
            WorkspaceKind::Local,
            &password,
            KdfParams::default(),
        )?;
        Ok(recovery.to_display())
    }

    /// Unlocks the Local workspace with the master password.
    pub fn unlock(&self, password: String) -> Result<(), MobileError> {
        // Derive without holding the data lock: Argon2 takes a moment.
        let (ws, header) = {
            let data = self.data();
            let ws = Self::local(&data).ok_or(MobileError::Locked)?;
            (ws, data.header(ws).cloned().ok_or(MobileError::Locked)?)
        };
        let vault = header.unlock(&password)?;
        self.data().unlock_with(ws, vault)?;
        self.unlock_accounts_with(&password);
        Ok(())
    }

    /// Unlocks with the recovery key (any spacing or case).
    pub fn unlock_with_recovery(&self, recovery_key: String) -> Result<(), MobileError> {
        let key = RecoveryKey::parse(&recovery_key).map_err(|_| MobileError::WrongPassword)?;
        let (ws, header) = {
            let data = self.data();
            let ws = Self::local(&data).ok_or(MobileError::Locked)?;
            (ws, data.header(ws).cloned().ok_or(MobileError::Locked)?)
        };
        let vault = header.unlock_with_recovery(&key)?;
        self.data().unlock_with(ws, vault)?;
        Ok(())
    }

    /// Locks every workspace. Open sessions keep running.
    pub fn lock(&self) {
        self.data().lock_all();
        self.forget_sessions();
        // The approvals identities and opened details (#110) go too.
        self.approvals_state().forget();
    }

    pub fn is_unlocked(&self) -> bool {
        self.data().any_unlocked()
    }

    /// Every host of the unlocked workspaces: the Local workspace first,
    /// then by workspace name, folder path and host name.
    pub fn hosts(&self) -> Result<Vec<HostInfo>, MobileError> {
        let data = self.data();
        Self::local_or_locked(&data)?;
        let mut all = Vec::new();
        for w in data.workspaces().iter().filter(|w| data.is_unlocked(w.id)) {
            all.extend(Self::hosts_of(&data, w.id, &w.name)?);
        }
        all.sort_by(|a, b| {
            (a.synced, a.workspace.to_lowercase()).cmp(&(b.synced, b.workspace.to_lowercase()))
        });
        Ok(all)
    }

    /// Quick connect: `user@host:port` (or `telnet://host`) as a host that
    /// isn't saved, to connect to like any other (its id starts with
    /// "quick:"); `None` when `text` isn't an address. Connecting asks for
    /// the password when a user is given.
    pub fn quick_host(&self, text: String) -> Option<HostInfo> {
        let t = opnterm_core::quick::parse(&text)?;
        let data = self.data();
        let ws = Self::unlocked_local(&data).ok()?;
        let name = data
            .workspace(ws)
            .map(|w| w.name.clone())
            .unwrap_or_default();
        Some(HostInfo {
            id: format!("{QUICK}{}", t.text()),
            name: t.text(),
            address: t.host.clone(),
            port: t.port.or(t.protocol.default_port()).unwrap_or(0),
            protocol: protocol_name(t.protocol).into(),
            folder: None,
            username: t.user.clone(),
            can_connect: true,
            network: NetworkChoice::Inherit,
            workspace_id: ws.0.to_string(),
            workspace: name,
            synced: false,
            tmux: false,
            public_key: None,
            jump_host_id: None,
            on_server: false,
            about: Default::default(),
        })
    }

    /// Saves a host; returns its id.
    pub fn save_host(&self, input: HostInput) -> Result<String, MobileError> {
        let host = {
            let mut data = self.data();
            let host = Self::host_from_input(&data, input)?;
            data.save_host(&host)?;
            host
        };
        self.push_host_scope(&host);
        Ok(host.id.0.to_string())
    }

    /// Tests the host as the editor holds it (not saved): connects and
    /// signs in, then closes. Asks nothing: a host key not trusted yet, or
    /// a password that isn't saved, fails the test saying so.
    pub fn test_host(&self, input: HostInput) -> Result<(), MobileError> {
        let target = {
            let data = self.data();
            let host = Self::host_from_input(&data, input)?;
            let ws = data.workspace(host.workspace).ok_or(MobileError::Locked)?;
            let snap = data.snapshot(host.workspace).ok_or(MobileError::Locked)?;
            let mut snap = snap.clone();
            snap.hosts.retain(|h| h.id != host.id);
            snap.hosts.push(host.clone());
            let plan = connect_plan(&host, &snap, ws);
            let dialer = match plan.network() {
                None => opnterm_connect::Dialer::Direct,
                Some(n) => opnterm_connect::Dialer::network(
                    n.clone(),
                    data.network_key(host.workspace, n.id).ok().flatten(),
                ),
            };
            Target::Remote {
                host: plan.host.clone(),
                settings: plan.settings.clone(),
                known_hosts: plan.known_hosts.clone(),
                command: None,
                forwards: Vec::new(),
                jumps: plan.jumps.clone(),
                dialer,
            }
        };
        self.runtime
            .block_on(opnterm_connect::test_connection(
                &target,
                Arc::new(crate::session::NoAsk),
            ))
            .map_err(|e| MobileError::Invalid(crate::session::test_error_text(&e)))
    }
}

impl Core {
    /// The host `input` describes (a new one, or the saved one changed),
    /// without saving it.
    fn host_from_input(data: &AppData, input: HostInput) -> Result<Host, MobileError> {
        let name = input.name.trim().to_string();
        let address = input.address.trim().to_string();
        if address.is_empty() {
            return Err(MobileError::Invalid("Enter an address".into()));
        }
        let protocol = parse_protocol(&input.protocol)?;
        Self::local_or_locked(data)?;
        let ws = match (&input.id, &input.workspace_id) {
            (Some(id), _) => Self::host_workspace(data, parse_id(id)?)?,
            (None, Some(w)) => {
                let ws = WorkspaceId(parse_id(w)?);
                if !data.is_unlocked(ws) {
                    return Err(MobileError::Locked);
                }
                ws
            }
            (None, None) => Self::local_or_locked(data)?,
        };
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let existing = match &input.id {
            Some(id) => {
                let uuid = parse_id(id)?;
                Some(
                    snap.hosts
                        .iter()
                        .find(|h| h.id.0 == uuid)
                        .cloned()
                        .ok_or(MobileError::NotFound)?,
                )
            }
            None => None,
        };
        let mut host = existing.clone().unwrap_or_else(|| Host {
            id: HostId::new(),
            workspace: ws,
            folder: None,
            name: String::new(),
            protocol,
            address: String::new(),
            port: None,
            order_key: OrderKey::between(snap.hosts.iter().map(|h| &h.order_key).max(), None),
            settings: HostSettings::default(),
        });
        host.name = if name.is_empty() {
            address.clone()
        } else {
            name
        };
        host.address = address;
        host.protocol = protocol;
        host.port = input.port.filter(|p| Some(*p) != protocol.default_port());
        // An unchanged setting is kept even when its network was deleted.
        if let Some(on) = input.tmux {
            host.settings.tmux = opnterm_core::model::Inheritable::Value(on);
        }
        if let Some(on) = input.on_server {
            if on && data.account_of(ws).is_none() {
                return Err(MobileError::Invalid(
                    "Sessions run on a server for hosts in a server's workspace.".into(),
                ));
            }
            host.settings.server_sessions = opnterm_core::model::Inheritable::Value(if on {
                opnterm_core::model::ServerSessions::PerSession
            } else {
                opnterm_core::model::ServerSessions::Off
            });
        }
        if let Some(j) = &input.jump_host_id {
            host.settings.jump_host = opnterm_core::model::Inheritable::Value(if j.is_empty() {
                None
            } else {
                let jid = HostId(parse_id(j)?);
                let ok = jid != host.id
                    && snap
                        .hosts
                        .iter()
                        .any(|h| h.id == jid && h.protocol == Protocol::Ssh);
                if !ok {
                    return Err(MobileError::Invalid(
                        "A jump host is another SSH host of the same workspace.".into(),
                    ));
                }
                Some(jid)
            });
        }
        if let Some(about) = input.about {
            crate::hosts_about::apply_about(&mut host, about, &snap.hosts, &snap.folders)?;
        }
        if let Some(sections) = &input.sections {
            crate::host_sections::apply_sections(&mut host.settings, sections, protocol)?;
        }
        if host_choice(&host) != input.network || existing.is_none() {
            host.settings.network = setting_of(&input.network, &snap.networks)?;
        }
        if let (Protocol::Ssh, Some(c)) = (protocol, &input.credential_id) {
            host.settings.credential = if c.is_empty() {
                CredentialChoice::Inherit
            } else {
                let cid = CredentialId(parse_id(c)?);
                if !snap.credentials.iter().any(|x| x.id == cid) {
                    return Err(MobileError::Invalid(
                        "Choose a saved credential of the host's workspace.".into(),
                    ));
                }
                CredentialChoice::Saved(cid)
            };
        } else if protocol == Protocol::Ssh {
            let (old_password, old_key) = match &host.settings.credential {
                CredentialChoice::Own(c) => match &c.kind {
                    CredentialKind::VaultPassword { password } => (Some(password.clone()), None),
                    CredentialKind::VaultKey {
                        private_key,
                        passphrase,
                    } => (None, Some((private_key.clone(), passphrase.clone()))),
                    _ => (None, None),
                },
                _ => (None, None),
            };
            let new_passphrase = input
                .key_passphrase
                .as_ref()
                .map(|p| (!p.is_empty()).then(|| Secret::from(p.clone())));
            let key = match &input.private_key {
                Some(k) if k.trim().is_empty() => None,
                Some(k) => {
                    let k = k.trim().to_string();
                    let pass = new_passphrase.clone().flatten();
                    opnterm_ssh::keys::public_key_of(&k, pass.as_ref().map(|p| p.expose()))
                        .map_err(crate::keys::key_error)?;
                    Some((Secret::from(k), pass))
                }
                None => old_key.map(|(k, p)| (k, new_passphrase.clone().unwrap_or(p))),
            };
            let password = match input.password {
                Some(p) if p.is_empty() => None,
                Some(p) => Some(Secret::from(p)),
                None => old_password,
            };
            let id = match &host.settings.credential {
                CredentialChoice::Own(c) => c.id,
                _ => CredentialId::new(),
            };
            host.settings.credential = CredentialChoice::Own(Box::new(Credential {
                notes: String::new(),
                id,
                workspace: ws,
                name: format!("{} login", host.name),
                username: input.username.trim().to_string(),
                domain: None,
                kind: match (key, password) {
                    (Some((private_key, passphrase)), _) => CredentialKind::VaultKey {
                        private_key,
                        passphrase,
                    },
                    (None, Some(password)) => CredentialKind::VaultPassword { password },
                    (None, None) => CredentialKind::AskEveryTime,
                },
            }));
        }
        Ok(host)
    }
}

#[uniffi::export]
impl Core {
    /// A host's quick actions (the chips on its card).
    pub fn quick_actions(&self, host_id: String) -> Vec<crate::session::QuickActionInfo> {
        self.behaviour_of(&host_id)
            .map(|b| {
                b.quick
                    .into_iter()
                    .map(|q| crate::session::QuickActionInfo {
                        label: q.label,
                        command: q.command,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn delete_host(&self, id: String) -> Result<(), MobileError> {
        let uuid = parse_id(&id)?;
        let mut data = self.data();
        let ws = Self::host_workspace(&data, uuid)?;
        data.delete(ws, uuid)?;
        Ok(())
    }

    /// Opens a terminal session to a host. Returns at once; progress,
    /// questions (host key, password) and output arrive through `listener`.
    pub fn connect(
        self: Arc<Self>,
        host_id: String,
        cols: u16,
        rows: u16,
        listener: Arc<dyn SessionListener>,
    ) -> Result<Arc<Session>, MobileError> {
        let (target, username_hint, scrollback, ws) = self.target(&host_id, None)?;
        let route = self.server_route(&host_id, None);
        let behaviour = self.behaviour_of(&host_id);
        let session = Session::start(
            self,
            ws,
            target,
            username_hint,
            scrollback,
            cols,
            rows,
            listener,
            (host_id.clone(), route),
        );
        session.set_host(&host_id);
        if let Some(b) = behaviour {
            session.set_behaviour(b);
        }
        Ok(session)
    }

    /// Before connecting to `host_id` (#116): a terminal of it on the server
    /// that nobody is attached to, to offer instead of a new one. `None`
    /// for a host that doesn't run on the server, when the phone already
    /// goes back to its own session, or when the server doesn't answer
    /// within a few seconds. Blocks: call it off the main thread.
    pub fn detached_on_server(&self, host_id: String) -> Option<DetachedSession> {
        use opnterm_sync::server_tabs::{detached_for, reattach_text};
        if self
            .on_server
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&host_id)
        {
            return None;
        }
        let route = self.route_for(&host_id, None, false).ok().flatten()?;
        if route.off.is_some() {
            return None;
        }
        let list = self
            .runtime
            .block_on(async {
                tokio::time::timeout(
                    std::time::Duration::from_secs(4),
                    opnterm_sync::running_server_sessions(&route.client, &route.shared),
                )
                .await
            })
            .ok()?
            .ok()?;
        let r = detached_for(&list, route.host)?;
        let name = match self.target(&host_id, None) {
            Ok((opnterm_connect::Target::Remote { host, .. }, ..)) => host.name,
            _ => "The host".to_string(),
        };
        let (title, body) = reattach_text(&name, &opnterm_state::clock(r.started * 1000));
        Some(DetachedSession {
            id: r.id.to_string(),
            title,
            body,
        })
    }

    /// The next terminal of `host_id` connects from the phone, not through
    /// the server (at the session limit, #116).
    pub fn connect_directly_next(&self, host_id: String) {
        self.direct_once
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(host_id);
    }

    /// The next connection to `host_id` attaches to session `id` on the
    /// server (the answer to [`Self::detached_on_server`]).
    pub fn attach_next(&self, host_id: String, id: String) -> Result<(), MobileError> {
        let id = uuid::Uuid::parse_str(&id)
            .map_err(|_| MobileError::Invalid("no such session".into()))?;
        self.note_on_server(&host_id, Some(id));
        Ok(())
    }

    /// A terminal in tmux session `session` (attached, or made), or in a
    /// new session named apart from `existing` (the ones running). SSH
    /// only.
    pub fn connect_tmux(
        self: Arc<Self>,
        host_id: String,
        session: Option<String>,
        existing: Vec<String>,
        cols: u16,
        rows: u16,
        listener: Arc<dyn SessionListener>,
    ) -> Result<Arc<Session>, MobileError> {
        let name = match session {
            Some(s) => s,
            None => {
                let host_name = if let Some(text) = host_id.strip_prefix(QUICK) {
                    text.to_string()
                } else {
                    let data = self.data();
                    let ws = Self::host_workspace(&data, parse_id(&host_id)?)?;
                    let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
                    snap.hosts
                        .iter()
                        .find(|h| h.id.0.to_string() == host_id)
                        .map(|h| h.name.clone())
                        .ok_or(MobileError::NotFound)?
                };
                let taken: Vec<&str> = existing.iter().map(String::as_str).collect();
                opnterm_core::tmux::tmux_session_name(&host_name, &taken)
            }
        };
        let command = opnterm_core::tmux::tmux_command(&name);
        self.connect_command(host_id, command, cols, rows, listener)
    }

    /// A terminal running `command` instead of the login shell (tmux, or a
    /// container's shell from the Docker tool).
    pub(crate) fn connect_command(
        self: Arc<Self>,
        host_id: String,
        command: String,
        cols: u16,
        rows: u16,
        listener: Arc<dyn SessionListener>,
    ) -> Result<Arc<Session>, MobileError> {
        let (target, username_hint, scrollback, ws) =
            self.target(&host_id, Some(command.clone()))?;
        let command_text = command.clone();
        let route = self.server_route(&host_id, Some(command));
        let session = Session::start(
            self,
            ws,
            target,
            username_hint,
            scrollback,
            cols,
            rows,
            listener,
            (host_id.clone(), route),
        );
        session.set_host(&host_id);
        session.set_command(command_text);
        Ok(session)
    }

    /// Signs in to the host to list, rename and end its tmux sessions
    /// ([`Session::tmux_sessions`]). SSH only.
    pub fn open_tmux(
        self: Arc<Self>,
        host_id: String,
        listener: Arc<dyn SessionListener>,
    ) -> Result<Arc<Session>, MobileError> {
        let (target, username_hint, _, ws) = self.target(&host_id, None)?;
        if !matches!(&target, Target::Remote { host, .. } if host.protocol == Protocol::Ssh) {
            return Err(MobileError::Invalid(
                "tmux sessions need an SSH host".into(),
            ));
        }
        // A host that runs on the server: its tmux commands run there too
        // (on a Files session), so a host only the server reaches works.
        let route = self.server_route_with(&host_id, None, true);
        Ok(Session::start_commands(
            self,
            ws,
            target,
            username_hint,
            listener,
            route,
        ))
    }
}

impl Core {
    /// How host `host_id` is reached through its server (server sessions):
    /// `Ok(None)` when it isn't (off for the host, nothing to attach to
    /// again), `Err` why it can't be now (the phone connects itself then).
    pub(crate) fn server_route(
        self: &std::sync::Arc<Self>,
        host_id: &str,
        command: Option<String>,
    ) -> Result<Option<opnterm_state::server_route::ServerRoute>, String> {
        self.server_route_with(host_id, command, false)
    }

    /// [`Self::server_route`]; `files`: for a Files session (the tmux
    /// list), which never attaches to a terminal's session again, so it
    /// goes through the server only with server sessions on for the host.
    pub(crate) fn server_route_with(
        self: &std::sync::Arc<Self>,
        host_id: &str,
        command: Option<String>,
        files: bool,
    ) -> Result<Option<opnterm_state::server_route::ServerRoute>, String> {
        let mut route = self.route_for(host_id, command, files)?;
        // The server connects with what it has: this phone's changes go
        // there first.
        let unsent = route.as_ref().and_then(|r| {
            let data = self.data();
            let ws = Self::host_workspace(&data, r.host).ok()?;
            data.has_unsent(ws).then_some(ws)
        });
        if let (Some(r), Some(ws)) = (&mut route, unsent) {
            let core = self.clone();
            r.unsent = Some(Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    core.sync_servers();
                    !core.data().has_unsent(ws)
                })
                .await
                .unwrap_or(false)
            }));
        }
        Ok(route)
    }

    /// [`Self::server_route_with`], without sending this phone's changes.
    fn route_for(
        &self,
        host_id: &str,
        command: Option<String>,
        files: bool,
    ) -> Result<Option<opnterm_state::server_route::ServerRoute>, String> {
        use opnterm_state::server_route::ServerRoute;
        if host_id.starts_with(QUICK) {
            return Ok(None);
        }
        if !files
            && self
                .direct_once
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(host_id)
        {
            return Ok(None);
        }
        let attached = if files {
            None
        } else {
            self.on_server
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(host_id)
                .copied()
        };
        let data = self.data();
        let Ok(uuid) = parse_id(host_id) else {
            return Ok(None);
        };
        let Ok(ws_id) = Self::host_workspace(&data, uuid) else {
            return Ok(None);
        };
        let (Some(ws), Some(snap)) = (data.workspace(ws_id), data.snapshot(ws_id)) else {
            return Ok(None);
        };
        let Some(host) = snap.hosts.iter().find(|h| h.id.0 == uuid) else {
            return Ok(None);
        };
        let plan = connect_plan(host, snap, ws);
        let on = plan.settings.server_sessions.value.is_on();
        if !on && attached.is_none() {
            return Ok(None);
        }
        let live = data
            .account_of(ws_id)
            .and_then(|a| self.servers().live_client(a));
        let Some((client, shared)) = live else {
            return Err("this workspace isn\u{2019}t signed in to its server".into());
        };
        let off = (!on).then(|| "server sessions are off for this host".to_string());
        Ok(Some(ServerRoute {
            client,
            shared,
            host: uuid,
            off,
            // The phone starts no forwards.
            no_forwards: true,
            unsent: None,
            command: command.filter(|_| host.protocol == Protocol::Ssh),
            attached,
            automatic: opnterm_state::server_route::automatic_check(&plan),
            // An approved request for this terminal (#110), when a rule
            // held it.
            approval: if files {
                None
            } else {
                self.take_armed(uuid, opnterm_proto::approvals::ActionKind::Terminal)
            },
        }))
    }

    /// Notes (or forgets) the server session host `host_id` runs in.
    pub(crate) fn note_on_server(&self, host_id: &str, id: Option<uuid::Uuid>) {
        let mut m = self.on_server.lock().unwrap_or_else(|e| e.into_inner());
        match id {
            Some(id) => m.insert(host_id.to_string(), id),
            None => m.remove(host_id),
        };
    }

    /// What connecting to host `host_id` opens, running `command` instead
    /// of the login shell (SSH).
    /// What the saved host's terminal does on its own (page 3): from its
    /// effective settings. `None` for a quick-connect host.
    pub(crate) fn behaviour_of(&self, host_id: &str) -> Option<crate::session::Behaviour> {
        let uuid = parse_id(host_id).ok()?;
        let data = self.data();
        let ws_id = Self::host_workspace(&data, uuid).ok()?;
        let ws = data.workspace(ws_id)?;
        let snap = data.snapshot(ws_id)?;
        let host = snap.hosts.iter().find(|h| h.id.0 == uuid)?;
        let plan = connect_plan(host, snap, ws);
        Some(crate::session::Behaviour {
            sudo_off: !plan.sudo_autofill,
            su_on: plan.settings.su_autofill.value,
            startup: plan.startup.clone(),
            auto_reconnect: plan.settings.on_drop.value == opnterm_core::model::OnDrop::Reconnect,
            close_on_exit: plan.settings.on_exit.value == opnterm_core::model::OnExit::CloseTab,
            quick: host.settings.quick_actions.clone(),
        })
    }

    pub(crate) fn target(
        &self,
        host_id: &str,
        command: Option<String>,
    ) -> Result<(Target, Option<String>, u32, WorkspaceId), MobileError> {
        let data = self.data();
        // A quick-connect host: made from the text, in the Local workspace.
        let kept = self
            .quick_hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(host_id)
            .cloned();
        let quick = match host_id.strip_prefix(QUICK) {
            Some(_) if kept.is_some() => {
                let ws = Self::unlocked_local(&data)?;
                kept.map(|h| (ws, h))
            }
            Some(text) => {
                let t = opnterm_core::quick::parse(text).ok_or(MobileError::NotFound)?;
                let ws = Self::unlocked_local(&data)?;
                Some((ws, opnterm_core::quick::quick_host(&t, ws)))
            }
            None => None,
        };
        let ws_id = match &quick {
            Some((ws, _)) => *ws,
            None => Self::host_workspace(&data, parse_id(host_id)?)?,
        };
        let ws = data.workspace(ws_id).ok_or(MobileError::Locked)?;
        let snap = data.snapshot(ws_id).ok_or(MobileError::Locked)?;
        let host = match &quick {
            Some((_, h)) => h,
            None => {
                let uuid = parse_id(host_id)?;
                snap.hosts
                    .iter()
                    .find(|h| h.id.0 == uuid)
                    .ok_or(MobileError::NotFound)?
            }
        };
        if !matches!(host.protocol, Protocol::Ssh | Protocol::Telnet) {
            return Err(MobileError::Invalid(format!(
                "{} hosts can't be opened on Android yet",
                protocol_name(host.protocol)
            )));
        }
        let plan = connect_plan(host, snap, ws);
        // Through the host's network with this device's key, if set.
        let dialer = match plan.network() {
            None => opnterm_connect::Dialer::Direct,
            Some(n) => opnterm_connect::Dialer::network(
                n.clone(),
                data.network_key(ws_id, n.id).ok().flatten(),
            ),
        };
        let command = command.filter(|_| host.protocol == Protocol::Ssh);
        Ok((
            Target::Remote {
                host: plan.host.clone(),
                settings: plan.settings.clone(),
                known_hosts: plan.known_hosts.clone(),
                command,
                forwards: Vec::new(),
                jumps: plan.jumps.clone(),
                dialer,
            },
            plan.username_hint.clone(),
            plan.scrollback,
            ws_id,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> (tempfile::TempDir, Arc<Core>) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        (dir, core)
    }

    fn input(name: &str) -> HostInput {
        HostInput {
            id: None,
            name: name.into(),
            address: "10.0.0.1".into(),
            port: None,
            protocol: "ssh".into(),
            username: "admin".into(),
            password: Some("pw".into()),
            network: NetworkChoice::Inherit,
            workspace_id: None,
            tmux: None,
            private_key: None,
            key_passphrase: None,
            jump_host_id: None,
            on_server: None,
            about: None,
            credential_id: None,
            sections: None,
        }
    }

    #[test]
    fn saving_a_host_on_the_phone_tells_the_server_its_scope() {
        use opnterm_core::model::{Inheritable, ServerSessions};
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        // A host the server does not keep: nothing to tell.
        core.save_host(input("plain")).unwrap();
        assert!(core.scope_log.lock().unwrap().is_empty());
        // The workspace's Host defaults keep hosts on the server, with
        // container alerts off.
        {
            let mut data = core.data();
            let ws = data.workspaces()[0].id;
            let mut d = data.workspace(ws).unwrap().defaults.clone();
            d.server_sessions = Inheritable::Value(ServerSessions::Stored);
            d.container_alerts = Inheritable::Value(false);
            data.save_workspace_defaults(ws, &d).unwrap();
        }
        let id = core.save_host(input("nas")).unwrap();
        let log = core.scope_log.lock().unwrap();
        assert_eq!(log.len(), 1);
        let (host, req) = &log[0];
        assert_eq!(host.to_string(), id);
        assert_eq!(req.metrics, Some(true));
        assert_eq!(req.monitor.containers, Some(false));
        // 60 s is the app default interval; no main mount is an empty string.
        assert_eq!(req.monitor.status_check_secs, Some(60));
        assert_eq!(req.monitor.main_mount.as_deref(), Some(""));
    }

    #[test]
    fn saving_host_defaults_on_the_phone_tells_the_server_the_hosts_they_change() {
        use crate::host_sections::HostSectionsInput;
        use opnterm_core::model::{Inheritable, ServerSessions};
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        let inherits = core.save_host(input("inherits")).unwrap();
        let overrides = core.save_host(input("overrides")).unwrap();
        let ws_id = core.hosts().unwrap()[0].workspace_id.clone();
        let ws = WorkspaceId(Uuid::parse_str(&ws_id).unwrap());
        {
            let mut data = core.data();
            let mut d = data.workspace(ws).unwrap().defaults.clone();
            d.server_sessions = Inheritable::Value(ServerSessions::Stored);
            data.save_workspace_defaults(ws, &d).unwrap();
            let mut h = data
                .snapshot(ws)
                .unwrap()
                .hosts
                .iter()
                .find(|h| h.id.0.to_string() == overrides)
                .cloned()
                .unwrap();
            h.settings.metrics = Inheritable::Value(true);
            data.save_host(&h).unwrap();
        }
        core.scope_log.lock().unwrap().clear();
        let info = core.workspace_defaults(ws_id.clone()).unwrap();
        let same = HostSectionsInput {
            keepalive: info.keepalive.own.clone(),
            scrollback: info.scrollback.own.clone(),
            font_size: info.font_size.own.clone(),
            log_session: info.log_session.own,
            device_profile: info.device_profile.own.clone(),
            sudo_autofill: info.sudo_autofill.own,
            metrics: info.metrics.own,
            forwards: info.forwards.clone(),
            start_tunnels: info.start_tunnels,
            tmux: info.tmux.own,
            use_agent: info.use_agent.own,
            agent_forwarding: info.agent_forwarding.own,
            command_history: info.command_history.own,
            su_autofill: info.su_autofill.own,
            container_alerts: info.container_alerts.own,
            job_alerts: info.job_alerts.own,
            keepalive_max_misses: info.keepalive_max_misses.own.clone(),
            on_drop: info.on_drop.own.clone(),
            on_exit: info.on_exit.own.clone(),
            status_checks: info.status_checks.own.clone(),
            startup_snippet: info.startup_snippet.own.clone(),
            main_mount: info.main_mount.own.clone(),
            proxy_command: info.proxy_command.own.clone(),
            ignore_mounts: info.ignore_mounts.own.clone(),
            watch_paths: info.watch_paths.clone(),
            env: info.env.clone(),
            quick_actions: info.quick_actions.clone(),
            legacy_algorithms: info.legacy_algorithms.own,
        };
        // Something the scope does not track: nothing is sent.
        let other = HostSectionsInput {
            scrollback: "5000".into(),
            ..same.clone()
        };
        assert!(core.save_workspace_defaults(ws_id.clone(), other).unwrap());
        assert!(core.scope_log.lock().unwrap().is_empty());
        // Collect metrics off in the defaults: the host that inherits it is
        // told, the one that sets its own is not.
        let off = HostSectionsInput {
            metrics: Some(false),
            ..same
        };
        assert!(core.save_workspace_defaults(ws_id, off).unwrap());
        let log = core.scope_log.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].0.to_string(), inherits);
        assert_eq!(log[0].1.metrics, Some(false));
    }

    #[test]
    fn moving_hosts_into_a_folder_tells_the_server_their_new_scope() {
        use opnterm_core::model::{Inheritable, ServerSessions};
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        let moved = core.save_host(input("moved")).unwrap();
        let ws_id = core.hosts().unwrap()[0].workspace_id.clone();
        let ws = WorkspaceId(Uuid::parse_str(&ws_id).unwrap());
        // The server keeps the hosts; a folder turns Collect metrics off.
        let folder = core
            .new_folder(ws_id.clone(), None, "Quiet".into())
            .unwrap();
        {
            let mut data = core.data();
            let mut d = data.workspace(ws).unwrap().defaults.clone();
            d.server_sessions = Inheritable::Value(ServerSessions::Stored);
            data.save_workspace_defaults(ws, &d).unwrap();
            let mut f = data
                .snapshot(ws)
                .unwrap()
                .folders
                .iter()
                .find(|f| f.id.0.to_string() == folder)
                .cloned()
                .unwrap();
            f.defaults.metrics = Inheritable::Value(false);
            data.save_folder(&f).unwrap();
        }
        core.scope_log.lock().unwrap().clear();
        // Into the folder: the host's scope changes, so the server is told.
        assert_eq!(
            core.move_hosts(vec![moved.clone()], ws_id.clone(), Some(folder))
                .unwrap(),
            1
        );
        {
            let log = core.scope_log.lock().unwrap();
            assert_eq!(log.len(), 1);
            assert_eq!(log[0].0.to_string(), moved);
            assert_eq!(log[0].1.metrics, Some(false));
        }
        // Back to the top: the scope returns to the default.
        core.scope_log.lock().unwrap().clear();
        core.move_hosts(vec![moved.clone()], ws_id.clone(), None)
            .unwrap();
        let log = core.scope_log.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].1.metrics, Some(true));
    }

    #[test]
    fn quick_hosts_connect_like_saved_ones() {
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        assert!(
            core.quick_host("myserver".into()).is_none(),
            "a plain word is a search"
        );
        let h = core.quick_host("root@10.0.0.5:2222".into()).unwrap();
        assert_eq!(h.id, "quick:root@10.0.0.5:2222");
        assert_eq!((h.address.as_str(), h.port), ("10.0.0.5", 2222));
        assert_eq!(h.username.as_deref(), Some("root"));
        let (target, hint, _, _) = core.target(&h.id, None).unwrap();
        let Target::Remote { host, .. } = target else {
            panic!("not a remote target")
        };
        assert_eq!((host.address.as_str(), host.port), ("10.0.0.5", Some(2222)));
        assert_eq!(hint.as_deref(), Some("root"));
        let t = core.quick_host("telnet://switch.lan".into()).unwrap();
        assert_eq!((t.protocol.as_str(), t.port), ("telnet", 23));
        // Nothing was saved.
        assert!(core.hosts().unwrap().is_empty());
        core.lock();
        assert!(core.quick_host("root@10.0.0.5".into()).is_none());
    }

    #[test]
    fn create_lock_unlock() {
        let (dir, core) = core();
        assert!(core.needs_setup());
        assert!(core.create_vault("short".into()).is_err());
        let recovery = core.create_vault("correct horse".into()).unwrap();
        assert!(!core.needs_setup());
        assert!(core.is_unlocked());
        core.lock();
        assert!(!core.is_unlocked());
        assert_eq!(core.hosts(), Err(MobileError::Locked));
        // The lock screen still lists the phone's workspaces.
        assert!(core.workspaces().is_empty());
        let phone = core.phone_workspaces();
        assert_eq!(phone.len(), 1);
        assert!(phone[0].server.is_none());
        assert_eq!(core.unlock("wrong".into()), Err(MobileError::WrongPassword));
        core.unlock("correct horse".into()).unwrap();
        core.lock();
        core.unlock_with_recovery(recovery.to_lowercase()).unwrap();
        assert!(core.is_unlocked());
        drop(core);
        // Reopened: still set up, starts locked.
        let again = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        assert!(!again.needs_setup());
        assert!(!again.is_unlocked());
    }

    #[test]
    fn host_defaults_save_only_changes_and_hosts_inherit_them() {
        use crate::host_sections::HostSectionsInput;
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        let pve = core.save_host(input("pve")).unwrap();
        let ws = core.hosts().unwrap()[0].workspace_id.clone();
        let info = core.workspace_defaults(ws.clone()).unwrap();
        assert!(info.scrollback.own.is_empty());
        assert_eq!(info.scrollback.inherited, "10000 lines (from app default)");
        let same = HostSectionsInput {
            keepalive: info.keepalive.own.clone(),
            scrollback: info.scrollback.own.clone(),
            font_size: info.font_size.own.clone(),
            log_session: info.log_session.own,
            device_profile: info.device_profile.own.clone(),
            sudo_autofill: info.sudo_autofill.own,
            metrics: info.metrics.own,
            forwards: info.forwards.clone(),
            start_tunnels: info.start_tunnels,
            tmux: info.tmux.own,
            use_agent: info.use_agent.own,
            agent_forwarding: info.agent_forwarding.own,
            command_history: info.command_history.own,
            su_autofill: info.su_autofill.own,
            container_alerts: info.container_alerts.own,
            job_alerts: info.job_alerts.own,
            keepalive_max_misses: info.keepalive_max_misses.own.clone(),
            on_drop: info.on_drop.own.clone(),
            on_exit: info.on_exit.own.clone(),
            status_checks: info.status_checks.own.clone(),
            startup_snippet: info.startup_snippet.own.clone(),
            main_mount: info.main_mount.own.clone(),
            proxy_command: info.proxy_command.own.clone(),
            ignore_mounts: info.ignore_mounts.own.clone(),
            watch_paths: info.watch_paths.clone(),
            env: info.env.clone(),
            quick_actions: info.quick_actions.clone(),
            legacy_algorithms: info.legacy_algorithms.own,
        };
        // No change writes nothing.
        assert!(
            !core
                .save_workspace_defaults(ws.clone(), same.clone())
                .unwrap()
        );
        let changed = HostSectionsInput {
            scrollback: "5000".into(),
            ..same.clone()
        };
        assert!(core.save_workspace_defaults(ws.clone(), changed).unwrap());
        assert!(
            !core
                .save_workspace_defaults(
                    ws.clone(),
                    HostSectionsInput {
                        scrollback: "5000".into(),
                        ..same.clone()
                    }
                )
                .unwrap()
        );
        assert_eq!(
            core.workspace_defaults_summary(ws.clone()).unwrap(),
            "scrollback"
        );
        // A host shows it as from Host defaults.
        let sections = core
            .host_sections(Some(pve), ws.clone(), String::new())
            .unwrap();
        assert_eq!(
            sections.scrollback.inherited,
            "5000 lines (from Host defaults)"
        );
        // Back to inherited.
        assert!(core.save_workspace_defaults(ws.clone(), same).unwrap());
        assert!(
            core.workspace_defaults_summary(ws)
                .unwrap()
                .starts_with("Nothing set")
        );
    }

    #[test]
    fn about_round_trips_moves_tags_and_orders() {
        use crate::hosts_about::{FeatureSetting, HostAboutInput};
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        let pve = core.save_host(input("pve")).unwrap();
        let vm = core.save_host(input("vm")).unwrap();
        let ws = core.hosts().unwrap()[0].workspace_id.clone();
        let lab = core.new_folder(ws.clone(), None, "Lab".into()).unwrap();
        let mut i = input("vm");
        i.id = Some(vm.clone());
        i.password = None;
        i.about = Some(HostAboutInput {
            folder_id: Some(lab.clone()),
            tags: vec!["prod".into(), " Prod ".into(), "db".into()],
            colour: Some("moss".into()),
            icon: Some("database".into()),
            parent_id: Some(pve.clone()),
            notes: "rack 4\n".into(),
            sudo_password: Some("s3cret".into()),
            then_through: vec![pve.clone()],
            automatic: true,
            files_path: None,
            terminal_theme: None,
            features: vec![FeatureSetting {
                key: "files".into(),
                on: Some(false),
            }],
        });
        core.save_host(i).unwrap();
        let h = core
            .hosts()
            .unwrap()
            .into_iter()
            .find(|h| h.id == vm)
            .unwrap();
        let a = &h.about;
        assert_eq!(a.folder_id.as_deref(), Some(lab.as_str()));
        assert_eq!(a.tags, ["prod", "db"]);
        assert_eq!(a.colour.as_deref(), Some("moss"));
        assert!(a.icon_path.as_deref().is_some_and(|p| p.starts_with('M')));
        assert_eq!(a.parent_id.as_deref(), Some(pve.as_str()));
        assert_eq!(a.notes, "rack 4");
        assert!(a.has_sudo_password && a.automatic);
        assert_eq!(a.then_through, [pve.as_str()]);
        let files = a.features.iter().find(|f| f.key == "files").unwrap();
        assert!(!files.on && files.set);
        // Its card shows the buttons of an SSH host, less Files (switched
        // off here); the others are as the Features default.
        use crate::main_layout::HostAction::*;
        assert_eq!(a.actions, [Terminal, Tmux, Metrics, More]);
        // pve can't go under vm (listed under it).
        let mut p = input("pve");
        p.id = Some(pve.clone());
        p.password = None;
        p.about = Some(HostAboutInput {
            parent_id: Some(vm.clone()),
            ..a_input()
        });
        assert!(core.save_host(p).is_err());
        // Tag, move back to the top and order.
        core.tag_hosts(vec![pve.clone(), vm.clone()], "lab".into())
            .unwrap();
        assert_eq!(
            core.move_hosts(vec![vm.clone()], ws.clone(), None).unwrap(),
            1
        );
        core.reorder_host(vm.clone(), None).unwrap();
        let hosts = core.hosts().unwrap();
        let (p, v) = (
            hosts.iter().find(|h| h.id == pve).unwrap(),
            hosts.iter().find(|h| h.id == vm).unwrap(),
        );
        assert!(p.about.tags.contains(&"lab".to_string()));
        assert_eq!(v.about.folder_id, None);
        assert!(v.about.order_key < p.about.order_key);
        assert_eq!(core.folders().len(), 1);
    }

    #[test]
    fn credentials_and_quick_connect() {
        use crate::credentials::CredentialInput;
        use crate::quick::QuickInput;
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        let id = core.save_host(input("sw")).unwrap();
        let ws = core.hosts().unwrap()[0].workspace_id.clone();
        let cid = core
            .save_credential(CredentialInput {
                id: None,
                workspace_id: ws.clone(),
                name: "Admin".into(),
                username: "admin".into(),
                password: Some("pw".into()),
                private_key: None,
                passphrase: None,
                notes: Some("  rotate in June ".into()),
            })
            .unwrap();
        let mut i = input("sw");
        i.id = Some(id.clone());
        i.credential_id = Some(cid.clone());
        core.save_host(i).unwrap();
        let h = core
            .hosts()
            .unwrap()
            .into_iter()
            .find(|h| h.id == id)
            .unwrap();
        assert_eq!(
            (h.about.sign_in.as_str(), h.about.credential_id.as_deref()),
            ("credential", Some(cid.as_str()))
        );
        let list = core.credentials();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].kind.as_str(), list[0].used_by.clone()),
            ("password", vec!["sw".to_string()])
        );
        // Renamed, the password kept.
        core.save_credential(CredentialInput {
            id: Some(cid.clone()),
            workspace_id: ws.clone(),
            name: "Ops".into(),
            username: "ops".into(),
            password: None,
            private_key: None,
            passphrase: None,
            notes: None,
        })
        .unwrap();
        let c = &core.credentials()[0];
        assert!(c.name == "Ops" && c.has_secret && c.kind == "password");
        // Notes are kept when not sent, and show on the page.
        assert_eq!(c.notes, "rotate in June");
        let d = core.credential_detail(cid.clone()).unwrap();
        assert_eq!(d.notes, "rotate in June");
        assert_eq!(d.signs_in_with, "Password saved");
        assert_eq!(d.used_by.len(), 1);
        let rows = core
            .credential_rows(
                ws.clone(),
                crate::credentials::CredentialListFilter::Passwords,
                "OPS".into(),
            )
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].subtitle, "Password \u{b7} 1 host");
        assert!(
            core.credential_rows(
                ws.clone(),
                crate::credentials::CredentialListFilter::Keys,
                String::new()
            )
            .unwrap()
            .is_empty()
        );
        // Duplicate keeps the secret and picks a free name.
        let copy = core.duplicate_credential(cid.clone()).unwrap();
        let all = core.credentials();
        assert_eq!(all.len(), 2);
        let dup = all.iter().find(|c| c.id == copy).unwrap();
        assert!(dup.name == "Ops copy" && dup.has_secret && dup.kind == "password");
        assert!(dup.used_by.is_empty());
        core.delete_credential(copy).unwrap();
        core.delete_credential(cid).unwrap();
        assert!(core.credentials().is_empty());
        // Quick connect: kept in memory, or saved.
        let q = |save: bool| QuickInput {
            address: "10.0.0.9".into(),
            port: Some(2222),
            protocol: "ssh".into(),
            username: "root".into(),
            password: "pw".into(),
            private_key: String::new(),
            passphrase: String::new(),
            save,
        };
        let once = core.quick_connect(q(false), None).unwrap();
        assert!(once.id.starts_with(QUICK));
        assert!(core.target(&once.id, None).is_ok());
        assert_eq!(core.hosts().unwrap().len(), 1);
        let saved = core.quick_connect(q(true), None).unwrap();
        assert_eq!((saved.address.as_str(), saved.port), ("10.0.0.9", 2222));
        assert_eq!(core.hosts().unwrap().len(), 2);
    }

    fn a_input() -> crate::hosts_about::HostAboutInput {
        crate::hosts_about::HostAboutInput {
            folder_id: None,
            tags: Vec::new(),
            colour: None,
            icon: None,
            parent_id: None,
            notes: String::new(),
            sudo_password: None,
            then_through: Vec::new(),
            automatic: false,
            files_path: None,
            terminal_theme: None,
            features: Vec::new(),
        }
    }

    #[test]
    fn hosts_round_trip_and_keep_password() {
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        let id = core.save_host(input("Core switch")).unwrap();
        core.save_host(input("access-1")).unwrap();
        let hosts = core.hosts().unwrap();
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0].name, "access-1");
        let sw = hosts.iter().find(|h| h.id == id).unwrap();
        assert_eq!((sw.port, sw.protocol.as_str()), (22, "ssh"));
        assert_eq!(sw.username.as_deref(), Some("admin"));

        // Editing without a password keeps the saved one.
        let mut edit = input("Core switch 2");
        edit.id = Some(id.clone());
        edit.password = None;
        edit.port = Some(2222);
        core.save_host(edit).unwrap();
        let data = core.data();
        let ws = Core::local(&data).unwrap();
        let host = data
            .snapshot(ws)
            .unwrap()
            .hosts
            .iter()
            .find(|h| h.id.0.to_string() == id)
            .cloned()
            .unwrap();
        drop(data);
        assert_eq!(host.port, Some(2222));
        assert!(matches!(
            &host.settings.credential,
            CredentialChoice::Own(c) if matches!(&c.kind, CredentialKind::VaultPassword { password } if password.expose() == "pw")
        ));

        core.delete_host(id).unwrap();
        assert_eq!(core.hosts().unwrap().len(), 1);
    }

    #[test]
    fn rejects_bad_input() {
        let (_dir, core) = core();
        core.create_vault("correct horse".into()).unwrap();
        let mut bad = input("x");
        bad.address = "  ".into();
        assert!(matches!(core.save_host(bad), Err(MobileError::Invalid(_))));
        let mut rdp = input("x");
        rdp.protocol = "rdp".into();
        assert!(matches!(core.save_host(rdp), Err(MobileError::Invalid(_))));
        assert_eq!(core.delete_host("nope".into()), Err(MobileError::NotFound));
    }
}

/// A terminal on the server nobody is attached to (#116): its id, and the
/// offer's words ("Media Server has a session running since 14:02").
/// Buttons: Attach / Start a new one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DetachedSession {
    pub id: String,
    pub title: String,
    pub body: String,
}
