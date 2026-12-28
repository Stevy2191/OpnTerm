// SPDX-License-Identifier: GPL-3.0-or-later
//! The one editor of hosts, folders and Host defaults: its sections, their
//! rows (label, help and the inherited setting each edits), which rows each
//! of them has ([`applies`]), where an inherited value comes from, search, and the one-line summary the phone shows per
//! section. The desktop, web and phone editors all draw from this, so the
//! copy and the order stay the same on every client.

use crate::inherit::{EffectiveSettings, InheritField, ResolvedCredential, Source};
use crate::model::{CredentialKind, Folder, Host, OnDrop, Protocol, WinRmLink};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Basics,
    Look,
    Terminal,
    Connection,
    Forwarding,
    Monitoring,
    Security,
}

impl Section {
    pub const ALL: [Section; 7] = [
        Section::Basics,
        Section::Look,
        Section::Terminal,
        Section::Connection,
        Section::Forwarding,
        Section::Monitoring,
        Section::Security,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Section::Basics => "Basics",
            Section::Look => "Look & features",
            Section::Terminal => "Terminal",
            Section::Connection => "Connection",
            Section::Forwarding => "Forwarding",
            Section::Monitoring => "Monitoring",
            Section::Security => "Security",
        }
    }
}

/// The heading over every section after Basics.
pub const MORE_SETTINGS: &str = "More settings";

/// What an editor edits. All of them show the same rows in the same order;
/// one that makes no sense for it is left out ([`applies`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Host,
    Folder,
    /// The workspace's Host defaults.
    Defaults,
    /// Several hosts at once: only what is changed is saved, to all of them.
    Many,
}

impl Target {
    /// Beside a value set here and not inherited.
    pub fn own_text(self) -> &'static str {
        match self {
            Target::Host => "Set on this host",
            Target::Folder => "Set on this folder",
            Target::Defaults => "Set in Host defaults",
            Target::Many => "Will be changed",
        }
    }
}

/// Whether an editor of `target` has the row `id`.
pub fn applies(target: Target, id: RowId) -> bool {
    use RowId::*;
    match target {
        Target::Host => true,
        // What a folder passes down, and its own name, place and look.
        Target::Folder => {
            row(id).field.is_some() || matches!(id, NameFolder | ColourIcon | AlgorithmLists)
        }
        Target::Defaults => row(id).field.is_some() || id == AlgorithmLists,
        Target::Many => {
            row(id).field.is_some()
                || matches!(
                    id,
                    ColourIcon | Tags | FilesOpenIn | TerminalTheme | AlgorithmLists
                )
        }
    }
}

/// Whether the row `id` is for SSH hosts alone.
pub fn ssh_only(id: RowId) -> bool {
    use RowId::*;
    matches!(
        id,
        FillSu
            | UseAgent
            | Keepalive
            | KeepaliveMaxMisses
            | AgentForwarding
            | Environment
            | LegacyAlgorithms
            | AlgorithmLists
    )
}

/// Whether the row `id` is for serial consoles alone. Their port is on the
/// computer the desktop app runs on, so the web page and the phone leave
/// these rows out.
pub fn serial_only(id: RowId) -> bool {
    matches!(
        id,
        RowId::SerialDevice | RowId::SerialLine | RowId::SerialAutoOpen
    )
}

/// Whether the row `id` is for PowerShell hosts alone.
pub fn winrm_only(id: RowId) -> bool {
    id == RowId::WinRmLink
}

