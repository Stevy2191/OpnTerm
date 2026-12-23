// SPDX-License-Identifier: GPL-3.0-or-later
//! The host editor's shared model: its seven sections, their rows (label,
//! help and the inherited setting each edits), the "from ..." text of an
//! inherited value, search, and the one-line summary the phone shows per
//! section. The desktop, web and phone editors all draw from this, so the
//! copy and the order stay the same on every client.

use crate::inherit::{EffectiveSettings, InheritField, ResolvedCredential, Source};
use crate::model::{CredentialKind, Folder, Host, OnDrop, Protocol};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Connection,
    Look,
    Terminal,
    Monitoring,
    Forwarding,
    Routing,
    Security,
}

impl Section {
    pub const ALL: [Section; 7] = [
        Section::Connection,
        Section::Look,
        Section::Terminal,
        Section::Monitoring,
        Section::Forwarding,
        Section::Routing,
        Section::Security,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Section::Connection => "Connection",
            Section::Look => "Look & features",
            Section::Terminal => "Terminal",
            Section::Monitoring => "Monitoring",
            Section::Forwarding => "Forwarding",
            Section::Routing => "Routing",
            Section::Security => "Security",
        }
    }
}

/// Shown next to the Agent forwarding toggle on a device with no SSH agent
/// of its own (the phone, the web client): the toggle stays, and says this.
pub const AGENT_FORWARDING_NEEDS_AGENT: &str = "Needs an SSH agent on this device";

/// Shown next to Fill sudo and Fill su in the browser: its terminal types no
/// passwords, so the switches only count in the apps.
pub const FILL_NEEDS_THE_APPS: &str =
    "Used by the apps. The browser's terminal does not fill passwords.";

