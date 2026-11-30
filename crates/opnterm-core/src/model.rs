// SPDX-License-Identifier: GPL-3.0-or-later
use crate::algorithms::AlgorithmPolicy;
use crate::forward::PortForward;
use crate::ids::{CredentialId, FolderId, HostId, WorkspaceId};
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    #[serde(default = "inherit")]
    pub tmux: Inheritable<bool>,
    /// Offer the saved SSH password at sudo prompts (Enter fills it). Added
    /// in 0.2.3; older records inherit.
    #[serde(default = "inherit")]
    pub sudo_autofill: Inheritable<bool>,
    /// SSH port forwards, started with the host's terminal tab. Only a
    /// host's own list counts: folders and the workspace do not pass
    /// forwards down (two hosts would want the same ports). Added after 0.2.3;
    /// older records have none.
    #[serde(default)]
    pub forwards: Vec<PortForward>,
    /// Start this host's forwards as tunnels (no terminal tab) when OpnTerm
    /// opens. Host-only like `forwards`; importing always turns it off, so
    /// a file never starts a tunnel. Added after 0.2.3; older records have
    /// it off.
    #[serde(default)]
    pub start_tunnels: bool,
    /// Reach the host through another saved SSH host ("Connect through",
    /// like ProxyJump). `Value(None)` is a direct connection. Folders can
    /// set it for the hosts inside them. Added after 0.2.3; older records
    /// inherit.
    #[serde(default = "inherit")]
    pub jump_host: Inheritable<Option<HostId>>,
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
            forwards: Vec::new(),
            start_tunnels: false,
            jump_host: Inheritable::Inherit,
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
            forwards: Vec::new(),
            start_tunnels: false,
            jump_host: Inheritable::Value(None),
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
}