/// Whether `id` means something for a host with `protocol`: a serial
/// console has a port and a line in place of an address, a sign-in and
/// everything that needs a network or SSH; a PowerShell host has nothing
/// that needs a shell of Unix.
pub fn row_applies(id: RowId, protocol: Protocol) -> bool {
    use RowId as R;
    match protocol {
        Protocol::Ssh => !serial_only(id) && !winrm_only(id),
        Protocol::Unknown => false,
        Protocol::WinRm => {
            winrm_only(id)
                || matches!(
                    id,
                    R::Protocol
                        | R::NameFolder
                        | R::Address
                        | R::SignInAs
                        | R::JumpHosts
                        | R::ColourIcon
                        | R::Tags
                        | R::ListedUnder
                        | R::TerminalTheme
                        | R::Notes
                        | R::DeviceType
                        | R::Scrollback
                        | R::FontSize
                        | R::StartupSnippet
                        | R::QuickActions
                        | R::CommandHistory
                        | R::LogSession
                        | R::OnDrop
                        | R::OnExit
                        | R::Network
                        // Not used, but one for the folder's SSH hosts has
                        // to be turned off here.
                        | R::ProxyCommand
                        | R::StatusChecks
                        | R::HostKey
                )
        }
        Protocol::Serial => {
            serial_only(id)
                || matches!(
                    id,
                    R::Protocol
                        | R::NameFolder
                        | R::ColourIcon
                        | R::Tags
                        | R::TerminalTheme
                        | R::Notes
                        | R::DeviceType
                        | R::Scrollback
                        | R::FontSize
                        | R::StartupSnippet
                        | R::QuickActions
                        | R::CommandHistory
                        | R::LogSession
                        | R::OnDrop
                )
        }
        _ => !serial_only(id) && !winrm_only(id) && !ssh_only(id),
    }
}

/// Whether an editor of `target` shows the row `id`; `protocol` is the
/// host's. A folder, Host defaults and several hosts are for every kind.
pub fn shows(target: Target, protocol: Protocol, id: RowId) -> bool {
    applies(target, id) && (target != Target::Host || row_applies(id, protocol))
}

/// The sections with a row for `target`, in order.
pub fn sections(target: Target) -> Vec<Section> {
    Section::ALL
        .into_iter()
        .filter(|s| section_rows(*s).any(|r| applies(target, r.id)))
        .collect()
}

/// [`sections`] of an editor of `target` for a host with `protocol`.
pub fn sections_for(target: Target, protocol: Protocol) -> Vec<Section> {
    Section::ALL
        .into_iter()
        .filter(|s| section_rows(*s).any(|r| shows(target, protocol, r.id)))
        .collect()
}

/// Shown next to the Agent forwarding toggle on a device with no SSH agent
/// of its own (the phone, the web client): the toggle stays, and says this.
pub const AGENT_FORWARDING_NEEDS_AGENT: &str = "Needs an SSH agent on this device";