/// What the editors say when a search matches no setting.
pub fn no_settings_match(term: &str) -> String {
    format!("No settings match \u{201c}{}\u{201d}.", term.trim())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowId {
    Protocol,
    NameFolder,
    Address,
    SignInAs,
    UseAgent,
    SudoPassword,
    DeviceType,
    Keepalive,
    KeepaliveMaxMisses,
    SerialDevice,
    SerialLine,
    SerialAutoOpen,
    AgentForwarding,
    Environment,
    Features,
    ColourIcon,
    Tags,
    ListedUnder,
    FilesOpenIn,
    TerminalTheme,
    Notes,
    Scrollback,
    FontSize,
    Tmux,
    LogSession,
    CommandHistory,
    OnDrop,
    OnExit,
    StartupSnippet,
    FillSudo,
    FillSu,
    QuickActions,
    Metrics,
    StatusChecks,
    MainDisk,
    IgnoreMounts,
    WatchPaths,
    ContainerAlerts,
    JobAlerts,
    PortForwards,
    AgentForwardingMirror,
    OpenSshFrom,
    JumpHosts,
    Network,
    ProxyCommand,
    HostKey,
    LegacyAlgorithms,
    AlgorithmLists,
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub id: RowId,
    pub section: Section,
    pub label: &'static str,
    pub help: &'static str,
    /// The inherited setting the row edits; `None` for host-only rows
    /// (name, address, forwards, host key ...) and rows that repeat another.
    pub field: Option<InheritField>,
}

static ROWS: &[Row] = &[
    Row {
        id: RowId::Protocol,
        section: Section::Connection,
        label: "Protocol",
        help: "RDP and VNC come later. Serial opens in the desktop app.",
        field: None,
    },
    Row {
        id: RowId::NameFolder,
        section: Section::Connection,
        label: "Name & folder",
        help: "",
        field: None,
    },
    Row {
        id: RowId::Address,
        section: Section::Connection,
        label: "Address",
        help: "",
        field: None,
    },
    Row {
        id: RowId::SerialDevice,
        section: Section::Connection,
        label: "Serial port",
        help: "An adapter picked here is found again under any port name.",
        field: None,
    },
    Row {
        id: RowId::SerialLine,
        section: Section::Connection,
        label: "Serial line",
        help: "Most switches use 9600, 8 data bits, no parity, 1 stop bit.",
        field: Some(InheritField::SerialLine),
    },
    Row {
        id: RowId::SerialAutoOpen,
        section: Section::Connection,
        label: "Open by itself",
        help: "Opens this console when its adapter is plugged in.",
        field: None,
    },
    Row {
        id: RowId::SignInAs,
        section: Section::Connection,
        label: "Sign in as",
        help: "Folder, saved credential, just this host, or your SSH agent.",
        field: Some(InheritField::Credential),
    },
    Row {
        id: RowId::UseAgent,
        section: Section::Connection,
        label: "Try the SSH agent first",
        help: "Sign in with your SSH agent before the saved credential.",
        field: Some(InheritField::UseAgent),
    },
    Row {
        id: RowId::SudoPassword,
        section: Section::Connection,
        label: "Sudo password",
        help: "Offered when sudo asks. Enter fills it, Esc lets you type.",
        field: Some(InheritField::SudoAutofill),
    },
    Row {
        id: RowId::DeviceType,
        section: Section::Connection,
        label: "Device type",
        help: "Picks the highlighting rules.",
        field: Some(InheritField::DeviceProfile),
    },
    Row {
        id: RowId::Keepalive,
        section: Section::Connection,
        label: "Keepalive",
        help: "Keeps idle sessions alive through firewalls.",
        field: Some(InheritField::Keepalive),
    },
    Row {
        id: RowId::KeepaliveMaxMisses,
        section: Section::Connection,
        label: "Give up after",
        help: "Missed keepalive replies before the connection counts as dropped.",
        field: Some(InheritField::KeepaliveMaxMisses),
    },
    Row {
        id: RowId::AgentForwarding,
        section: Section::Connection,
        label: "Agent forwarding",
        help: "Lets this host use your local SSH agent to hop onward.",
        field: Some(InheritField::AgentForwarding),
    },
    Row {
        id: RowId::Environment,
        section: Section::Connection,
        label: "Environment",
        help: "Sent when the session starts. Sessions the server runs for this host do not get them yet.",
        field: None,
    },
    Row {
        id: RowId::Features,
        section: Section::Look,
        label: "Buttons on its card",
        help: "Lit ones show on the host card. Automatic follows what the host offers.",
        field: None,
    },
    Row {
        id: RowId::ColourIcon,
        section: Section::Look,
        label: "Colour & icon",
        help: "",
        field: None,
    },
    Row {
        id: RowId::Tags,
        section: Section::Look,
        label: "Tags",
        help: "",
        field: None,
    },
    Row {
        id: RowId::ListedUnder,
        section: Section::Look,
        label: "Listed under",
        help: "Put it under a host, e.g. VMs under their hypervisor.",
        field: None,
    },
    Row {
        id: RowId::FilesOpenIn,
        section: Section::Look,
        label: "Files open in",
        help: "",
        field: None,
    },
    Row {
        id: RowId::TerminalTheme,
        section: Section::Look,
        label: "Terminal theme",
        help: "For example, red for production.",
        field: None,
    },
    Row {
        id: RowId::Notes,
        section: Section::Look,
        label: "Notes",
        help: "",
        field: None,
    },
    Row {
        id: RowId::Scrollback,
        section: Section::Terminal,
        label: "Scrollback",
        help: "How many lines the terminal keeps.",
        field: Some(InheritField::Scrollback),
    },
    Row {
        id: RowId::FontSize,
        section: Section::Terminal,
        label: "Font size",
        help: "Skin default unless set.",
        field: Some(InheritField::FontSize),
    },
    Row {
        id: RowId::Tmux,
        section: Section::Terminal,
        label: "Start in tmux",
        help: "Attach to or create a tmux session when it connects.",
        field: Some(InheritField::Tmux),
    },
    Row {
        id: RowId::LogSession,
        section: Section::Terminal,
        label: "Session logging",
        help: "Plain text in ~/OpnTerm Logs.",
        field: Some(InheritField::LogSession),
    },
    Row {
        id: RowId::CommandHistory,
        section: Section::Terminal,
        label: "Command history",
        help: "Remember commands typed here for search and autocomplete.",
        field: Some(InheritField::CommandHistory),
    },
    Row {
        id: RowId::OnDrop,
        section: Section::Terminal,
        label: "When the connection drops",
        help: "Keeps the scrollback either way. Show Reconnect or Reconnect on its own.",
        field: Some(InheritField::OnDrop),
    },
    Row {
        id: RowId::OnExit,
        section: Section::Terminal,
        label: "When the shell exits",
        help: "Close the tab, or Keep the tab (Enter reconnects).",
        field: Some(InheritField::OnExit),
    },
    Row {
        id: RowId::StartupSnippet,
        section: Section::Terminal,
        label: "Startup snippet",
        help: "Runs once when the tab connects. {HOST}, {HOSTNAME} and {USER} are filled in.",
        field: Some(InheritField::StartupSnippet),
    },
    Row {
        id: RowId::FillSudo,
        section: Section::Terminal,
        label: "Fill sudo",
        help: "Same switch as on Connection. Enter fills it, Esc lets you type.",
        field: None,
    },
    Row {
        id: RowId::FillSu,
        section: Section::Terminal,
        label: "Fill su",
        help: "Offered when su asks, with this host\u{2019}s sudo password (or the login one). Enter fills it, Esc lets you type.",
        field: Some(InheritField::SuAutofill),
    },
    Row {
        id: RowId::QuickActions,
        section: Section::Terminal,
        label: "Quick actions",
        help: "One-click buttons in this host's terminal and on its card.",
        field: None,
    },
    Row {
        id: RowId::Metrics,
        section: Section::Monitoring,
        label: "Collect metrics",
        help: "Off: only checks up or down.",
        field: Some(InheritField::Metrics),
    },
    Row {
        id: RowId::StatusChecks,
        section: Section::Monitoring,
        label: "Status checks",
        help: "Turn off, or slow down, for hosts running Fail2Ban so probes don't get you banned.",
        field: Some(InheritField::StatusCheckSecs),
    },
    Row {
        id: RowId::MainDisk,
        section: Section::Monitoring,
        label: "Main disk",
        help: "The disk the Dashboard card shows first.",
        field: Some(InheritField::MainMount),
    },
    Row {
        id: RowId::IgnoreMounts,
        section: Section::Monitoring,
        label: "Ignore mounts",
        help: "Hidden from disk usage and never alert. Mount paths, like /rom. Disk types aren't matched yet.",
        field: Some(InheritField::IgnoreMounts),
    },
    Row {
        id: RowId::WatchPaths,
        section: Section::Monitoring,
        label: "Also watch paths",
        help: "Paths that aren't their own mount, such as bind mounts.",
        field: None,
    },
    Row {
        id: RowId::ContainerAlerts,
        section: Section::Monitoring,
        label: "Container alerts",
        help: "Alert when a container turns unhealthy, keeps restarting or exits with an error.",
        field: Some(InheritField::ContainerAlerts),
    },
    Row {
        id: RowId::JobAlerts,
        section: Section::Monitoring,
        label: "Scheduled job alerts",
        help: "Alert when a cron job or systemd timer fails or misses its run.",
        field: Some(InheritField::JobAlerts),
    },
    Row {
        id: RowId::PortForwards,
        section: Section::Forwarding,
        label: "Port forwards",
        help: "Open when you connect. Turn one off to keep it without starting it.",
        field: None,
    },
    Row {
        id: RowId::AgentForwardingMirror,
        section: Section::Forwarding,
        label: "Agent forwarding",
        help: "Same switch as on Connection.",
        field: None,
    },
    Row {
        id: RowId::OpenSshFrom,
        section: Section::Routing,
        label: "Connect from",
        help: "Automatic uses this device when it can reach the host, otherwise your OpnTerm server.",
        field: Some(InheritField::Route),
    },
    Row {
        id: RowId::JumpHosts,
        section: Section::Routing,
        label: "Jump hosts",
        help: "Connect through these hosts in order.",
        field: Some(InheritField::JumpHost),
    },
    Row {
        id: RowId::Network,
        section: Section::Routing,
        label: "Network",
        help: "Bring this tunnel up before connecting.",
        field: Some(InheritField::Network),
    },
    Row {
        id: RowId::ProxyCommand,
        section: Section::Routing,
        label: "Proxy command",
        help: "Advanced. Overrides jump hosts.",
        field: Some(InheritField::ProxyCommand),
    },
    Row {
        id: RowId::HostKey,
        section: Section::Security,
        label: "Host key",
        help: "You're warned if it ever changes.",
        field: None,
    },
    Row {
        id: RowId::LegacyAlgorithms,
        section: Section::Security,
        label: "Legacy algorithms",
        help: "Only for old switches and appliances that can't be upgraded. Insecure.",
        field: Some(InheritField::Algorithms),
    },
    Row {
        id: RowId::AlgorithmLists,
        section: Section::Security,
        label: "Algorithms",
        help: "Usually left alone. Use defaults, or Override for this host.",
        field: None,
    },
];

/// Every row of every section, in the order the editor shows them.
pub fn rows() -> &'static [Row] {
    ROWS
}

