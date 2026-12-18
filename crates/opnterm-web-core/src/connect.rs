// SPDX-License-Identifier: GPL-3.0-or-later
//! What opening a host from the browser takes: where to connect, through
//! which jump hosts, how to sign in to each, and the trusted host keys.
//! Worked out from the decrypted vault with the same inheritance rules as
//! the apps ([`opnterm_core::inherit`], [`opnterm_core::jump`]); the
//! connection itself is in `session` (WebAssembly only).

use crate::view::WorkspaceView;
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::ids::HostId;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, folder_chain, resolve};
use opnterm_core::jump::jump_chain;
use opnterm_core::model::{CredentialKind, Host, Protocol, ServerSessions};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_proto::RelayProtocol;
use opnterm_proto::server_sessions::{self as ss, Target};

/// How to sign in to one SSH host.
#[derive(Clone)]
pub enum Login {
    Password {
        username: String,
        password: Secret,
    },
    Key {
        username: String,
        pem: Secret,
        passphrase: Option<Secret>,
    },
    /// Ask for a username and password when connecting (`username` is a
    /// suggestion, from a credential whose secret is not saved).
    Ask {
        username: Option<String>,
    },
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Login::Password { username, .. } => write!(f, "Password({username}, ***)"),
            Login::Key { username, .. } => write!(f, "Key({username}, ***)"),
            Login::Ask { username } => write!(f, "Ask({username:?})"),
        }
    }
}

/// One host on the way.
#[derive(Clone, Debug)]
pub struct Hop {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub login: Login,
    pub policy: AlgorithmPolicy,
    /// 0: no keepalives.
    pub keepalive_secs: u32,
    /// Variables to set on the shell (a refusal is a notice in the tab).
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct ConnectPlan {
    pub host: HostId,
    pub protocol: RelayProtocol,
    /// The host itself. For Telnet only `address` and `port` are used.
    pub target: Hop,
    /// SSH hosts to go through, first hop first. The relay only connects
    /// to the first; the rest are reached through SSH channels, so they
    /// stay end to end.
    pub jumps: Vec<Hop>,
    /// Trusted host keys of the workspace.
    pub known_hosts: Vec<KnownHostEntry>,
    /// "Start in tmux" (SSH): the tmux session this tab attaches to.
    pub tmux_session: Option<String>,
    /// A command to run instead of the login shell (a container's shell
    /// from the Docker tool, #106); before tmux.
    pub run: Option<String>,
    /// Things the browser leaves out (shown to the user, not errors).
    pub notes: Vec<String>,
    /// Which highlighting profile the terminal uses.
    pub device_profile: opnterm_core::model::DeviceProfile,
    /// Whether the server runs this host's sessions (server sessions).
    pub server_sessions: ServerSessions,
    /// "Collect metrics" (level 2: the server collects them).
    pub metrics: bool,
    /// Mounts and filesystem types the server's disk alerts skip.
    pub ignore_mounts: Vec<String>,
    /// The rest of the Monitoring settings, as resolved.
    pub monitor: opnterm_core::inherit::MonitorScope,
    /// The host's own terminal theme (#112); `None`: the page's.
    pub terminal_theme: Option<String>,
    /// What the host's terminal does on its own (page 3, Terminal).
    pub terminal: TerminalPlan,
}

/// The Terminal section's settings as the browser's terminal uses them.
/// Their logic is `opnterm_core::terminal_behaviour`'s, shared with the
/// apps. The browser fills sudo prompts only (no su fill).
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalPlan {
    /// "When the connection drops".
    pub on_drop: opnterm_core::model::OnDrop,
    /// "When the shell exits".
    pub on_exit: opnterm_core::model::OnExit,
    /// The startup snippet, filled in for this host and ready to type.
    pub startup: Option<Vec<u8>>,
    /// The host's quick actions.
    pub quick_actions: Vec<opnterm_core::model::QuickAction>,
    /// "Command history" for this host (the page's own switch also applies).
    pub history: bool,
    /// The password to offer at a sudo prompt: "Fill sudo" is on and the
    /// host's own, else the nearest folder's, else its login password.
    /// `None` turns the offer off.
    pub sudo_password: Option<Secret>,
}

impl ConnectPlan {
    /// The relay sees this one: the first jump host, or the host itself.
    pub fn first_hop(&self) -> &Hop {
        self.jumps.first().unwrap_or(&self.target)
    }

    /// What to run instead of the login shell.
    pub fn command(&self) -> Option<String> {
        self.run.clone().or_else(|| {
            self.tmux_session
                .as_deref()
                .map(opnterm_core::tmux::tmux_command)
        })
    }

    /// The server sessions level this host asks for (level 2 only when
    /// set so; the server may still fall back to level 1).
    pub fn level(&self) -> ss::Level {
        match self.server_sessions {
            ServerSessions::Stored => ss::Level::Stored,
            _ => ss::Level::PerSession,
        }
    }

