// SPDX-License-Identifier: GPL-3.0-or-later
use crate::algorithms::AlgorithmPolicy;
use crate::forward::{ForwardKind, PortForward};
use crate::ids::{CredentialId, FolderId, HostId, NetworkId, SnippetId, WorkspaceId};
use crate::order::OrderKey;
use crate::secret::Secret;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Protocol {
    Ssh,
    Telnet,
    Serial,
    Rdp,
    Vnc,
}

impl Protocol {
    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Ssh => Some(22),
            Self::Telnet => Some(23),
            Self::Serial => None,
            Self::Rdp => Some(3389),
            Self::Vnc => Some(5900),
        }
    }

    pub fn available_in_this_release(self) -> bool {
        matches!(self, Self::Ssh | Self::Telnet)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Inheritable<T> {
    Inherit,
    Value(T),
}

impl<T> Inheritable<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Inherit => None,
            Self::Value(v) => Some(v),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    pub id: CredentialId,
    pub workspace: WorkspaceId,
    pub name: String,
    pub username: String,
    pub domain: Option<String>,
    pub kind: CredentialKind,
    /// Free text about the credential (page 4). Always written, so clearing
    /// it is not undone by the unknown-field overlay. Absent from records
    /// saved by 0.5, which read it as empty.
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CredentialKind {
    Agent {
        socket: Option<PathBuf>,
        key_hint: Option<String>,
    },
    VaultKey {
        private_key: Secret,
        passphrase: Option<Secret>,
    },
    VaultPassword {
        password: Secret,
    },
    AskEveryTime,
}

impl CredentialKind {
    /// A vault password or key whose secret is empty, e.g. one stripped by a
    /// plain (no-passphrase) export. It must be asked for, not sent.
    pub fn secret_missing(&self) -> bool {
        match self {
            CredentialKind::VaultPassword { password } => password.expose().is_empty(),
            CredentialKind::VaultKey { private_key, .. } => private_key.expose().trim().is_empty(),
            CredentialKind::Agent { .. } | CredentialKind::AskEveryTime => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CredentialChoice {
    Inherit,
    Saved(CredentialId),
    Own(Box<Credential>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceProfile {
    Auto,
    Named(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Route {
    Direct,
    ViaServer,
}

/// Whether the OpnTerm server may connect to a host by itself ("Server
/// sessions"). Off by default: the apps and the browser then connect
/// end to end, and the server never sees the host's credential. Turning it
/// on hands the server what it needs for that host only, so a compromised
/// server can read that credential and those sessions. The apps never need
/// the server to connect: with the server out of reach they connect
/// directly, as with `Off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ServerSessions {
    Off,
    /// Level 1: the credential is handed over when a server session starts
    /// and kept in the server's memory only, for that session.
    PerSession,
    /// Level 2: the credential is kept on the server, sealed with the
    /// server's key, so tunnels and checks can run when no app is open.
    Stored,
}

impl ServerSessions {
    pub fn is_on(self) -> bool {
        self != Self::Off
    }

    /// The setting's name in editors.
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::PerSession => "Sessions on the server",
            Self::Stored => "Credential kept on the server",
        }
    }

    /// What the choice means, under the setting.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Off => {
                "OpnTerm connects from your device, end to end. The server never \
                 sees this host's credential or what its sessions show."
            }
            Self::PerSession => {
                "Sessions can run on your OpnTerm server and keep running when \
                 you close the app or the tab, so you can pick them up from another device. \
                 The credential is handed to the server for each session and kept only in its \
                 memory. When the server can't be reached, OpnTerm connects directly as usual."
            }
            Self::Stored => {
                "Like sessions on the server, and the server also keeps the \
                 credential (sealed with its own key), so tunnels and checks can run when no \
                 device is on. When the server can't be reached, OpnTerm connects directly as \
                 usual."
            }
        }
    }

    /// The question asked before turning it on, as (title, body, button),
    /// for one host or for the hosts in a folder. `None` for `Off`.
    pub fn confirmation(self, folder: bool) -> Option<(String, String, &'static str)> {
        let (this, these, is) = if folder {
            (
                "the hosts in this folder",
                "these hosts (all in this folder that don\u{2019}t set their own)",
                "are",
            )
        } else {
            ("this host", "this host", "is")
        };
        let tail = format!(
            "It can read everything shown in those sessions. If the server is ever \
             compromised, so {is} {these}. Hosts left off are not affected."
        );
        match self {
            Self::Off => None,
            Self::PerSession => Some((
                format!("Let the server connect to {this}?"),
                format!(
                    "Your OpnTerm server will get the credential of {these} each time a \
                     session starts, kept only in its memory. {tail}"
                ),
                "Turn on",
            )),
            Self::Stored => Some((
                format!("Keep the credential of {this} on the server?"),
                format!(
                    "Your OpnTerm server will keep the credential of {these}, sealed with the \
                     server\u{2019}s own key, and can connect at any time, also when none of \
                     your devices is on. {tail}"
                ),
                "Keep it on the server",
            )),
        }
    }

    /// Whether changing from `before` to `self` hands the server more (and
    /// so asks first).
    pub fn hands_over_more(self, before: Self) -> bool {
        let rank = |s: Self| match s {
            Self::Off => 0,
            Self::PerSession => 1,
            Self::Stored => 2,
        };
        rank(self) > rank(before)
    }

    /// The badge on opted-in hosts.
    pub fn badge(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::PerSession | Self::Stored => Some("Server"),
        }
    }
}

/// What a terminal tab does when the connection drops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnDrop {
    /// Show the Reconnect button.
    ShowReconnect,
    /// Reconnect on its own.
    Reconnect,
}