/// Whether `id` means something for a host with `protocol`: a serial
/// console has a device and a line in place of an address, a sign-in and
/// everything that needs a network or SSH.
pub fn row_applies(id: RowId, protocol: Protocol) -> bool {
    use RowId as R;
    let serial_only = matches!(id, R::SerialDevice | R::SerialLine | R::SerialAutoOpen);
    let ssh_only = matches!(
        id,
        R::SudoPassword
            | R::UseAgent
            | R::Keepalive
            | R::KeepaliveMaxMisses
            | R::AgentForwarding
            | R::AgentForwardingMirror
            | R::Environment
            | R::LegacyAlgorithms
    );
    match protocol {
        Protocol::Ssh => !serial_only,
        Protocol::Serial => {
            serial_only
                || matches!(
                    id,
                    R::Protocol
                        | R::NameFolder
                        | R::DeviceType
                        | R::ColourIcon
                        | R::Tags
                        | R::TerminalTheme
                        | R::Notes
                        | R::Scrollback
                        | R::FontSize
                        | R::LogSession
                        | R::CommandHistory
                        | R::OnDrop
                        | R::StartupSnippet
                        | R::QuickActions
                )
        }
        _ => !serial_only && !ssh_only,
    }
}

/// The sections that have a row for `protocol`.
pub fn sections_for(protocol: Protocol) -> Vec<Section> {
    Section::ALL
        .into_iter()
        .filter(|s| section_rows(*s).any(|r| row_applies(r.id, protocol)))
        .collect()
}