    /// Telnet straight from the relay: readable by the server.
    pub fn unencrypted(&self) -> bool {
        self.protocol == RelayProtocol::Telnet && self.jumps.is_empty()
    }
}

/// Why a host can't be opened from the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    NoHost,
    /// Serial, RDP, VNC: named.
    Protocol(&'static str),
    NoPort,
    /// Signs in with the SSH agent (the host, and its name).
    Agent(HostId, String),
    /// Uses a proxy command (the host, and its name).
    ProxyCommand(HostId, String),
    /// Its saved credential was deleted (the host, and its name).
    MissingCredential(HostId, String),
    Jump(String),
}

/// What the page offers next to a [`PlanError`]: the host editor, open
/// where the fix is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanFix {
    /// The General tab's Credential (a deleted credential, the SSH agent).
    Credential(HostId),
    /// The Advanced tab's Connect through (a proxy command).
    ConnectThrough(HostId),
}

impl PlanFix {
    /// The button's words.
    pub fn label(self) -> &'static str {
        match self {
            Self::Credential(_) => "Choose a credential",
            Self::ConnectThrough(_) => "Choose a jump host",
        }
    }

    pub fn host(self) -> HostId {
        match self {
            Self::Credential(h) | Self::ConnectThrough(h) => h,
        }
    }
}

impl PlanError {
    /// The fix the page can open, if there is one.
    pub fn fix(&self) -> Option<PlanFix> {
        match self {
            Self::Agent(h, _) | Self::MissingCredential(h, _) => Some(PlanFix::Credential(*h)),
            Self::ProxyCommand(h, _) => Some(PlanFix::ConnectThrough(*h)),
            _ => None,
        }
    }
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoHost => f.write_str("This host is no longer in the vault."),
            Self::Protocol("Serial") => f.write_str(
                "Serial hosts can't be opened in the browser: the page connects through the \
                 OpnTerm server, which can't reach a serial port on this computer.",
            ),
            Self::Protocol(p) => write!(
                f,
                "{p} hosts can't be opened in the browser: the web page has a terminal, not a \
                 remote desktop viewer."
            ),
            Self::NoPort => f.write_str("This host has no port."),
            Self::Agent(_, h) => write!(
                f,
                "{h} signs in with an SSH agent, which runs on a computer and which a web page \
                 has no way to reach. Give {h} a saved key or password instead."
            ),
            Self::ProxyCommand(_, h) => write!(
                f,
                "{h} connects through a proxy command, a program run on a computer, which a web \
                 page can't run. Connect through a jump host instead: a saved SSH host that \
                 reaches {h}."
            ),
            Self::MissingCredential(_, h) => write!(
                f,
                "The saved credential {h} signs in with was deleted. Choose another, or make a \
                 new one."
            ),
            Self::Jump(e) => write!(f, "Can't connect through a jump host: {e}."),
        }
    }
}

pub(crate) fn settings(ws: &WorkspaceView, host: &Host) -> EffectiveSettings {
    let chain = folder_chain(&ws.folders, host.folder);
    resolve(host, &chain, ws.workspace_ref(), &ws.credentials)
}

/// The mounts and filesystem types `host`'s disk alerts skip.
pub(crate) fn ignore_mounts_of(ws: &WorkspaceView, host: &Host) -> Vec<String> {
    opnterm_core::inherit::ignore_mounts(host, &ws.folders, &ws.workspace_ref().defaults)
}

/// [`MonitorScope`](opnterm_core::inherit::MonitorScope) of `host`.
pub(crate) fn monitor_of(ws: &WorkspaceView, host: &Host) -> opnterm_core::inherit::MonitorScope {
    opnterm_core::inherit::monitor_scope(host, &ws.folders, &ws.workspace_ref().defaults)
}

fn login(host: &Host, eff: &EffectiveSettings) -> Result<Login, PlanError> {
    Ok(match &eff.credential.value {
        ResolvedCredential::MissingSaved(_) => {
            return Err(PlanError::MissingCredential(host.id, host.name.clone()));
        }
        ResolvedCredential::AskEveryTime => Login::Ask { username: None },
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) if c.kind.secret_missing() => {
            Login::Ask {
                username: (!c.username.is_empty()).then(|| c.username.clone()),
            }
        }
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => match &c.kind {
            CredentialKind::VaultPassword { password } => Login::Password {
                username: c.username.clone(),
                password: password.clone(),
            },
            CredentialKind::VaultKey {
                private_key,
                passphrase,
            } => Login::Key {
                username: c.username.clone(),
                pem: private_key.clone(),
                passphrase: passphrase.clone(),
            },
            CredentialKind::Agent { .. } => {
                return Err(PlanError::Agent(host.id, host.name.clone()));
            }
            CredentialKind::AskEveryTime => Login::Ask { username: None },
        },
    })
}