/// Shown next to su in the browser: its terminal offers the sudo password,
/// but none for su, so that switch only counts in the apps.
pub const FILL_NEEDS_THE_APPS: &str =
    "Used by the desktop and phone apps. The browser does not offer one for su.";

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
    SudoPassword,
    JumpHosts,
    WinRmLink,
    SerialDevice,
    SerialLine,
    SerialAutoOpen,
    Features,
    ColourIcon,
    Tags,
    ListedUnder,
    FilesOpenIn,
    TerminalTheme,
    Notes,
    DeviceType,
    SaveConfigsTo,
    Scrollback,
    FontSize,
    Tmux,
    StartupSnippet,
    QuickActions,
    CommandHistory,
    LogSession,
    OnDrop,
    OnExit,
    FillSu,
    UseAgent,
    Keepalive,
    KeepaliveMaxMisses,
    Environment,
    Network,
    ProxyCommand,
    PortForwards,
    AgentForwarding,
    Metrics,
    StatusChecks,
    MainDisk,
    IgnoreMounts,
    WatchPaths,
    ContainerAlerts,
    JobAlerts,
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
        section: Section::Basics,
        label: "Protocol",
        help: "RDP and VNC come later. Serial opens in the desktop app.",
        field: None,
    },
    Row {
        id: RowId::NameFolder,
        section: Section::Basics,
        label: "Name & folder",
        help: "",
        field: None,
    },
    Row {
        id: RowId::Address,
        section: Section::Basics,
        label: "Address",
        help: "",
        field: None,
    },
    Row {
        id: RowId::SignInAs,
        section: Section::Basics,
        label: "Sign in as",
        help: "Which username and password, or key, to use.",
        field: Some(InheritField::Credential),
    },
    Row {
        id: RowId::SudoPassword,
        section: Section::Basics,
        label: "Sudo password",
        help: "Offered when sudo asks: Enter fills it in, Esc lets you type. On a switch, its enable password.",
        field: Some(InheritField::SudoAutofill),
    },
    Row {
        id: RowId::JumpHosts,
        section: Section::Basics,
        label: "Jump host",
        help: "Connect through another host first. Add more to go through several, in order.",
        field: Some(InheritField::JumpHost),
    },
    Row {
        id: RowId::WinRmLink,
        section: Section::Basics,
        label: "Connection",
        help: "HTTPS proves which machine answers, by its certificate.",
        field: None,
    },
    Row {
        id: RowId::SerialDevice,
        section: Section::Basics,
        label: "Serial port",
        help: "An adapter picked here is found again under any port name.",
        field: None,
    },
    Row {
        id: RowId::SerialLine,
        section: Section::Basics,
        label: "Serial line",
        help: "For serial consoles. Most switches use 9600, 8 data bits, no parity, 1 stop bit.",
        field: Some(InheritField::SerialLine),
    },
    Row {
        id: RowId::SerialAutoOpen,
        section: Section::Basics,
        label: "Open by itself",
        help: "Opens this console when its adapter is plugged in.",
        field: None,
    },
    Row {
        id: RowId::Features,
        section: Section::Look,
        label: "Buttons on its card",
        help: "Automatic shows what the host offers.",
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
        help: "Show it under another host, such as a VM under its hypervisor.",
        field: None,
    },
    Row {
        id: RowId::FilesOpenIn,
        section: Section::Look,
        label: "Files open in",
        help: "The folder Files starts in.",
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
        id: RowId::DeviceType,
        section: Section::Terminal,
        label: "Device type",
        help: "Decides how the output is coloured, and how a switch's config is read.",
        field: Some(InheritField::DeviceProfile),
    },
    Row {
        id: RowId::SaveConfigsTo,
        section: Section::Terminal,
        label: "Save configs to",
        help: "Where Save config puts a switch's config: a backup destination and a folder in it.",
        field: Some(InheritField::ConfigSave),
    },
    Row {
        id: RowId::Scrollback,
        section: Section::Terminal,
        label: "Scrollback",
        help: "How many lines the terminal remembers.",
        field: Some(InheritField::Scrollback),
    },
    Row {
        id: RowId::FontSize,
        section: Section::Terminal,
        label: "Font size",
        help: "",
        field: Some(InheritField::FontSize),
    },
    Row {
        id: RowId::Tmux,
        section: Section::Terminal,
        label: "Start in tmux",
        help: "Your work keeps running on the host when you disconnect.",
        field: Some(InheritField::Tmux),
    },
    Row {
        id: RowId::StartupSnippet,
        section: Section::Terminal,
        label: "Startup snippet",
        help: "Runs once when the tab connects. {HOST}, {HOSTNAME} and {USER} are filled in.",
        field: Some(InheritField::StartupSnippet),
    },
    Row {
        id: RowId::QuickActions,
        section: Section::Terminal,
        label: "Quick actions",
        help: "Buttons in its terminal and on its card that run a command.",
        field: None,
    },
    Row {
        id: RowId::CommandHistory,
        section: Section::Terminal,
        label: "Remember commands",
        help: "For the command history: search and suggestions.",
        field: Some(InheritField::CommandHistory),
    },
    Row {
        id: RowId::LogSession,
        section: Section::Terminal,
        label: "Save terminal output",
        help: "As plain text, in ~/OpnTerm Logs.",
        field: Some(InheritField::LogSession),
    },
    Row {
        id: RowId::OnDrop,
        section: Section::Terminal,
        label: "When the connection drops",
        help: "Show a Reconnect button, or reconnect by itself. What is on the screen stays.",
        field: Some(InheritField::OnDrop),
    },
    Row {
        id: RowId::OnExit,
        section: Section::Terminal,
        label: "When the shell exits",
        help: "Close the tab, or keep the tab open (Enter reconnects).",
        field: Some(InheritField::OnExit),
    },
    Row {
        id: RowId::FillSu,
        section: Section::Terminal,
        label: "Offer a password for su",
        help: "When su asks: the sudo password, or the login one. Enter fills it in.",
        field: Some(InheritField::SuAutofill),
    },
    Row {
        id: RowId::UseAgent,
        section: Section::Connection,
        label: "Try the SSH agent first",
        help: "Sign in with the keys in your SSH agent before anything else.",
        field: Some(InheritField::UseAgent),
    },
    Row {
        id: RowId::Keepalive,
        section: Section::Connection,
        label: "Keep idle sessions open",
        help: "Sends a keepalive every so often, so a firewall does not cut the connection.",
        field: Some(InheritField::Keepalive),
    },
    Row {
        id: RowId::KeepaliveMaxMisses,
        section: Section::Connection,
        label: "Give up after",
        help: "Keepalives without an answer before the connection counts as lost.",
        field: Some(InheritField::KeepaliveMaxMisses),
    },
    Row {
        id: RowId::Environment,
        section: Section::Connection,
        label: "Environment variables",
        help: "Set when a terminal opens. Terminals opened through your OpnTerm server do not get them yet.",
        field: None,
    },
    Row {
        id: RowId::Network,
        section: Section::Connection,
        label: "WireGuard network",
        help: "Turned on before connecting.",
        field: Some(InheritField::Network),
    },
    Row {
        id: RowId::ProxyCommand,
        section: Section::Connection,
        label: "Proxy command",
        help: "Advanced. Used instead of jump hosts.",
        field: Some(InheritField::ProxyCommand),
    },
    Row {
        id: RowId::PortForwards,
        section: Section::Forwarding,
        label: "Port forwards",
        help: "Open when you connect. One that is turned off is kept but not started.",
        field: None,
    },
    Row {
        id: RowId::AgentForwarding,
        section: Section::Forwarding,
        label: "Agent forwarding",
        help: "Lets the host use the SSH agent on your computer to sign in to the next one.",
        field: Some(InheritField::AgentForwarding),
    },
    Row {
        id: RowId::Metrics,
        section: Section::Monitoring,
        label: "Collect metrics",
        help: "Processor, memory and disk. Off: only whether it is up.",
        field: Some(InheritField::Metrics),
    },
    Row {
        id: RowId::StatusChecks,
        section: Section::Monitoring,
        label: "Status checks",
        help: "How often to look whether it is up. Slow this down, or turn it off, for hosts that ban repeated connections (Fail2Ban).",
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
        label: "Ignore disks",
        help: "Never shown and never alerted about. Mount paths, like /rom.",
        field: Some(InheritField::IgnoreMounts),
    },
    Row {
        id: RowId::WatchPaths,
        section: Section::Monitoring,
        label: "Also watch paths",
        help: "Folders that are not a disk of their own, such as bind mounts.",
        field: None,
    },
    Row {
        id: RowId::ContainerAlerts,
        section: Section::Monitoring,
        label: "Container alerts",
        help: "When a container turns unhealthy, keeps restarting or exits with an error.",
        field: Some(InheritField::ContainerAlerts),
    },
    Row {
        id: RowId::JobAlerts,
        section: Section::Monitoring,
        label: "Scheduled job alerts",
        help: "When a cron job or systemd timer fails or misses its run.",
        field: Some(InheritField::JobAlerts),
    },
    Row {
        id: RowId::HostKey,
        section: Section::Security,
        label: "Host key",
        help: "You are warned if it ever changes.",
        field: None,
    },
    Row {
        id: RowId::LegacyAlgorithms,
        section: Section::Security,
        label: "Allow old encryption",
        help: "Legacy algorithms, for old switches and appliances that cannot be updated. Not secure.",
        field: Some(InheritField::Algorithms),
    },
    Row {
        id: RowId::AlgorithmLists,
        section: Section::Security,
        label: "Algorithms",
        help: "Usually left alone.",
        field: None,
    },
];