/// What a terminal tab does when the remote shell exits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnExit {
    /// Close the tab.
    CloseTab,
    /// Keep the tab (Enter reconnects).
    KeepTab,
}

/// A labelled command run from the terminal's quick actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAction {
    pub label: String,
    pub command: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "HostSettingsRecord", into = "HostSettingsRecord")]
pub struct HostSettings {
    pub credential: CredentialChoice,
    pub device_profile: Inheritable<DeviceProfile>,
    pub route: Inheritable<Route>,
    pub algorithms: Inheritable<AlgorithmPolicy>,
    pub keepalive_secs: Inheritable<u32>,
    pub scrollback: Inheritable<u32>,
    pub font_size: Inheritable<f32>,
    pub log_session: Inheritable<bool>,
    /// SSH sessions start inside tmux (attach or create). Added in 0.2.1;
    /// older records inherit.
    pub tmux: Inheritable<bool>,
    /// Offer the saved SSH password at sudo prompts (Enter fills it). Added
    /// in 0.2.3; older records inherit.
    pub sudo_autofill: Inheritable<bool>,
    /// Collect status and metrics for the Dashboard (SSH hosts sign in
    /// with the saved credential, never prompting). Added with the
    /// Dashboard; older records inherit, and the app default is on.
    pub metrics: Inheritable<bool>,
    /// Mounts and filesystem types that never raise a disk alert (#127):
    /// a path (`/rom`, also hides what is mounted under it) or a
    /// filesystem type (`squashfs`). Added with the Dashboard blocks;
    /// older records inherit, and the app default is none.
    pub ignore_mounts: Inheritable<Vec<String>>,
    /// Missed keepalive replies before the connection counts as dropped. Added with the host editor; older records inherit.
    pub keepalive_max_misses: Inheritable<u32>,
    /// Forward the SSH agent to the host. Added with the host editor; older records inherit.
    pub agent_forwarding: Inheritable<bool>,
    /// Sign in with the SSH agent before the credential. Added with the host editor; older records inherit.
    pub use_agent: Inheritable<bool>,
    /// Remember the commands typed in this host's terminal. Added with the host editor; older records inherit.
    pub command_history: Inheritable<bool>,
    /// What the tab does when the connection drops. Added with the host editor; older records inherit.
    pub on_drop: Inheritable<OnDrop>,
    /// What the tab does when the shell exits. Added with the host editor; older records inherit.
    pub on_exit: Inheritable<OnExit>,
    /// A snippet run when the session starts. Added with the host editor; older records inherit.
    pub startup_snippet: Inheritable<Option<SnippetId>>,
    /// Offer the saved password at `su` prompts. Added with the host editor; older records inherit.
    pub su_autofill: Inheritable<bool>,
    /// Seconds between status checks (30, 60, 300, 900 or 3600); `None` is off. The app default is 60 s, what the apps and the server always did. Added with the host editor; older records inherit.
    pub status_check_secs: Inheritable<Option<u32>>,
    /// The mount the Dashboard's DISK ring shows; `None` is the fullest. Added with the host editor; older records inherit.
    pub main_mount: Inheritable<Option<String>>,
    /// Raise alerts for stopped or unhealthy containers. Added with the host editor; older records inherit.
    pub container_alerts: Inheritable<bool>,
    /// Raise alerts for failed scheduled jobs. Added with the host editor; older records inherit.
    pub job_alerts: Inheritable<bool>,
    /// Environment variables sent with the session. Host-only. Older records have none.
    pub env: Vec<(String, String)>,
    /// Quick actions. Host-only. Older records have none.
    pub quick_actions: Vec<QuickAction>,
    /// Paths watched for the Dashboard. Host-only. Older records have none.
    pub watch_paths: Vec<String>,
    /// SSH port forwards, started with the host's terminal tab. Only a
    /// host's own list counts: folders and the workspace do not pass
    /// forwards down (two hosts would want the same ports). Added after 0.2.3;
    /// older records have none. Remote forwards are stored apart (see
    /// [`HostSettingsRecord`]).
    pub forwards: Vec<PortForward>,
    /// Start this host's forwards as tunnels (no terminal tab) when OpnTerm
    /// opens. Host-only like `forwards`; importing always turns it off, so
    /// a file never starts a tunnel. Added after 0.2.3; older records have
    /// it off.
    pub start_tunnels: bool,
    /// Reach the host through another saved SSH host ("Connect through",
    /// like ProxyJump). `Value(None)` is a direct connection. Folders can
    /// set it for the hosts inside them. Added after 0.2.3; older records
    /// inherit.
    pub jump_host: Inheritable<Option<HostId>>,
    /// Reach the host through a command run on this computer, whose input
    /// and output carry the connection (like OpenSSH's ProxyCommand; `%h`,
    /// `%p`, `%r` and `%%` are replaced). `Value(None)` is none. Used when
    /// the host is reached directly: a host that connects through a jump
    /// host ignores it, while the first jump host uses its own. A command
    /// only runs once it was approved on this computer. Added after 0.2.6;
    /// older records inherit.
    pub proxy_command: Inheritable<Option<String>>,
    /// Let the OpnTerm server connect to the host by itself (see
    /// [`ServerSessions`]). Folders pass it down. Importing a file always
    /// resets it to inherit, so a file never turns it on. Added with server
    /// sessions; older records inherit, and the app default is off.
    pub server_sessions: Inheritable<ServerSessions>,
    /// Reach the host through a WireGuard network of the workspace
    /// (`crate::network`). `Value(None)` is none. Folders pass it down.
    /// With a jump host it carries the connection to the first jump host;
    /// a proxy command or "Through server" leaves it unused. Added with
    /// WireGuard networks; older records inherit, and the app default is
    /// none.
    pub network: Inheritable<Option<NetworkId>>,
    /// Tags, notes, colour and icon, parent host, sudo password, features
    /// and further jump hosts (#103). Host-only, except that a folder's own
    /// look colours its row. Added in 0.5.0; older records have none.
    pub about: crate::about::HostAbout,
}