/// `direct`: reached by the relay itself, so its proxy command would be
/// used (through a jump host it is not, as in the apps).
fn hop(ws: &WorkspaceView, host: &Host, ssh: bool, direct: bool) -> Result<Hop, PlanError> {
    let eff = settings(ws, host);
    if direct && eff.proxy_command.value.is_some() {
        return Err(PlanError::ProxyCommand(host.id, host.name.clone()));
    }
    Ok(Hop {
        name: host.name.clone(),
        address: host.address.trim().to_string(),
        port: host.effective_port().ok_or(PlanError::NoPort)?,
        login: if ssh {
            login(host, &eff)?
        } else {
            Login::Ask { username: None }
        },
        policy: eff.algorithms.value.clone(),
        keepalive_secs: eff.keepalive_secs.value,
        // A name an editor would refuse (from an import or a backup) is
        // never sent.
        env: host
            .settings
            .env
            .iter()
            .filter(|(name, _)| opnterm_core::forms::valid_env_name(name))
            .cloned()
            .collect(),
    })
}

/// The plan for a quick-connect host (not saved): as [`plan`], with
/// `host` in a copy of the workspace for the planning only. A host that
/// has since been saved plans as itself.
pub fn plan_quick(
    ws: &WorkspaceView,
    host: &Host,
    open_sessions: &[&str],
) -> Result<ConnectPlan, PlanError> {
    if ws.host(host.id).is_some() {
        return plan(ws, host.id, open_sessions);
    }
    let mut copy = ws.clone();
    copy.hosts.push(host.clone());
    plan(&copy, host.id, open_sessions)
}

/// The plan for opening `id`. `open_sessions` are the tmux session names
/// the page's other tabs use (a new tab gets its own).
pub fn plan(
    ws: &WorkspaceView,
    id: HostId,
    open_sessions: &[&str],
) -> Result<ConnectPlan, PlanError> {
    let host = ws.host(id).ok_or(PlanError::NoHost)?;
    let protocol = match host.protocol {
        Protocol::Ssh => RelayProtocol::Ssh,
        Protocol::Telnet => RelayProtocol::Telnet,
        Protocol::Serial => return Err(PlanError::Protocol("Serial")),
        Protocol::Rdp => return Err(PlanError::Protocol("RDP")),
        Protocol::Vnc => return Err(PlanError::Protocol("VNC")),
    };
    let ssh = protocol == RelayProtocol::Ssh;
    let eff = settings(ws, host);
    let chain = jump_chain(host, &ws.hosts, |h| settings(ws, h).jump_host.value)
        .map_err(|e| PlanError::Jump(e.to_string()))?;
    let mut jumps = Vec::new();
    for (i, h) in chain.into_iter().enumerate() {
        jumps.push(hop(ws, h, true, i == 0)?);
    }
    let target = hop(ws, host, ssh, jumps.is_empty())?;
    let mut notes = Vec::new();
    if ssh && !host.settings.forwards.is_empty() {
        notes.push(
            "Port forwards are not started in the browser: a web page can't listen on a port. \
             A tunnel on the OpnTerm server can stand in for one: see the host's Forwarding tab."
                .to_string(),
        );
    }
    let tmux_session = (ssh && eff.tmux.value)
        .then(|| opnterm_core::tmux::tmux_session_name(&host.name, open_sessions));
    let username = match &target.login {
        Login::Password { username, .. } | Login::Key { username, .. } => Some(username.as_str()),
        Login::Ask { username } => username.as_deref(),
    };
    let startup = eff
        .startup_snippet
        .value
        .and_then(|id| ws.snippets.iter().find(|s| s.id == id))
        .and_then(|sn| {
            opnterm_core::terminal_behaviour::startup_bytes(
                &sn.body,
                &host.name,
                &host.address,
                username.unwrap_or_default(),
            )
        });
    let terminal = TerminalPlan {
        on_drop: eff.on_drop.value,
        on_exit: eff.on_exit.value,
        startup,
        quick_actions: host.settings.quick_actions.clone(),
        history: eff.command_history.value,
        // The resolved sudo password (host, then folders), else the login
        // password: as on desktop.
        sudo_password: (ssh && eff.sudo_autofill.value)
            .then(|| {
                sudo_password_of(ws, host).or_else(|| match &target.login {
                    Login::Password { password, .. } => Some(password.clone()),
                    _ => None,
                })
            })
            .flatten(),
    };
    Ok(ConnectPlan {
        host: id,
        protocol,
        target,
        jumps,
        known_hosts: ws.known_hosts.clone(),
        tmux_session,
        run: None,
        notes,
        device_profile: eff.device_profile.value.clone(),
        // Connect from Automatic (#103): the browser reaches hosts through
        // the server's relay, end to end, so it takes it as This device.
        server_sessions: if host.settings.about.automatic {
            ServerSessions::Off
        } else {
            eff.server_sessions.value
        },
        metrics: eff.metrics.value,
        ignore_mounts: ignore_mounts_of(ws, host),
        monitor: monitor_of(ws, host),
        terminal_theme: host.settings.about.terminal_theme.clone(),
        terminal,
    })
}