/// The rows of one section, in order.
pub fn section_rows(section: Section) -> impl Iterator<Item = &'static Row> {
    ROWS.iter().filter(move |r| r.section == section)
}

/// "from <folder name>", "from Host defaults" or "from app default".
/// A value the host sets itself says "set on this host".
pub fn from_text(source: &Source, folders: &[Folder]) -> String {
    match source {
        Source::Host => "set on this host".into(),
        Source::Folder(id) => match folders.iter().find(|f| f.id == *id) {
            Some(f) => format!("from {}", f.name),
            None => "from folder".into(),
        },
        Source::Workspace => "from Host defaults".into(),
        Source::App => "from app default".into(),
    }
}

/// The rows whose label or help contains `term`, case-insensitively. An
/// empty (or blank) term gives every row.
pub fn search(term: &str) -> Vec<RowId> {
    let t = term.trim().to_lowercase();
    ROWS.iter()
        .filter(|r| {
            t.is_empty()
                || r.label.to_lowercase().contains(&t)
                || r.help.to_lowercase().contains(&t)
        })
        .map(|r| r.id)
        .collect()
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn credential_text(c: &ResolvedCredential) -> String {
    match c {
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => match &c.kind {
            CredentialKind::VaultKey { .. } => format!("key '{}'", c.name),
            CredentialKind::VaultPassword { .. } => "password".into(),
            CredentialKind::Agent { .. } => "SSH agent".into(),
            CredentialKind::AskEveryTime => "asks each time".into(),
        },
        ResolvedCredential::AskEveryTime => "asks each time".into(),
        ResolvedCredential::MissingSaved(_) => "credential missing".into(),
    }
}

fn protocol_text(p: crate::model::Protocol) -> &'static str {
    use crate::model::Protocol::*;
    match p {
        Ssh => "SSH",
        Telnet => "Telnet",
        Serial => "Serial",
        Rdp => "RDP",
        Vnc => "VNC",
    }
}