/// How [`HostSettings`] is stored and exported. Remote forwards live in a
/// key of their own: an older OpnTerm skips it, where a forward kind it does
/// not know in `forwards` would make the whole record unreadable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostSettingsRecord {
    pub credential: CredentialChoice,
    pub device_profile: Inheritable<DeviceProfile>,
    pub route: Inheritable<Route>,
    pub algorithms: Inheritable<AlgorithmPolicy>,
    pub keepalive_secs: Inheritable<u32>,
    pub scrollback: Inheritable<u32>,
    pub font_size: Inheritable<f32>,
    pub log_session: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub tmux: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub sudo_autofill: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub metrics: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub ignore_mounts: Inheritable<Vec<String>>,
    #[serde(default = "inherit")]
    pub keepalive_max_misses: Inheritable<u32>,
    #[serde(default = "inherit")]
    pub agent_forwarding: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub use_agent: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub command_history: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub on_drop: Inheritable<OnDrop>,
    #[serde(default = "inherit")]
    pub on_exit: Inheritable<OnExit>,
    #[serde(default = "inherit")]
    pub startup_snippet: Inheritable<Option<SnippetId>>,
    #[serde(default = "inherit")]
    pub su_autofill: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub status_check_secs: Inheritable<Option<u32>>,
    #[serde(default = "inherit")]
    pub main_mount: Inheritable<Option<String>>,
    #[serde(default = "inherit")]
    pub container_alerts: Inheritable<bool>,
    #[serde(default = "inherit")]
    pub job_alerts: Inheritable<bool>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    #[serde(default)]
    pub quick_actions: Vec<QuickAction>,
    #[serde(default)]
    pub watch_paths: Vec<String>,
    #[serde(default)]
    pub forwards: Vec<PortForward>,
    /// Always written (empty when there are none): a missing key only
    /// ever means an app version that does not know the field.
    #[serde(default)]
    pub remote_forwards: Vec<RemoteForwardRecord>,
    /// Forwards switched off, kept apart from `forwards`: an older client
    /// rewrites `forwards` without knowing the on/off switch, which would
    /// turn them back on (and start them). Under a key it does not know it
    /// leaves them alone, and never starts them. Always written.
    #[serde(default)]
    pub forwards_off: Vec<PortForward>,
    /// Remote forwards switched off (see `forwards_off`). Always written.
    #[serde(default)]
    pub remote_forwards_off: Vec<RemoteForwardRecord>,
    #[serde(default)]
    pub start_tunnels: bool,
    #[serde(default = "inherit")]
    pub jump_host: Inheritable<Option<HostId>>,
    #[serde(default = "inherit")]
    pub proxy_command: Inheritable<Option<String>>,
    #[serde(default = "inherit")]
    pub server_sessions: Inheritable<ServerSessions>,
    #[serde(default = "inherit")]
    pub network: Inheritable<Option<NetworkId>>,
    /// Always written, like `remote_forwards`.
    #[serde(default)]
    pub about: crate::about::HostAbout,
}