/// The sudo password saved for `host`: its own, else its nearest folder's
/// (a folder's reaches the hosts inside it, however deep).
pub fn sudo_password_of(ws: &WorkspaceView, host: &Host) -> Option<opnterm_core::secret::Secret> {
    opnterm_core::inherit::sudo_password_in(host, &ws.folders)
}

/// Whether `host` is set to keep its credential on the server (level 2),
/// directly or from its folder or workspace.
pub fn wants_kept(ws: &WorkspaceView, host: HostId) -> bool {
    ws.host(host)
        .is_some_and(|h| settings(ws, h).server_sessions.value == ServerSessions::Stored)
}

/// Whether `host` is set up for the server's monitoring: its credential
/// kept on the server and Collect metrics on, directly or inherited.
pub fn wants_monitoring(ws: &WorkspaceView, host: &Host) -> bool {
    let eff = settings(ws, host);
    eff.server_sessions.value == ServerSessions::Stored && eff.metrics.value
}

/// What the server should alert on and how often it checks `host` when its
/// credential is kept there: every Monitoring setting, as resolved here
/// (#127). `None` when the host is not kept on the server.
pub fn server_scope(
    ws: &WorkspaceView,
    host: &Host,
) -> Option<opnterm_core::inherit::MonitorScope> {
    (settings(ws, host).server_sessions.value == ServerSessions::Stored)
        .then(|| monitor_of(ws, host))
}

/// The state to compare with after a save of a folder's Host settings or
/// of the workspace's Host defaults: see [`server_scopes`].
pub fn scopes_before(ws: &WorkspaceView) -> opnterm_core::inherit::ScopeSnapshot {
    opnterm_core::inherit::ScopeSnapshot::new(&ws.hosts, &ws.folders, &ws.workspace_ref().defaults)
}

/// [`server_scope`] of each kept host of `ws` whose Collect metrics or
/// Ignore mounts that save changed (`before`: from [`scopes_before`]).
pub fn server_scopes(
    ws: &WorkspaceView,
    before: &opnterm_core::inherit::ScopeSnapshot,
) -> Vec<(HostId, opnterm_core::inherit::MonitorScope)> {
    opnterm_core::inherit::changed_scopes(
        before,
        (&ws.hosts, &ws.folders, &ws.workspace_ref().defaults),
    )
}

/// The trusted keys for one hop.
fn keys_for(known: &[KnownHostEntry], hop: &Hop) -> Vec<ss::KnownKey> {
    let mine: Vec<KnownHostEntry> = known
        .iter()
        .filter(|k| k.port == hop.port && k.host.eq_ignore_ascii_case(&hop.address))
        .cloned()
        .collect();
    opnterm_sync::server_run::known_keys(&mine)
}

fn sealed_hop(
    hop: &Hop,
    protocol: ss::Protocol,
    known: &[KnownHostEntry],
    jump: Option<Target>,
) -> Result<Target, String> {
    let (username, secret) = match (&hop.login, protocol) {
        (_, ss::Protocol::Telnet) => (String::new(), ss::Secret::None),
        (Login::Password { username, password }, _) => (
            username.clone(),
            ss::Secret::Password {
                password: zeroize::Zeroizing::new(password.expose().to_string()),
            },
        ),
        (
            Login::Key {
                username,
                pem,
                passphrase,
            },
            _,
        ) => (
            username.clone(),
            ss::Secret::Key {
                private_key: zeroize::Zeroizing::new(pem.expose().to_string()),
                passphrase: passphrase
                    .as_ref()
                    .map(|p| zeroize::Zeroizing::new(p.expose().to_string())),
            },
        ),
        (Login::Ask { .. }, _) => {
            return Err(format!(
                "{} asks for its login when connecting, which the server can\u{2019}t do",
                hop.name
            ));
        }
    };
    Ok(Target {
        protocol,
        address: hop.address.clone(),
        port: hop.port,
        username,
        secret,
        known_hosts: keys_for(known, hop),
        jump: jump.map(Box::new),
        algorithms: opnterm_sync::server_run::algorithm_names(&hop.policy),
    })
}