/// One line saying what is set in `section`, for the phone's section list,
/// for example "SSH · admin@10.0.4.21 · key 'lab'" or "Metrics on ·
/// ignores /rom". `eff` is `host` resolved (see `inherit::resolve`).
pub fn section_summary(section: Section, host: &Host, eff: &EffectiveSettings) -> String {
    let s = &host.settings;
    match section {
        Section::Connection => {
            let user = match &eff.credential.value {
                ResolvedCredential::Saved(c) | ResolvedCredential::Own(c)
                    if !c.username.is_empty() =>
                {
                    format!("{}@", c.username)
                }
                _ => String::new(),
            };
            let port = host.port.map(|p| format!(":{p}")).unwrap_or_default();
            format!(
                "{} · {user}{}{port} · {}",
                protocol_text(host.protocol),
                host.address,
                credential_text(&eff.credential.value)
            )
        }
        Section::Look => {
            let tags = &s.about.tags;
            if tags.is_empty() {
                "No tags".into()
            } else {
                format!("{}: {}", plural(tags.len(), "tag", "tags"), tags.join(", "))
            }
        }
        Section::Terminal => {
            let drop = match eff.on_drop.value {
                OnDrop::ShowReconnect => "shows Reconnect",
                OnDrop::Reconnect => "reconnects on its own",
            };
            format!(
                "{} lines · {drop} · tmux {}",
                eff.scrollback.value,
                on_off(eff.tmux.value)
            )
        }
        Section::Monitoring => {
            let mut out = format!("Metrics {}", on_off(eff.metrics.value));
            if !eff.ignore_mounts.value.is_empty() {
                out.push_str(&format!(
                    " · ignores {}",
                    eff.ignore_mounts.value.join(", ")
                ));
            }
            out
        }
        Section::Forwarding => {
            let n = s.forwards.len();
            let fwd = if n == 0 {
                "No forwards".to_string()
            } else {
                plural(n, "forward", "forwards")
            };
            format!(
                "{fwd} · agent forwarding {}",
                on_off(eff.agent_forwarding.value)
            )
        }
        Section::Routing => {
            let mut parts = vec![
                match eff.route.value {
                    crate::model::Route::Direct => "Direct",
                    crate::model::Route::ViaServer => "Through a server",
                }
                .to_string(),
            ];
            let hops = usize::from(eff.jump_host.value.is_some()) + s.about.then_through.len();
            if hops > 0 {
                parts.push(plural(hops, "jump host", "jump hosts"));
            }
            if eff.network.value.is_some() {
                parts.push("WireGuard".into());
            }
            if eff.proxy_command.value.is_some() {
                parts.push("proxy command".into());
            }
            parts.join(" · ")
        }
        Section::Security => {
            let legacy = if eff.algorithms.value.legacy_enabled {
                "Legacy algorithms on (insecure)"
            } else {
                "Legacy algorithms off"
            };
            legacy.into()
        }
    }
}