/// A remote forward as stored (`ssh -R server_port:host:port`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteForwardRecord {
    pub server_port: u16,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub allow_others: bool,
}

impl From<HostSettingsRecord> for HostSettings {
    fn from(r: HostSettingsRecord) -> Self {
        let remote = |off: bool| {
            move |f: RemoteForwardRecord| PortForward {
                allow_others: f.allow_others,
                enabled: !off,
                ..PortForward::remote(f.server_port, f.host, f.port)
            }
        };
        let mut forwards = r.forwards;
        forwards.extend(r.remote_forwards.into_iter().map(remote(false)));
        forwards.extend(r.forwards_off.into_iter().map(|f| PortForward {
            enabled: false,
            ..f
        }));
        forwards.extend(r.remote_forwards_off.into_iter().map(remote(true)));
        Self {
            credential: r.credential,
            device_profile: r.device_profile,
            route: r.route,
            algorithms: r.algorithms,
            keepalive_secs: r.keepalive_secs,
            scrollback: r.scrollback,
            font_size: r.font_size,
            log_session: r.log_session,
            tmux: r.tmux,
            sudo_autofill: r.sudo_autofill,
            metrics: r.metrics,
            ignore_mounts: r.ignore_mounts,
            keepalive_max_misses: r.keepalive_max_misses,
            agent_forwarding: r.agent_forwarding,
            use_agent: r.use_agent,
            command_history: r.command_history,
            on_drop: r.on_drop,
            on_exit: r.on_exit,
            startup_snippet: r.startup_snippet,
            su_autofill: r.su_autofill,
            status_check_secs: r.status_check_secs,
            main_mount: r.main_mount,
            container_alerts: r.container_alerts,
            job_alerts: r.job_alerts,
            env: r.env,
            quick_actions: r.quick_actions,
            watch_paths: r.watch_paths,
            forwards,
            start_tunnels: r.start_tunnels,
            jump_host: r.jump_host,
            proxy_command: r.proxy_command,
            server_sessions: r.server_sessions,
            network: r.network,
            about: r.about,
        }
    }
}