impl ConnectPlan {
    /// What the server needs to connect to this host by itself (server
    /// sessions), or why it can't: a login asked for when connecting
    /// can't be handed over. Only this host and its jump hosts are in it.
    pub fn server_target(&self) -> Result<Target, String> {
        let mut jump = None;
        for h in &self.jumps {
            jump = Some(sealed_hop(h, ss::Protocol::Ssh, &self.known_hosts, jump)?);
        }
        let protocol = match self.protocol {
            RelayProtocol::Telnet => ss::Protocol::Telnet,
            _ => ss::Protocol::Ssh,
        };
        sealed_hop(&self.target, protocol, &self.known_hosts, jump)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::forward::PortForward;
    use opnterm_core::ids::{CredentialId, WorkspaceId};
    use opnterm_core::model::{
        Credential, CredentialChoice, HostSettings, Inheritable, Workspace, WorkspaceKind,
    };
    use opnterm_core::order::OrderKey;

    fn ws() -> WorkspaceView {
        WorkspaceView {
            workspace: Some(Workspace {
                id: WorkspaceId::new(),
                name: "W".into(),
                kind: WorkspaceKind::Server {
                    url: "https://x".into(),
                },
                defaults: HostSettings::default(),
            }),
            ..WorkspaceView::default()
        }
    }

    fn add_host(w: &mut WorkspaceView, name: &str, protocol: Protocol) -> HostId {
        let h = Host {
            id: HostId::new(),
            workspace: w.id(),
            folder: None,
            name: name.into(),
            protocol,
            address: format!(" {name}.lan "),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        };
        let id = h.id;
        w.hosts.push(h);
        id
    }

    #[test]
    fn a_quick_host_is_planned_without_being_saved() {
        let w = ws();
        let t = opnterm_core::quick::parse("root@10.0.0.5:2222").unwrap();
        let h = opnterm_core::quick::quick_host(&t, w.id());
        let p = plan_quick(&w, &h, &[]).unwrap();
        assert_eq!(p.host, h.id);
        assert_eq!(
            (p.target.address.as_str(), p.target.port),
            ("10.0.0.5", 2222)
        );
        assert!(matches!(&p.target.login, Login::Ask { username: Some(u) } if u == "root"));
        assert!(w.hosts.is_empty(), "the workspace is not changed");
        // A saved host plans as itself, even when asked as a quick one.
        let mut w = w;
        w.hosts.push(h.clone());
        assert_eq!(plan_quick(&w, &h, &[]).unwrap().host, h.id);
    }

    fn host_mut(w: &mut WorkspaceView, id: HostId) -> &mut Host {
        w.hosts.iter_mut().find(|h| h.id == id).unwrap()
    }

    fn own(w: &WorkspaceView, kind: CredentialKind) -> CredentialChoice {
        CredentialChoice::Own(Box::new(Credential {
            notes: String::new(),
            id: CredentialId::new(),
            workspace: w.id(),
            name: "c".into(),
            username: "admin".into(),
            domain: None,
            kind,
        }))
    }

    #[test]
    fn ssh_with_a_saved_password() {
        let mut w = ws();
        let h = add_host(&mut w, "router", Protocol::Ssh);
        let c = own(
            &w,
            CredentialKind::VaultPassword {
                password: Secret::from("pw"),
            },
        );
        host_mut(&mut w, h).settings.credential = c;
        let p = plan(&w, h, &[]).unwrap();
        assert_eq!(p.protocol, RelayProtocol::Ssh);
        assert_eq!(
            (p.target.address.as_str(), p.target.port),
            ("router.lan", 22)
        );
        assert!(
            matches!(&p.target.login, Login::Password { username, password }
            if username == "admin" && password.expose() == "pw")
        );
        assert_eq!(p.target.keepalive_secs, 30);
        assert!(p.jumps.is_empty() && p.notes.is_empty() && p.command().is_none());
        assert!(!p.unencrypted());
        assert_eq!(p.first_hop().name, "router");
        // The password never shows in debug output.
        assert!(!format!("{p:?}").contains("\"pw\""));
    }

    #[test]
    fn a_folders_sudo_password_is_offered_when_fill_sudo_is_on() {
        use opnterm_core::ids::FolderId;
        use opnterm_core::model::{Folder, SortMode};
        let mut w = ws();
        let mut fs = HostSettings::default();
        fs.about.sudo_password = Some(Secret::from("folder-pw"));
        fs.sudo_autofill = Inheritable::Value(true);
        let f = Folder {
            id: FolderId::new(),
            workspace: w.id(),
            parent: None,
            name: "f".into(),
            sort_mode: SortMode::Custom,
            order_key: OrderKey::first(),
            defaults: fs,
        };
        let fid = f.id;
        w.folders.push(f);
        let h = add_host(&mut w, "box", Protocol::Ssh);
        host_mut(&mut w, h).folder = Some(fid);
        let p = plan(&w, h, &[]).unwrap();
        assert_eq!(
            p.terminal.sudo_password.as_ref().map(Secret::expose),
            Some("folder-pw")
        );
        // The host's own wins; turning the switch off on the host drops it.
        host_mut(&mut w, h).settings.about.sudo_password = Some(Secret::from("own"));
        let p = plan(&w, h, &[]).unwrap();
        assert_eq!(
            p.terminal.sudo_password.as_ref().map(Secret::expose),
            Some("own")
        );
        host_mut(&mut w, h).settings.sudo_autofill = Inheritable::Value(false);
        assert!(plan(&w, h, &[]).unwrap().terminal.sudo_password.is_none());
    }

    #[test]
    fn asks_when_nothing_is_saved() {
        let mut w = ws();
        let h = add_host(&mut w, "a", Protocol::Ssh);
        let p = plan(&w, h, &[]).unwrap();
        assert!(matches!(p.target.login, Login::Ask { username: None }));
        // A credential whose password was stripped suggests its username.
        let c = own(
            &w,
            CredentialKind::VaultPassword {
                password: Secret::from(""),
            },
        );
        host_mut(&mut w, h).settings.credential = c;
        let p = plan(&w, h, &[]).unwrap();
        assert!(matches!(&p.target.login, Login::Ask { username: Some(u) } if u == "admin"));
    }

    #[test]
    fn what_the_browser_cannot_do() {
        let mut w = ws();
        let agent = add_host(&mut w, "agent", Protocol::Ssh);
        let c = own(
            &w,
            CredentialKind::Agent {
                socket: None,
                key_hint: None,
            },
        );
        host_mut(&mut w, agent).settings.credential = c;
        assert_eq!(
            plan(&w, agent, &[]).unwrap_err(),
            PlanError::Agent(agent, "agent".into())
        );

        let proxied = add_host(&mut w, "proxied", Protocol::Ssh);
        host_mut(&mut w, proxied).settings.proxy_command =
            Inheritable::Value(Some("nc %h %p".into()));
        assert_eq!(
            plan(&w, proxied, &[]).unwrap_err(),
            PlanError::ProxyCommand(proxied, "proxied".into())
        );

        let serial = add_host(&mut w, "console", Protocol::Serial);
        assert_eq!(
            plan(&w, serial, &[]).unwrap_err(),
            PlanError::Protocol("Serial")
        );
        let rdp = add_host(&mut w, "desk", Protocol::Rdp);
        assert!(plan(&w, rdp, &[]).unwrap_err().to_string().contains("RDP"));

        let missing = add_host(&mut w, "gone", Protocol::Ssh);
        host_mut(&mut w, missing).settings.credential =
            CredentialChoice::Saved(CredentialId::new());
        assert_eq!(
            plan(&w, missing, &[]).unwrap_err(),
            PlanError::MissingCredential(missing, "gone".into())
        );
        assert_eq!(plan(&w, HostId::new(), &[]).unwrap_err(), PlanError::NoHost);

        // Each says why, never "use the app", and offers the fix it can.
        let fix = |h| plan(&w, h, &[]).unwrap_err().fix();
        assert_eq!(fix(agent), Some(PlanFix::Credential(agent)));
        assert_eq!(fix(missing), Some(PlanFix::Credential(missing)));
        assert_eq!(fix(proxied), Some(PlanFix::ConnectThrough(proxied)));
        assert_eq!(fix(serial), None);
        assert_eq!(PlanFix::Credential(agent).label(), "Choose a credential");
        for h in [agent, proxied, serial, rdp, missing] {
            let text = plan(&w, h, &[]).unwrap_err().to_string();
            assert!(!text.contains("OpnTerm app"), "{text}");
        }

        // Forwards are left out, with a note.
        let fwd = add_host(&mut w, "fwd", Protocol::Ssh);
        host_mut(&mut w, fwd)
            .settings
            .forwards
            .push(PortForward::local(8080, "localhost", 80));
        assert_eq!(plan(&w, fwd, &[]).unwrap().notes.len(), 1);
    }

    #[test]
    fn jump_hosts_and_telnet() {
        let mut w = ws();
        let bastion = add_host(&mut w, "bastion", Protocol::Ssh);
        let edge = add_host(&mut w, "edge", Protocol::Ssh);
        let switch = add_host(&mut w, "switch", Protocol::Telnet);
        host_mut(&mut w, edge).settings.jump_host = Inheritable::Value(Some(bastion));
        host_mut(&mut w, switch).settings.jump_host = Inheritable::Value(Some(edge));
        // The target's proxy command is not used through a jump host.
        host_mut(&mut w, switch).settings.proxy_command =
            Inheritable::Value(Some("nc %h %p".into()));
        let p = plan(&w, switch, &[]).unwrap();
        let names: Vec<_> = p.jumps.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["bastion", "edge"]);
        assert_eq!(p.first_hop().name, "bastion");
        assert_eq!((p.protocol, p.target.port), (RelayProtocol::Telnet, 23));
        // Telnet inside SSH channels: the relay only sees SSH.
        assert!(!p.unencrypted());

        let direct = add_host(&mut w, "plain", Protocol::Telnet);
        assert!(plan(&w, direct, &[]).unwrap().unencrypted());

        // A jump host that is not SSH.
        let bad = add_host(&mut w, "bad", Protocol::Ssh);
        host_mut(&mut w, bad).settings.jump_host = Inheritable::Value(Some(direct));
        assert!(matches!(
            plan(&w, bad, &[]).unwrap_err(),
            PlanError::Jump(_)
        ));
    }