/// Every row of every section, in the order the editor shows them.
pub fn rows() -> &'static [Row] {
    ROWS
}

/// The row `id`.
pub fn row(id: RowId) -> &'static Row {
    ROWS.iter()
        .find(|r| r.id == id)
        .expect("every id has a row")
}

/// The rows of one section, in order.
pub fn section_rows(section: Section) -> impl Iterator<Item = &'static Row> {
    ROWS.iter().filter(move |r| r.section == section)
}

/// Where a value comes from: "From folder Lab", "From Host defaults",
/// "App default", or "Set on this host".
pub fn from_text(source: &Source, folders: &[Folder]) -> String {
    match source {
        Source::Host => Target::Host.own_text().into(),
        Source::Folder(id) => match folders.iter().find(|f| f.id == *id) {
            Some(f) => format!("From folder {}", f.name),
            None => "From its folder".into(),
        },
        Source::Workspace => "From Host defaults".into(),
        Source::App => "App default".into(),
    }
}

/// The button that drops a value set here, named after what takes its
/// place (`above`: where the value would come from).
pub fn back_text(above: &Source) -> &'static str {
    match above {
        Source::Folder(_) => "Use the folder\u{2019}s",
        Source::Workspace => "Use Host defaults",
        Source::Host | Source::App => "Use the app default",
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

/// One line saying what is set in `section`, for the phone's section list,
/// for example "SSH · admin@10.0.4.21 · key 'lab'" or "Metrics on ·
/// ignores /rom". `eff` is `host` resolved (see `inherit::resolve`).
pub fn section_summary(section: Section, host: &Host, eff: &EffectiveSettings) -> String {
    let s = &host.settings;
    match section {
        Section::Basics if host.protocol == Protocol::Serial => format!(
            "Serial \u{b7} {} \u{b7} {}",
            s.serial_device.text(),
            eff.serial_line.value.text()
        ),
        Section::Basics => {
            let user = match &eff.credential.value {
                ResolvedCredential::Saved(c) | ResolvedCredential::Own(c)
                    if !c.username.is_empty() =>
                {
                    format!("{}@", c.username)
                }
                _ => String::new(),
            };
            let port = host.port.map(|p| format!(":{p}")).unwrap_or_default();
            let mut out = format!(
                "{} · {user}{}{port} · {}",
                host.protocol.label(),
                host.address,
                credential_text(&eff.credential.value)
            );
            let hops = usize::from(eff.jump_host.value.is_some()) + s.about.then_through.len();
            if hops > 0 {
                out.push_str(&format!(" · {}", plural(hops, "jump host", "jump hosts")));
            }
            out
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
            if host.protocol == Protocol::WinRm {
                return format!("{} lines · {drop}", eff.scrollback.value);
            }
            format!(
                "{} lines · {drop} · tmux {}",
                eff.scrollback.value,
                on_off(eff.tmux.value)
            )
        }
        Section::Monitoring if host.protocol == Protocol::WinRm => {
            match eff.status_check_secs.value {
                Some(s) => format!("Checked every {s} s"),
                None => "Not checked".into(),
            }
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
        Section::Connection => {
            if host.protocol == Protocol::WinRm {
                return match eff.network.value {
                    Some(_) => "WireGuard",
                    None => "No WireGuard network",
                }
                .into();
            }
            let mut parts = vec![format!("Keepalive {} s", eff.keepalive_secs.value)];
            if eff.network.value.is_some() {
                parts.push("WireGuard".into());
            }
            if eff.proxy_command.value.is_some() {
                parts.push("proxy command".into());
            }
            parts.join(" · ")
        }
        Section::Security if host.protocol == Protocol::WinRm => match s.winrm {
            WinRmLink::Https => "The certificate is checked".into(),
            WinRmLink::Http => "HTTP: nothing proves which machine answers".into(),
        },
        Section::Security => {
            let legacy = if eff.algorithms.value.legacy_enabled {
                "Old encryption allowed (not secure)"
            } else {
                "Old encryption off"
            };
            legacy.into()
        }
    }
}