impl From<HostSettings> for HostSettingsRecord {
    fn from(s: HostSettings) -> Self {
        let mut forwards = Vec::new();
        let mut remote_forwards = Vec::new();
        let mut forwards_off = Vec::new();
        let mut remote_forwards_off = Vec::new();
        for f in s.forwards {
            let on = f.enabled;
            match f.kind {
                ForwardKind::Remote { host, port } => {
                    let r = RemoteForwardRecord {
                        server_port: f.listen_port,
                        host,
                        port,
                        allow_others: f.allow_others,
                    };
                    if on {
                        remote_forwards.push(r);
                    } else {
                        remote_forwards_off.push(r);
                    }
                }
                _ if on => forwards.push(f),
                _ => forwards_off.push(f),
            }
        }
        Self {
            credential: s.credential,
            device_profile: s.device_profile,
            route: s.route,
            algorithms: s.algorithms,
            keepalive_secs: s.keepalive_secs,
            scrollback: s.scrollback,
            font_size: s.font_size,
            log_session: s.log_session,
            tmux: s.tmux,
            sudo_autofill: s.sudo_autofill,
            metrics: s.metrics,
            ignore_mounts: s.ignore_mounts,
            keepalive_max_misses: s.keepalive_max_misses,
            agent_forwarding: s.agent_forwarding,
            use_agent: s.use_agent,
            command_history: s.command_history,
            on_drop: s.on_drop,
            on_exit: s.on_exit,
            startup_snippet: s.startup_snippet,
            su_autofill: s.su_autofill,
            status_check_secs: s.status_check_secs,
            main_mount: s.main_mount,
            container_alerts: s.container_alerts,
            job_alerts: s.job_alerts,
            env: s.env,
            quick_actions: s.quick_actions,
            watch_paths: s.watch_paths,
            forwards,
            remote_forwards,
            forwards_off,
            remote_forwards_off,
            start_tunnels: s.start_tunnels,
            jump_host: s.jump_host,
            proxy_command: s.proxy_command,
            server_sessions: s.server_sessions,
            network: s.network,
            about: s.about,
        }
    }
}

fn inherit<T>() -> Inheritable<T> {
    Inheritable::Inherit
}

impl Default for HostSettings {
    fn default() -> Self {
        Self {
            credential: CredentialChoice::Inherit,
            device_profile: Inheritable::Inherit,
            route: Inheritable::Inherit,
            algorithms: Inheritable::Inherit,
            keepalive_secs: Inheritable::Inherit,
            scrollback: Inheritable::Inherit,
            font_size: Inheritable::Inherit,
            log_session: Inheritable::Inherit,
            tmux: Inheritable::Inherit,
            sudo_autofill: Inheritable::Inherit,
            metrics: Inheritable::Inherit,
            ignore_mounts: Inheritable::Inherit,
            keepalive_max_misses: Inheritable::Inherit,
            agent_forwarding: Inheritable::Inherit,
            use_agent: Inheritable::Inherit,
            command_history: Inheritable::Inherit,
            on_drop: Inheritable::Inherit,
            on_exit: Inheritable::Inherit,
            startup_snippet: Inheritable::Inherit,
            su_autofill: Inheritable::Inherit,
            status_check_secs: Inheritable::Inherit,
            main_mount: Inheritable::Inherit,
            container_alerts: Inheritable::Inherit,
            job_alerts: Inheritable::Inherit,
            env: Vec::new(),
            quick_actions: Vec::new(),
            watch_paths: Vec::new(),
            forwards: Vec::new(),
            start_tunnels: false,
            jump_host: Inheritable::Inherit,
            proxy_command: Inheritable::Inherit,
            server_sessions: Inheritable::Inherit,
            network: Inheritable::Inherit,
            about: crate::about::HostAbout::default(),
        }
    }
}