    #[test]
    fn what_the_server_gets_for_server_sessions() {
        let mut w = ws();
        let pw = |w: &WorkspaceView| {
            own(
                w,
                CredentialKind::VaultPassword {
                    password: Secret::from("pw"),
                },
            )
        };
        let bastion = add_host(&mut w, "bastion", Protocol::Ssh);
        let switch = add_host(&mut w, "switch", Protocol::Telnet);
        let other = add_host(&mut w, "other", Protocol::Ssh);
        host_mut(&mut w, bastion).settings.credential = pw(&w);
        host_mut(&mut w, switch).settings.jump_host = Inheritable::Value(Some(bastion));
        host_mut(&mut w, switch).settings.server_sessions =
            Inheritable::Value(ServerSessions::PerSession);
        for (name, port) in [
            ("bastion.lan", 22),
            ("other.lan", 22),
            ("bastion.lan", 2200),
        ] {
            w.known_hosts.push(KnownHostEntry {
                host: name.into(),
                port,
                algorithm: "ssh-ed25519".into(),
                fingerprint_sha256: format!("SHA256:{name}{port}"),
            });
        }
        let p = plan(&w, switch, &[]).unwrap();
        assert_eq!(p.server_sessions, ServerSessions::PerSession);
        // Connect from Automatic: the browser uses the relay (#103).
        host_mut(&mut w, switch).settings.about.automatic = true;
        assert_eq!(
            plan(&w, switch, &[]).unwrap().server_sessions,
            ServerSessions::Off
        );
        host_mut(&mut w, switch).settings.about.automatic = false;
        let t = p.server_target().unwrap();
        // The host, with the jump host it goes through: nothing else.
        assert_eq!(
            (t.protocol, t.address.as_str(), t.port),
            (ss::Protocol::Telnet, "switch.lan", 23)
        );
        assert!(matches!(t.secret, ss::Secret::None));
        let j = t.jump.as_deref().unwrap();
        assert_eq!(
            (j.address.as_str(), j.username.as_str()),
            ("bastion.lan", "admin")
        );
        assert!(
            matches!(&j.secret, ss::Secret::Password { password } if password.as_str() == "pw")
        );
        // Only the keys for that hop.
        assert_eq!(j.known_hosts.len(), 1);
        assert_eq!(j.known_hosts[0].fingerprint_sha256, "SHA256:bastion.lan22");
        assert!(j.jump.is_none());
        assert!(j.algorithms.contains(&"Ed25519".to_string()));
        // Off by default; a login asked for when connecting can't be handed over.
        let p = plan(&w, other, &[]).unwrap();
        assert_eq!(p.server_sessions, ServerSessions::Off);
        assert!(
            p.server_target()
                .unwrap_err()
                .contains("asks for its login")
        );
    }

    #[test]
    fn the_terminal_settings_reach_the_plan() {
        use opnterm_core::model::{OnDrop, OnExit, QuickAction, Snippet};
        let mut w = ws();
        let h = add_host(&mut w, "box", Protocol::Ssh);
        // Defaults: show Reconnect, close on a clean exit, history on.
        let p = plan(&w, h, &[]).unwrap().terminal;
        assert_eq!(p.on_drop, OnDrop::ShowReconnect);
        assert_eq!(p.on_exit, OnExit::CloseTab);
        assert!(p.startup.is_none() && p.quick_actions.is_empty() && p.history);
        let snippet = Snippet {
            id: opnterm_core::ids::SnippetId::new(),
            workspace: w.id(),
            name: "hello".into(),
            body: "echo {HOST} {USER}".into(),
            profile: None,
            order_key: OrderKey::first(),
            hosts: Vec::new(),
            save_output: false,
            folder: String::new(),
        };
        let sid = snippet.id;
        w.snippets.push(snippet);
        let c = own(
            &w,
            CredentialKind::VaultPassword {
                password: Secret::from("pw"),
            },
        );
        let host = host_mut(&mut w, h);
        host.settings.on_drop = Inheritable::Value(OnDrop::Reconnect);
        host.settings.on_exit = Inheritable::Value(OnExit::KeepTab);
        host.settings.command_history = Inheritable::Value(false);
        host.settings.startup_snippet = Inheritable::Value(Some(sid));
        host.settings.quick_actions = vec![QuickAction {
            label: "Up".into(),
            command: "uptime".into(),
        }];
        host.settings.credential = c;
        let p = plan(&w, h, &[]).unwrap().terminal;
        assert_eq!(p.on_drop, OnDrop::Reconnect);
        assert_eq!(p.on_exit, OnExit::KeepTab);
        assert!(!p.history);
        assert_eq!(p.quick_actions[0].label, "Up");
        assert_eq!(p.startup.as_deref(), Some(&b"echo box admin\r"[..]));
    }

    #[test]
    fn tmux_gets_its_own_session_per_tab() {
        let mut w = ws();
        let h = add_host(&mut w, "Web Server", Protocol::Ssh);
        host_mut(&mut w, h).settings.tmux = Inheritable::Value(true);
        let p = plan(&w, h, &[]).unwrap();
        assert_eq!(p.tmux_session.as_deref(), Some("opnterm-web-server"));
        assert!(p.command().unwrap().contains("opnterm-web-server"));
        let p = plan(&w, h, &["opnterm-web-server"]).unwrap();
        assert_eq!(p.tmux_session.as_deref(), Some("opnterm-web-server-2"));
    }
}