impl HostSettings {
    /// Concrete application-level defaults (the bottom of the inheritance chain).
    pub fn app_defaults() -> Self {
        Self {
            // No stored credential: prompt at connect time. The workspace is a
            // nil placeholder because app defaults belong to no workspace.
            credential: CredentialChoice::Own(Box::new(Credential {
                notes: String::new(),
                id: CredentialId(uuid::Uuid::nil()),
                workspace: WorkspaceId(uuid::Uuid::nil()),
                name: "Ask every time".into(),
                username: String::new(),
                domain: None,
                kind: CredentialKind::AskEveryTime,
            })),
            device_profile: Inheritable::Value(DeviceProfile::Auto),
            route: Inheritable::Value(Route::Direct),
            algorithms: Inheritable::Value(AlgorithmPolicy::modern()),
            keepalive_secs: Inheritable::Value(30),
            scrollback: Inheritable::Value(10_000),
            font_size: Inheritable::Value(13.0),
            log_session: Inheritable::Value(false),
            tmux: Inheritable::Value(false),
            sudo_autofill: Inheritable::Value(false),
            metrics: Inheritable::Value(true),
            ignore_mounts: Inheritable::Value(Vec::new()),
            keepalive_max_misses: Inheritable::Value(3),
            agent_forwarding: Inheritable::Value(false),
            use_agent: Inheritable::Value(false),
            command_history: Inheritable::Value(true),
            on_drop: Inheritable::Value(OnDrop::ShowReconnect),
            on_exit: Inheritable::Value(OnExit::CloseTab),
            startup_snippet: Inheritable::Value(None),
            su_autofill: Inheritable::Value(false),
            status_check_secs: Inheritable::Value(Some(60)),
            main_mount: Inheritable::Value(None),
            container_alerts: Inheritable::Value(true),
            job_alerts: Inheritable::Value(false),
            env: Vec::new(),
            quick_actions: Vec::new(),
            watch_paths: Vec::new(),
            forwards: Vec::new(),
            start_tunnels: false,
            jump_host: Inheritable::Value(None),
            proxy_command: Inheritable::Value(None),
            server_sessions: Inheritable::Value(ServerSessions::Off),
            network: Inheritable::Value(None),
            about: crate::about::HostAbout::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortMode {
    Custom,
    Alphabetical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub workspace: WorkspaceId,
    pub parent: Option<FolderId>,
    pub name: String,
    pub sort_mode: SortMode,
    pub order_key: OrderKey,
    pub defaults: HostSettings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Host {
    pub id: HostId,
    pub workspace: WorkspaceId,
    pub folder: Option<FolderId>,
    pub name: String,
    pub protocol: Protocol,
    pub address: String,
    pub port: Option<u16>,
    pub order_key: OrderKey,
    pub settings: HostSettings,
}

impl Host {
    pub fn effective_port(&self) -> Option<u16> {
        self.port.or_else(|| self.protocol.default_port())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkspaceKind {
    Local,
    Server { url: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub kind: WorkspaceKind,
    pub defaults: HostSettings,
}

/// A saved command or block of commands sent to terminal tabs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub id: crate::ids::SnippetId,
    pub workspace: WorkspaceId,
    pub name: String,
    pub body: String,
    /// Shown only for tabs using this highlighting profile (`None`: all).
    #[serde(default)]
    pub profile: Option<String>,
    pub order_key: OrderKey,
    /// Only for these hosts (#103): offered in their terminals and listed in
    /// their host editor. Empty: every host.
    #[serde(default)]
    pub hosts: Vec<HostId>,
    /// "Save output by default" (#17): its main action sends it and saves
    /// what it prints to a file. Always written, so unticking it is not
    /// undone by the unknown-field overlay.
    #[serde(default)]
    pub save_output: bool,
    /// The folder it is listed in (#109); empty: none. Always written, so
    /// taking it out of a folder is not undone by the unknown-field
    /// overlay.
    #[serde(default)]
    pub folder: String,
}

impl Snippet {
    /// Offered in a terminal of host `host` (`None`: not a saved host, e.g.
    /// the local shell or a quick connection: only snippets for every host).
    pub fn fits_host(&self, host: Option<HostId>) -> bool {
        self.hosts.is_empty() || host.is_some_and(|h| self.hosts.contains(&h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_forwards_are_stored_apart() {
        let s = HostSettings {
            forwards: vec![
                PortForward::local(5433, "db", 5432),
                PortForward {
                    allow_others: true,
                    ..PortForward::remote(8080, "localhost", 3000)
                },
                PortForward::socks(1080),
            ],
            ..HostSettings::default()
        };
        let json = serde_json::to_value(&s).unwrap();
        // What an older OpnTerm reads: only the kinds it knows.
        assert_eq!(
            json["forwards"],
            serde_json::json!([
                {"kind": {"Local": {"host": "db", "port": 5432}}, "local_port": 5433, "allow_others": false},
                {"kind": "Socks", "local_port": 1080, "allow_others": false},
            ])
        );
        assert_eq!(
            json["remote_forwards"],
            serde_json::json!([
                {"server_port": 8080, "host": "localhost", "port": 3000, "allow_others": true},
            ])
        );
        let back: HostSettings = serde_json::from_value(json).unwrap();
        // Remote forwards come back after the others.
        assert_eq!(back.forwards[0], s.forwards[0]);
        assert_eq!(back.forwards[1], s.forwards[2]);
        assert_eq!(back.forwards[2], s.forwards[1]);
    }

    #[test]
    fn forwards_that_are_off_are_stored_under_keys_older_clients_skip() {
        let s = HostSettings {
            forwards: vec![
                PortForward::socks(1080),
                PortForward {
                    enabled: false,
                    ..PortForward::socks(1081)
                },
                PortForward {
                    enabled: false,
                    ..PortForward::remote(8080, "localhost", 3000)
                },
                PortForward::remote(8081, "localhost", 3001),
            ],
            ..HostSettings::default()
        };
        let json = serde_json::to_value(&s).unwrap();
        // What an older OpnTerm starts: only the forwards that are on, and
        // nothing in the arrays says "off".
        assert_eq!(
            json["forwards"],
            serde_json::json!([{"kind": "Socks", "local_port": 1080, "allow_others": false}])
        );
        assert_eq!(json["remote_forwards"].as_array().unwrap().len(), 1);
        assert_eq!(json["forwards_off"][0]["local_port"], 1081);
        assert_eq!(json["remote_forwards_off"][0]["server_port"], 8080);
        assert!(!json.to_string().contains("enabled"));
        let back: HostSettings = serde_json::from_value(json).unwrap();
        assert_eq!(back.forwards.len(), 4);
        let mut off: Vec<u16> = back
            .forwards
            .iter()
            .filter(|f| !f.enabled)
            .map(|f| f.listen_port)
            .collect();
        off.sort();
        assert_eq!(off, vec![1081, 8080]);
        assert_eq!(PortForward::active(&back.forwards).len(), 2);
    }

    #[test]
    fn an_old_record_reads_with_nothing_off() {
        let mut json = serde_json::to_value(HostSettings {
            forwards: vec![PortForward::socks(1080)],
            ..HostSettings::default()
        })
        .unwrap();
        let obj = json.as_object_mut().unwrap();
        obj.remove("forwards_off");
        obj.remove("remote_forwards_off");
        let s: HostSettings = serde_json::from_value(json).unwrap();
        assert!(s.forwards.iter().all(|f| f.enabled));
    }

    #[test]
    fn a_forward_off_is_never_started() {
        let s = HostSettings {
            forwards: vec![PortForward {
                enabled: false,
                ..PortForward::socks(1081)
            }],
            ..HostSettings::default()
        };
        let back: HostSettings = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        assert!(PortForward::active(&back.forwards).is_empty());
    }

    #[test]
    fn records_without_new_keys_still_load() {
        let mut json = serde_json::to_value(HostSettings::default()).unwrap();
        let obj = json.as_object_mut().unwrap();
        // Every field is written, empty or not.
        assert_eq!(obj["remote_forwards"], serde_json::json!([]));
        for key in [
            "network",
            "proxy_command",
            "jump_host",
            "forwards",
            "remote_forwards",
            "forwards_off",
            "remote_forwards_off",
            "start_tunnels",
        ] {
            obj.remove(key);
        }
        let s: HostSettings = serde_json::from_value(json).unwrap();
        assert_eq!(s, HostSettings::default());
    }
}