#[cfg(test)]
mod parity {
    use super::*;

    /// What each client resolves, as JSON (value + where it came from).
    fn project(
        e: &opnterm_core::inherit::EffectiveSettings,
        host: &opnterm_core::model::Host,
    ) -> serde_json::Value {
        use opnterm_core::inherit::Source;
        use serde_json::json;
        let src = |s: Source| match s {
            Source::Host => "host",
            Source::Folder(_) => "folder",
            Source::Workspace => "workspace",
            Source::App => "app",
        };
        let on_drop = |d| match d {
            opnterm_core::model::OnDrop::ShowReconnect => "show_reconnect",
            opnterm_core::model::OnDrop::Reconnect => "reconnect",
        };
        let on_exit = |d| match d {
            opnterm_core::model::OnExit::CloseTab => "close_tab",
            opnterm_core::model::OnExit::KeepTab => "keep_tab",
        };
        json!({
            "sudo_autofill": {"value": e.sudo_autofill.value, "source": src(e.sudo_autofill.source)},
            "su_autofill": {"value": e.su_autofill.value, "source": src(e.su_autofill.source)},
            "keepalive_max_misses": {"value": e.keepalive_max_misses.value, "source": src(e.keepalive_max_misses.source)},
            "on_drop": {"value": on_drop(e.on_drop.value), "source": src(e.on_drop.source)},
            "on_exit": {"value": on_exit(e.on_exit.value), "source": src(e.on_exit.source)},
            "ignore_mounts": {"value": e.ignore_mounts.value, "source": src(e.ignore_mounts.source)},
            "main_mount": {"value": e.main_mount.value, "source": src(e.main_mount.source)},
            "command_history": {"value": e.command_history.value, "source": src(e.command_history.source)},
            "env": host.settings.env,
        })
    }

    const FIXTURE: &str = include_str!("../../opnterm-core/tests/fixtures/parity.json");

    /// The same fixture and expected JSON as `opnterm-state/tests/parity.rs`
    /// and `opnterm-mobile`'s host sections.
    #[test]
    fn the_three_paths_resolve_alike() {
        let fx: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        let input = &fx["input"];
        let workspace: opnterm_core::model::Workspace =
            serde_json::from_value(input["workspace"].clone()).unwrap();
        let folders: Vec<opnterm_core::model::Folder> =
            serde_json::from_value(input["folders"].clone()).unwrap();
        let host: opnterm_core::model::Host =
            serde_json::from_value(input["host"].clone()).unwrap();
        let view = WorkspaceView {
            workspace: Some(workspace),
            folders,
            ..Default::default()
        };
        let e = settings(&view, &host);
        assert_eq!(project(&e, &host), fx["expected"]);
    }

    /// What the browser connects the fixture's host with: `plan` (the
    /// terminal's settings), `settings` (what the editor shows and where it
    /// comes from) and `sudo_password_of` (the run-again path's password).
    #[test]
    fn the_browser_connects_the_host_as_the_others_do() {
        use opnterm_core::host_editor::from_text;
        use opnterm_core::model::{OnDrop, OnExit};
        let fx: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        let input = &fx["input"];
        let workspace: opnterm_core::model::Workspace =
            serde_json::from_value(input["workspace"].clone()).unwrap();
        let folders: Vec<opnterm_core::model::Folder> =
            serde_json::from_value(input["folders"].clone()).unwrap();
        let host: opnterm_core::model::Host =
            serde_json::from_value(input["host"].clone()).unwrap();
        let view = WorkspaceView {
            workspace: Some(workspace),
            folders,
            hosts: vec![host.clone()],
            ..Default::default()
        };
        let planned = plan(&view, host.id, &[]).unwrap().terminal;
        use opnterm_core::inherit::{InheritField as F, clear_override};
        let s = settings(&view, &host);
        // What a row says it inherits: the host's own value cleared.
        let inherited = |field| {
            let mut h = host.clone();
            clear_override(&mut h, field);
            settings(&view, &h)
        };
        let f = |source| from_text(&source, &view.folders);
        let got = serde_json::json!({
            "sudo_autofill": s.sudo_autofill.value,
            "su_autofill": s.su_autofill.value,
            "sudo_password": sudo_password_of(&view, &host).map(|p| p.expose().to_string()),
            "on_drop_reconnect": planned.on_drop == OnDrop::Reconnect,
            "close_on_exit": planned.on_exit == OnExit::CloseTab,
            "from": {
                "sudo_autofill": f(inherited(F::SudoAutofill).sudo_autofill.source),
                "su_autofill": f(inherited(F::SuAutofill).su_autofill.source),
                "on_exit": f(inherited(F::OnExit).on_exit.source),
                "on_drop": f(inherited(F::OnDrop).on_drop.source),
                "keepalive_max_misses": f(inherited(F::KeepaliveMaxMisses).keepalive_max_misses.source),
                "command_history": f(inherited(F::CommandHistory).command_history.source),
            },
        });
        assert_eq!(got, fx["paths"]);
    }
}
