// SPDX-License-Identifier: GPL-3.0-or-later
//! The host editor's sections on the phone (#103), as on the desktop:
//! Terminal and keepalive (keepalive, scrollback, font size, session
//! logging, device profile, sudo fill), Tunnels (port forwards, start
//! tunnels) and Metrics. Each setting is the host's own or inherited from
//! its folder, the workspace defaults or the app, as everywhere else.

use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::forms::{parse_font_size, parse_inheritable, parse_scrollback};
use opnterm_core::forward::{ForwardKind, PortForward, validate_forwards};
use opnterm_core::host_editor::{
    Row, Section, Target, applies, back_text, from_text, rows, search, section_summary,
    serial_only, ssh_only,
};
use opnterm_core::ids::SnippetId;
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::{
    Source, Sourced, above, above_defaults, defaults_for, folder_chain, resolve, with_defaults_for,
};
use opnterm_core::model::{
    DeviceProfile, Folder, Host, HostSettings, Inheritable, OnDrop, OnExit, Protocol, QuickAction,
    Workspace,
};
use opnterm_core::order::OrderKey;

use crate::core::{Core, parse_id};
use crate::error::MobileError;

/// A port forward, as the editor shows and edits it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ForwardInfo {
    /// "local" (`ssh -L`), "remote" (`ssh -R`) or "socks" (`ssh -D`).
    pub kind: String,
    /// The port it opens: on this device, or on the server for "remote".
    pub listen_port: u16,
    /// Where it leads (not for "socks").
    pub host: String,
    pub port: u16,
    /// Listen for other devices too, not just this one (not for "socks").
    pub allow_others: bool,
    /// Off: kept, never started.
    pub enabled: bool,
    /// "localhost:5433 → db:5432".
    pub text: String,
}

/// One inherited setting: the host's own value as text (empty: inherited)
/// and what it is without one, e.g. "30 s · From folder Lab". `back` is the
/// button that drops the own value: "Use the folder’s".
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingText {
    pub own: String,
    pub inherited: String,
    pub back: String,
}

/// An on/off setting: the host's own (`None`: inherited) and what it
/// inherits.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingSwitch {
    pub own: Option<bool>,
    pub inherited_on: bool,
    pub inherited: String,
    pub back: String,
}

/// A setting whose value can be "nothing": `own` is `None` when inherited,
/// `Some("")` when set to nothing on this host, else its text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingOpt {
    pub own: Option<String>,
    pub inherited: String,
    pub back: String,
}

/// A list setting: the host's own list (`None`: inherited).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingList {
    pub own: Option<Vec<String>>,
    pub inherited: String,
    pub back: String,
}

/// A quick action: a button that sends `command`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostQuickAction {
    pub label: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostSectionsInfo {
    /// Whose sudo password it uses without one of its own: "From folder
    /// Lab".
    pub sudo_from: Option<String>,
    /// Seconds between keepalives (0: off).
    pub keepalive: SettingText,
    pub scrollback: SettingText,
    /// Points; empty with the skin's default.
    pub font_size: SettingText,
    pub log_session: SettingSwitch,
    /// The device profile: `own` empty inherits, "auto" detects, else a
    /// profile id (see [`Core::device_profiles`]).
    pub device_profile: SettingText,
    pub sudo_autofill: SettingSwitch,
    pub metrics: SettingSwitch,
    pub forwards: Vec<ForwardInfo>,
    pub start_tunnels: bool,
    pub tmux: SettingSwitch,
    pub use_agent: SettingSwitch,
    pub agent_forwarding: SettingSwitch,
    pub command_history: SettingSwitch,
    pub su_autofill: SettingSwitch,
    pub container_alerts: SettingSwitch,
    pub job_alerts: SettingSwitch,
    /// Missed keepalive replies before the connection counts as dropped.
    pub keepalive_max_misses: SettingText,
    /// `own`: "" inherits, "show_reconnect" or "reconnect".
    pub on_drop: SettingText,
    /// `own`: "" inherits, "close_tab" or "keep_tab".
    pub on_exit: SettingText,
    /// `own`: "" inherits, "off" or the seconds between checks.
    pub status_checks: SettingText,
    /// `own`: `Some("")` runs nothing; else a snippet id.
    pub startup_snippet: SettingOpt,
    /// `own`: `Some("")` is "the fullest disk"; else a mount.
    pub main_mount: SettingOpt,
    pub proxy_command: SettingOpt,
    pub ignore_mounts: SettingList,
    /// Host-only: more paths to watch.
    pub watch_paths: Vec<String>,
    /// Host-only: `NAME=value`.
    pub env: Vec<String>,
    pub quick_actions: Vec<HostQuickAction>,
    /// Legacy algorithms on or off (`own` None: inherited).
    pub legacy_algorithms: SettingSwitch,
}

/// Changes from the sections. Text fields: empty inherits.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostSectionsInput {
    pub keepalive: String,
    pub scrollback: String,
    pub font_size: String,
    pub log_session: Option<bool>,
    pub device_profile: String,
    pub sudo_autofill: Option<bool>,
    pub metrics: Option<bool>,
    pub forwards: Vec<ForwardInfo>,
    pub start_tunnels: bool,
    pub tmux: Option<bool>,
    pub use_agent: Option<bool>,
    pub agent_forwarding: Option<bool>,
    pub command_history: Option<bool>,
    pub su_autofill: Option<bool>,
    pub container_alerts: Option<bool>,
    pub job_alerts: Option<bool>,
    pub keepalive_max_misses: String,
    pub on_drop: String,
    pub on_exit: String,
    pub status_checks: String,
    pub startup_snippet: Option<String>,
    pub main_mount: Option<String>,
    pub proxy_command: Option<String>,
    pub ignore_mounts: Option<Vec<String>>,
    pub watch_paths: Vec<String>,
    pub env: Vec<String>,
    pub quick_actions: Vec<HostQuickAction>,
    pub legacy_algorithms: Option<bool>,
}

/// A device profile to choose: `(id, name)`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProfileChoice {
    pub id: String,
    pub name: String,
}

fn profile_name(id: &str) -> String {
    opnterm_highlight::builtin_profiles()
        .iter()
        .find(|p| p.id == id)
        .map_or_else(|| format!("{id} (made in the apps)"), |p| p.name.clone())
}

fn device_text(d: &DeviceProfile) -> String {
    match d {
        DeviceProfile::Auto => "Auto-detect".into(),
        DeviceProfile::Named(id) => profile_name(id),
    }
}

/// Trimmed, without blanks or repeats.
fn clean_list(l: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in l.iter().map(|x| x.trim()).filter(|x| !x.is_empty()) {
        if !out.iter().any(|o| o == x) {
            out.push(x.to_string());
        }
    }
    out
}

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

fn own_text<T: std::fmt::Display>(v: &Inheritable<T>) -> String {
    opnterm_core::forms::inheritable_text(v)
}

/// "30 s · From folder Lab": a value and where it comes from.
fn with_source(text: impl std::fmt::Display, source: &Source, folders: &[Folder]) -> String {
    format!("{text} \u{b7} {}", from_text(source, folders))
}

fn switch(own: &Inheritable<bool>, got: &Sourced<bool>, folders: &[Folder]) -> SettingSwitch {
    SettingSwitch {
        own: match own {
            Inheritable::Value(v) => Some(*v),
            Inheritable::Inherit => None,
        },
        inherited_on: got.value,
        inherited: with_source(on_off(got.value), &got.source, folders),
        back: back_text(&got.source).into(),
    }
}

fn opt_text(own: &Inheritable<Option<String>>) -> Option<String> {
    match own {
        Inheritable::Inherit => None,
        Inheritable::Value(None) => Some(String::new()),
        Inheritable::Value(Some(s)) => Some(s.clone()),
    }
}

fn opt_setting(own: Option<&str>) -> Inheritable<Option<String>> {
    match own.map(str::trim) {
        None => Inheritable::Inherit,
        Some("") => Inheritable::Value(None),
        Some(s) => Inheritable::Value(Some(s.to_string())),
    }
}

/// The intervals a status check can run at, in seconds.
const STATUS_SECS: [u32; 5] = [30, 60, 300, 900, 3600];

fn interval_text(secs: u32) -> String {
    match secs {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

fn status_text(v: Option<u32>) -> String {
    v.map_or_else(
        || "Off".to_string(),
        |s| format!("Every {}", interval_text(s)),
    )
}

fn on_drop_text(d: OnDrop) -> &'static str {
    match d {
        OnDrop::ShowReconnect => "Show Reconnect",
        OnDrop::Reconnect => "Reconnect on its own",
    }
}

fn on_exit_text(d: OnExit) -> &'static str {
    match d {
        OnExit::CloseTab => "Close the tab",
        OnExit::KeepTab => "Keep the tab (Enter reconnects)",
    }
}

/// `NAME=value` as an environment variable.
fn parse_env(text: &str) -> Result<(String, String), MobileError> {
    opnterm_core::forms::parse_env(text).map_err(|e| MobileError::Invalid(e.into()))
}

pub(crate) fn forward_info(f: &PortForward) -> ForwardInfo {
    let (kind, host, port) = match &f.kind {
        ForwardKind::Local { host, port } => ("local", host.clone(), *port),
        ForwardKind::Remote { host, port } => ("remote", host.clone(), *port),
        ForwardKind::Socks => ("socks", String::new(), 0),
    };
    ForwardInfo {
        kind: kind.into(),
        listen_port: f.listen_port,
        host,
        port,
        allow_others: f.allow_others,
        enabled: f.enabled,
        text: f.describe(),
    }
}

fn forward_of(f: &ForwardInfo) -> Result<PortForward, MobileError> {
    let kind = match f.kind.as_str() {
        "local" => ForwardKind::Local {
            host: f.host.trim().to_string(),
            port: f.port,
        },
        "remote" => ForwardKind::Remote {
            host: f.host.trim().to_string(),
            port: f.port,
        },
        "socks" => ForwardKind::Socks,
        _ => return Err(MobileError::Invalid("Unknown kind of forward".into())),
    };
    let p = PortForward {
        kind,
        listen_port: f.listen_port,
        allow_others: f.allow_others && f.kind != "socks",
        enabled: f.enabled,
    };
    p.validate()
        .map_err(|e| MobileError::Invalid(e.to_string()))?;
    Ok(p)
}

/// The sections of `host` (a new host: a bare one in `folder`), with what
/// each setting inherits from `folders` and `workspace`.
pub(crate) fn sections_info(
    host: &Host,
    folders: &[Folder],
    workspace: &Workspace,
    snippets: &[opnterm_core::model::Snippet],
) -> HostSectionsInfo {
    // What it would get with nothing of its own.
    let bare = Host {
        settings: HostSettings::default(),
        ..host.clone()
    };
    let chain = folder_chain(folders, host.folder);
    let e = above(host, &chain, workspace, &[]);
    let s = &host.settings;
    HostSectionsInfo {
        sudo_from: opnterm_core::inherit::sudo_password_source(&bare, &chain)
            .map(|s| from_text(&s, folders)),
        keepalive: SettingText {
            own: own_text(&s.keepalive_secs),
            inherited: with_source(
                match e.keepalive_secs.value {
                    0 => "Off".to_string(),
                    n => format!("{n} s"),
                },
                &e.keepalive_secs.source,
                folders,
            ),
            back: back_text(&e.keepalive_secs.source).into(),
        },
        scrollback: SettingText {
            own: own_text(&s.scrollback),
            inherited: with_source(
                format!("{} lines", e.scrollback.value),
                &e.scrollback.source,
                folders,
            ),
            back: back_text(&e.scrollback.source).into(),
        },
        font_size: SettingText {
            own: own_text(&s.font_size),
            inherited: with_source(
                if e.font_size.value > 0.0 {
                    format!("{} pt", e.font_size.value)
                } else {
                    "Skin default".into()
                },
                &e.font_size.source,
                folders,
            ),
            back: back_text(&e.font_size.source).into(),
        },
        log_session: switch(&s.log_session, &e.log_session, folders),
        device_profile: SettingText {
            own: match &s.device_profile {
                Inheritable::Inherit => String::new(),
                Inheritable::Value(DeviceProfile::Auto) => "auto".into(),
                Inheritable::Value(DeviceProfile::Named(id)) => id.clone(),
            },
            inherited: with_source(
                device_text(&e.device_profile.value),
                &e.device_profile.source,
                folders,
            ),
            back: back_text(&e.device_profile.source).into(),
        },
        sudo_autofill: switch(&s.sudo_autofill, &e.sudo_autofill, folders),
        metrics: switch(&s.metrics, &e.metrics, folders),
        forwards: s.forwards.iter().map(forward_info).collect(),
        start_tunnels: s.start_tunnels,
        tmux: switch(&s.tmux, &e.tmux, folders),
        use_agent: switch(&s.use_agent, &e.use_agent, folders),
        agent_forwarding: switch(&s.agent_forwarding, &e.agent_forwarding, folders),
        command_history: switch(&s.command_history, &e.command_history, folders),
        su_autofill: switch(&s.su_autofill, &e.su_autofill, folders),
        container_alerts: switch(&s.container_alerts, &e.container_alerts, folders),
        job_alerts: switch(&s.job_alerts, &e.job_alerts, folders),
        keepalive_max_misses: SettingText {
            own: own_text(&s.keepalive_max_misses),
            inherited: with_source(
                e.keepalive_max_misses.value,
                &e.keepalive_max_misses.source,
                folders,
            ),
            back: back_text(&e.keepalive_max_misses.source).into(),
        },
        on_drop: SettingText {
            own: match s.on_drop {
                Inheritable::Inherit => String::new(),
                Inheritable::Value(OnDrop::ShowReconnect) => "show_reconnect".into(),
                Inheritable::Value(OnDrop::Reconnect) => "reconnect".into(),
            },
            inherited: with_source(on_drop_text(e.on_drop.value), &e.on_drop.source, folders),
            back: back_text(&e.on_drop.source).into(),
        },
        on_exit: SettingText {
            own: match s.on_exit {
                Inheritable::Inherit => String::new(),
                Inheritable::Value(OnExit::CloseTab) => "close_tab".into(),
                Inheritable::Value(OnExit::KeepTab) => "keep_tab".into(),
            },
            inherited: with_source(on_exit_text(e.on_exit.value), &e.on_exit.source, folders),
            back: back_text(&e.on_exit.source).into(),
        },
        status_checks: SettingText {
            own: match s.status_check_secs {
                Inheritable::Inherit => String::new(),
                Inheritable::Value(None) => "off".into(),
                Inheritable::Value(Some(n)) => n.to_string(),
            },
            inherited: with_source(
                status_text(e.status_check_secs.value),
                &e.status_check_secs.source,
                folders,
            ),
            back: back_text(&e.status_check_secs.source).into(),
        },
        startup_snippet: SettingOpt {
            own: match &s.startup_snippet {
                Inheritable::Inherit => None,
                Inheritable::Value(None) => Some(String::new()),
                Inheritable::Value(Some(id)) => Some(id.0.to_string()),
            },
            inherited: with_source(
                e.startup_snippet.value.map_or("None".to_string(), |id| {
                    snippets
                        .iter()
                        .find(|x| x.id == id)
                        .map_or("a deleted snippet".to_string(), |x| x.name.clone())
                }),
                &e.startup_snippet.source,
                folders,
            ),
            back: back_text(&e.startup_snippet.source).into(),
        },
        main_mount: SettingOpt {
            own: opt_text(&s.main_mount),
            inherited: with_source(
                e.main_mount
                    .value
                    .clone()
                    .unwrap_or_else(|| "The fullest disk".into()),
                &e.main_mount.source,
                folders,
            ),
            back: back_text(&e.main_mount.source).into(),
        },
        proxy_command: SettingOpt {
            own: opt_text(&s.proxy_command),
            inherited: with_source(
                e.proxy_command
                    .value
                    .clone()
                    .unwrap_or_else(|| "None".into()),
                &e.proxy_command.source,
                folders,
            ),
            back: back_text(&e.proxy_command.source).into(),
        },
        ignore_mounts: SettingList {
            own: match &s.ignore_mounts {
                Inheritable::Inherit => None,
                Inheritable::Value(l) => Some(l.clone()),
            },
            inherited: with_source(
                if e.ignore_mounts.value.is_empty() {
                    "None".to_string()
                } else {
                    e.ignore_mounts.value.join(", ")
                },
                &e.ignore_mounts.source,
                folders,
            ),
            back: back_text(&e.ignore_mounts.source).into(),
        },
        watch_paths: s.watch_paths.clone(),
        env: s.env.iter().map(|(k, v)| format!("{k}={v}")).collect(),
        quick_actions: s
            .quick_actions
            .iter()
            .map(|q| HostQuickAction {
                label: q.label.clone(),
                command: q.command.clone(),
            })
            .collect(),
        legacy_algorithms: SettingSwitch {
            own: match &s.algorithms {
                Inheritable::Inherit => None,
                Inheritable::Value(p) => Some(p.legacy_enabled),
            },
            inherited_on: e.algorithms.value.legacy_enabled,
            inherited: with_source(
                on_off(e.algorithms.value.legacy_enabled),
                &e.algorithms.source,
                folders,
            ),
            back: back_text(&e.algorithms.source).into(),
        },
    }
}

/// Applies the sections to `settings`.
pub(crate) fn apply_sections(
    settings: &mut HostSettings,
    input: &HostSectionsInput,
    protocol: Protocol,
) -> Result<(), MobileError> {
    let bad =
        |what: &str| MobileError::Invalid(format!("Enter {what}, or leave it empty to inherit."));
    settings.keepalive_secs =
        parse_inheritable::<u32>(&input.keepalive).map_err(|_| bad("the keepalive in seconds"))?;
    settings.scrollback = parse_scrollback(&input.scrollback)
        .map_err(|_| bad("the scrollback lines (up to 1,000,000)"))?;
    settings.font_size =
        parse_font_size(&input.font_size).map_err(|_| bad("a font size from 6 to 72"))?;
    let opt = |v: Option<bool>| v.map_or(Inheritable::Inherit, Inheritable::Value);
    settings.log_session = opt(input.log_session);
    settings.metrics = opt(input.metrics);
    settings.device_profile = match input.device_profile.trim() {
        "" => Inheritable::Inherit,
        "auto" => Inheritable::Value(DeviceProfile::Auto),
        id => Inheritable::Value(DeviceProfile::Named(id.to_string())),
    };
    settings.command_history = opt(input.command_history);
    settings.container_alerts = opt(input.container_alerts);
    settings.job_alerts = opt(input.job_alerts);
    settings.keepalive_max_misses = opnterm_core::forms::parse_misses(&input.keepalive_max_misses)
        .map_err(|_| MobileError::Invalid(opnterm_core::forms::MISSES_INVALID.into()))?;
    settings.on_drop = match input.on_drop.as_str() {
        "" => Inheritable::Inherit,
        "show_reconnect" => Inheritable::Value(OnDrop::ShowReconnect),
        "reconnect" => Inheritable::Value(OnDrop::Reconnect),
        _ => {
            return Err(MobileError::Invalid(
                "Unknown choice for a dropped connection".into(),
            ));
        }
    };
    settings.on_exit = match input.on_exit.as_str() {
        "" => Inheritable::Inherit,
        "close_tab" => Inheritable::Value(OnExit::CloseTab),
        "keep_tab" => Inheritable::Value(OnExit::KeepTab),
        _ => {
            return Err(MobileError::Invalid(
                "Unknown choice for an exited shell".into(),
            ));
        }
    };
    settings.status_check_secs = match input.status_checks.as_str() {
        "" => Inheritable::Inherit,
        "off" => Inheritable::Value(None),
        n => match n.parse::<u32>() {
            Ok(n) if STATUS_SECS.contains(&n) => Inheritable::Value(Some(n)),
            _ => {
                return Err(MobileError::Invalid(
                    "Status checks run every 30 s, 1, 5, 15 or 60 min, or are off.".into(),
                ));
            }
        },
    };
    settings.startup_snippet = match input.startup_snippet.as_deref() {
        None => Inheritable::Inherit,
        Some("") => Inheritable::Value(None),
        Some(id) => Inheritable::Value(Some(SnippetId(parse_id(id)?))),
    };
    settings.main_mount = opt_setting(input.main_mount.as_deref());
    settings.proxy_command = opt_setting(input.proxy_command.as_deref());
    settings.ignore_mounts = match &input.ignore_mounts {
        None => Inheritable::Inherit,
        Some(l) => {
            let l = clean_list(l);
            if let Some(e) = opnterm_core::forms::ignore_mounts_error(&l) {
                return Err(MobileError::Invalid(e));
            }
            Inheritable::Value(l)
        }
    };
    settings.watch_paths = clean_list(&input.watch_paths);
    settings.env = input
        .env
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| parse_env(l))
        .collect::<Result<_, _>>()?;
    settings.quick_actions = input
        .quick_actions
        .iter()
        .filter(|q| !q.label.trim().is_empty() || !q.command.trim().is_empty())
        .map(|q| {
            if q.label.trim().is_empty() || q.command.trim().is_empty() {
                Err(MobileError::Invalid(
                    "A quick action needs a label and a command.".into(),
                ))
            } else {
                Ok(QuickAction {
                    label: q.label.trim().to_string(),
                    command: q.command.trim().to_string(),
                })
            }
        })
        .collect::<Result<_, _>>()?;
    if protocol == Protocol::Ssh {
        settings.tmux = opt(input.tmux);
        settings.use_agent = opt(input.use_agent);
        settings.agent_forwarding = opt(input.agent_forwarding);
        settings.su_autofill = opt(input.su_autofill);
        // A host with its own algorithm lists keeps them when the switch is untouched.
        settings.algorithms = match (&settings.algorithms, input.legacy_algorithms) {
            (_, None) => Inheritable::Inherit,
            (Inheritable::Value(p), Some(on)) if p.legacy_enabled == on => {
                Inheritable::Value(p.clone())
            }
            (_, Some(true)) => Inheritable::Value(AlgorithmPolicy::with_legacy()),
            (_, Some(false)) => Inheritable::Value(AlgorithmPolicy::modern()),
        };
        settings.sudo_autofill = opt(input.sudo_autofill);
        let forwards = input
            .forwards
            .iter()
            .map(forward_of)
            .collect::<Result<Vec<_>, _>>()?;
        validate_forwards(&forwards).map_err(|e| MobileError::Invalid(e.to_string()))?;
        settings.forwards = forwards;
        settings.start_tunnels = input.start_tunnels && !settings.forwards.is_empty();
    }
    Ok(())
}

#[uniffi::export]
impl Core {
    /// The built-in device profiles, by name.
    pub fn device_profiles(&self) -> Vec<ProfileChoice> {
        let mut v: Vec<ProfileChoice> = opnterm_highlight::builtin_profiles()
            .iter()
            .map(|p| ProfileChoice {
                id: p.id.clone(),
                name: p.name.clone(),
            })
            .collect();
        v.sort_by_key(|p| p.name.to_lowercase());
        v
    }

    /// The host editor's sections for host `host_id`, or for a new host in
    /// `workspace_id` and `folder_id` (empty: the top of it).
    pub fn host_sections(
        &self,
        host_id: Option<String>,
        workspace_id: String,
        folder_id: String,
    ) -> Result<HostSectionsInfo, MobileError> {
        let data = self.data();
        let (host, ws) = editor_host(&data, host_id, &workspace_id, &folder_id)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let workspace = data.workspace(ws).ok_or(MobileError::NotFound)?;
        Ok(sections_info(
            &host,
            &snap.folders,
            workspace,
            data.snippets(ws),
        ))
    }

    /// The seven sections of the host editor with a one-line summary of
    /// what is set in each (the phone's section list). Same arguments as
    /// [`Core::host_sections`].
    pub fn host_editor_summaries(
        &self,
        host_id: Option<String>,
        workspace_id: String,
        folder_id: String,
    ) -> Result<Vec<EditorSection>, MobileError> {
        let data = self.data();
        let (host, ws) = editor_host(&data, host_id, &workspace_id, &folder_id)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let workspace = data.workspace(ws).ok_or(MobileError::NotFound)?;
        let chain = folder_chain(&snap.folders, host.folder);
        let eff = resolve(&host, &chain, workspace, &snap.credentials);
        Ok(Section::ALL
            .iter()
            .map(|s| EditorSection {
                id: format!("{s:?}"),
                label: s.label().into(),
                summary: section_summary(*s, &host, &eff),
            })
            .collect())
    }

    /// Every row of the host editor, in order (shared with the desktop and
    /// web editors).
    pub fn host_editor_rows(&self) -> Vec<EditorRow> {
        editor_rows()
    }

    /// What the agent switches say on the phone, which has no SSH agent.
    pub fn host_editor_agent_hint(&self) -> String {
        opnterm_core::host_editor::AGENT_FORWARDING_NEEDS_AGENT.into()
    }

    /// What the editor says when a search for `term` matches nothing.
    pub fn host_editor_no_match(&self, term: String) -> String {
        opnterm_core::host_editor::no_settings_match(&term)
    }

    /// The ids of the rows whose label or help match `term` (empty: all).
    pub fn host_editor_search(&self, term: String) -> Vec<String> {
        search(&term)
            .iter()
            .filter(|r| !serial_only(**r))
            .map(|r| format!("{r:?}"))
            .collect()
    }
}

/// One section of the host editor and what is set in it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EditorSection {
    /// "Connection", "Look", "Terminal", "Monitoring", "Forwarding",
    /// "Routing" or "Security".
    pub id: String,
    /// "Look & features" for "Look", else as the id.
    pub label: String,
    pub summary: String,
}

/// One row of the host editor.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EditorRow {
    pub id: String,
    /// The id of its [`EditorSection`].
    pub section: String,
    pub label: String,
    pub help: String,
    /// The inherited setting it edits (empty for a host-only row).
    pub field: String,
    /// Only for SSH hosts.
    pub ssh_only: bool,
}

pub(crate) fn editor_row(r: &Row) -> EditorRow {
    EditorRow {
        id: format!("{:?}", r.id),
        section: format!("{:?}", r.section),
        label: r.label.into(),
        help: r.help.into(),
        field: r.field.map(|f| format!("{f:?}")).unwrap_or_default(),
        ssh_only: ssh_only(r.id),
    }
}

pub(crate) fn editor_rows() -> Vec<EditorRow> {
    rows()
        .iter()
        .filter(|r| applies(Target::Host, r.id) && !serial_only(r.id))
        .map(editor_row)
        .collect()
}

/// One section of Host defaults (page 5): Connection, Terminal, Monitoring,
/// Routing or Security, with the editor rows that inherit.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostDefaultsSection {
    /// The id of the section in [`EditorRow::section`] ("Terminal").
    pub id: String,
    pub label: String,
    pub rows: Vec<EditorRow>,
}

/// The label of the choice of whose defaults the page shows, "Every host",
/// and the line under it for the device type `name` ("": every host).
#[uniffi::export]
pub fn host_defaults_for(name: String) -> Vec<String> {
    use opnterm_core::host_editor::{DEFAULTS_FOR, EVERY_HOST, defaults_for_text};
    vec![
        DEFAULTS_FOR.into(),
        EVERY_HOST.into(),
        defaults_for_text((!name.is_empty()).then_some(name.as_str())),
    ]
}

/// The sections of Host defaults and the host-editor rows in each, from the
/// shared model (`opnterm_core::settings_nav::host_defaults_sections`).
#[uniffi::export]
pub fn host_defaults_sections() -> Vec<HostDefaultsSection> {
    let all = editor_rows();
    opnterm_core::settings_nav::host_defaults_sections()
        .into_iter()
        .map(|(label, ids)| HostDefaultsSection {
            id: label.into(),
            label: label.into(),
            rows: ids
                .into_iter()
                .filter_map(|id| {
                    let id = format!("{id:?}");
                    all.iter().find(|r| r.id == id).cloned()
                })
                .collect(),
        })
        .collect()
}

/// The device type chosen on the Host defaults page ("": every host).
fn kind_of(kind: &str) -> Option<&str> {
    (!kind.is_empty()).then_some(kind)
}

/// A workspace's Host defaults for `kind` (`None`: every host) as the
/// editor sections hold them: their own values, and what each inherits.
fn defaults_info(
    data: &opnterm_state::AppData,
    workspace_id: &str,
    kind: Option<&str>,
) -> Result<(WorkspaceId, HostSettings, HostSectionsInfo), MobileError> {
    let (mut host, ws) = editor_host(data, None, workspace_id, "")?;
    let workspace = data.workspace(ws).ok_or(MobileError::NotFound)?;
    let own = defaults_for(&workspace.defaults, kind);
    host.settings = own.clone();
    // What it says without these, for "inherited".
    let bare = above_defaults(workspace, kind);
    let info = sections_info(&host, &[], &bare, data.snippets(ws));
    Ok((ws, own, info))
}

/// Short names of what a workspace's defaults set, for the Settings row.
fn defaults_summary(d: &HostSettings) -> String {
    let kinds = |k: &HostSettings| *k != HostSettings::default();
    let set: [(&str, bool); 13] = [
        ("keepalive", d.keepalive_secs != Inheritable::Inherit),
        ("scrollback", d.scrollback != Inheritable::Inherit),
        ("font size", d.font_size != Inheritable::Inherit),
        ("tmux", d.tmux != Inheritable::Inherit),
        ("metrics", d.metrics != Inheritable::Inherit),
        ("status checks", d.status_check_secs != Inheritable::Inherit),
        ("on drop", d.on_drop != Inheritable::Inherit),
        ("on exit", d.on_exit != Inheritable::Inherit),
        ("device type", d.device_profile != Inheritable::Inherit),
        ("proxy", d.proxy_command != Inheritable::Inherit),
        ("agent", d.use_agent != Inheritable::Inherit),
        (
            "alerts",
            d.container_alerts != Inheritable::Inherit || d.job_alerts != Inheritable::Inherit,
        ),
        ("by device type", d.kinds.values().any(kinds)),
    ];
    let names: Vec<&str> = set.iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
    match names.len() {
        0 if defaults_for(d, None) == HostSettings::default() => {
            "Nothing set, hosts use the app's defaults".into()
        }
        0 => "Set".into(),
        1..=3 => names.join(" \u{b7} "),
        n => format!("{} \u{b7} {} more", names[..2].join(" \u{b7} "), n - 2),
    }
}

#[uniffi::export]
impl Core {
    /// Host defaults of `workspace_id` as the host editor's sections hold
    /// them, for the device type `kind` ("": every host): `own` is the
    /// value set there, `inherited` what it is without.
    pub fn workspace_defaults(
        &self,
        workspace_id: String,
        kind: String,
    ) -> Result<HostSectionsInfo, MobileError> {
        let data = self.data();
        defaults_info(&data, &workspace_id, kind_of(&kind)).map(|(_, _, info)| info)
    }

    /// One line for the Settings row: what the defaults set.
    pub fn workspace_defaults_summary(&self, workspace_id: String) -> Result<String, MobileError> {
        let data = self.data();
        let ws = WorkspaceId(parse_id(&workspace_id)?);
        data.snapshot(ws).ok_or(MobileError::Locked)?;
        let workspace = data.workspace(ws).ok_or(MobileError::NotFound)?;
        Ok(defaults_summary(&workspace.defaults))
    }

    /// The device types the Host defaults page offers after "Every host".
    pub fn workspace_default_kinds(
        &self,
        workspace_id: String,
    ) -> Result<Vec<ProfileChoice>, MobileError> {
        let data = self.data();
        let ws = WorkspaceId(parse_id(&workspace_id)?);
        let workspace = data.workspace(ws).ok_or(MobileError::NotFound)?;
        let known = self
            .device_profiles()
            .into_iter()
            .filter(|p| p.id != "auto")
            .map(|p| (p.id, p.name));
        Ok(
            opnterm_core::host_editor::kind_choices(known, &workspace.defaults)
                .into_iter()
                .map(|(id, name)| ProfileChoice { id, name })
                .collect(),
        )
    }

    /// Saves Host defaults. Nothing is written when nothing changed.
    /// Returns whether something was saved.
    pub fn save_workspace_defaults(
        &self,
        workspace_id: String,
        kind: String,
        input: HostSectionsInput,
    ) -> Result<bool, MobileError> {
        let mut data = self.data();
        let kind = kind_of(&kind);
        let (ws, own, _) = defaults_info(&data, &workspace_id, kind)?;
        let mut next = own.clone();
        apply_sections(&mut next, &input, Protocol::Ssh)?;
        // Defaults hold no forwards of their own.
        next.forwards = own.forwards.clone();
        next.start_tunnels = own.start_tunnels;
        if next == own {
            return Ok(false);
        }
        let now = data.workspace(ws).ok_or(MobileError::NotFound)?;
        let next = with_defaults_for(&now.defaults, kind, next);
        data.save_workspace_defaults(ws, &next)?;
        Ok(true)
    }
}

/// The host being edited (or a bare new one in the folder) and its workspace.
fn editor_host(
    data: &opnterm_state::AppData,
    host_id: Option<String>,
    workspace_id: &str,
    folder_id: &str,
) -> Result<(Host, WorkspaceId), MobileError> {
    let ws = WorkspaceId(parse_id(workspace_id)?);
    let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
    let folder = if folder_id.is_empty() {
        None
    } else {
        Some(FolderId(parse_id(folder_id)?))
    };
    let host = match host_id {
        Some(id) => {
            let id = HostId(parse_id(&id)?);
            let mut h = snap
                .hosts
                .iter()
                .find(|h| h.id == id)
                .cloned()
                .ok_or(MobileError::NotFound)?;
            // As it would be in the folder being chosen.
            h.folder = folder;
            h
        }
        None => bare_host(ws, folder, HostSettings::default()),
    };
    Ok((host, ws))
}

/// A host with nothing but `settings`, in `folder`.
pub(crate) fn bare_host(ws: WorkspaceId, folder: Option<FolderId>, settings: HostSettings) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder,
        name: String::new(),
        protocol: Protocol::Ssh,
        address: String::new(),
        port: None,
        order_key: OrderKey::first(),
        settings,
    }
}

/// The input that changes nothing: what the sections hold for `info`.
#[cfg(test)]
pub(crate) fn unchanged(info: &HostSectionsInfo) -> HostSectionsInput {
    HostSectionsInput {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_rows_follow_the_shared_model() {
        let r = editor_rows();
        // All but the three of a serial console, which a phone cannot open.
        assert_eq!(r.len(), opnterm_core::host_editor::rows().len() - 3);
        assert!(!r.iter().any(|r| r.id.starts_with("Serial")));
        let keep = r.iter().find(|r| r.id == "Keepalive").unwrap();
        assert_eq!(keep.section, "Connection");
        assert!(keep.ssh_only);
        assert_eq!(keep.field, "Keepalive");
        assert_eq!(r.iter().find(|r| r.id == "Address").unwrap().field, "");
    }

    fn bare(settings: HostSettings) -> (Host, Workspace) {
        let ws = Workspace {
            id: WorkspaceId::new(),
            name: "w".into(),
            kind: opnterm_core::model::WorkspaceKind::Local,
            defaults: HostSettings::default(),
        };
        let host = Host {
            id: HostId::new(),
            workspace: ws.id,
            folder: None,
            name: "h".into(),
            protocol: Protocol::Ssh,
            address: "h".into(),
            port: None,
            order_key: OrderKey::first(),
            settings,
        };
        (host, ws)
    }

    #[test]
    fn host_defaults_sections_are_the_inheriting_rows() {
        let s = host_defaults_sections();
        let labels: Vec<_> = s.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Basics",
                "Terminal",
                "Connection",
                "Forwarding",
                "Monitoring",
                "Security"
            ]
        );
        let all: Vec<&str> = s
            .iter()
            .flat_map(|s| s.rows.iter().map(|r| r.id.as_str()))
            .collect();
        assert!(all.contains(&"Scrollback") && all.contains(&"Metrics"));
        assert!(!all.contains(&"Address") && !all.contains(&"HostKey"));
        assert!(s.iter().all(|s| s.rows.iter().all(|r| r.section == s.id)));
    }

    #[test]
    fn host_defaults_summary_names_what_is_set() {
        let mut d = HostSettings::default();
        assert!(defaults_summary(&d).starts_with("Nothing set"));
        d.scrollback = Inheritable::Value(5000);
        d.metrics = Inheritable::Value(true);
        assert_eq!(defaults_summary(&d), "scrollback \u{b7} metrics");
    }

    #[test]
    fn saving_without_changes_writes_no_override() {
        let (host, ws) = bare(HostSettings::default());
        let info = sections_info(&host, &[], &ws, &[]);
        let mut s = host.settings.clone();
        apply_sections(&mut s, &unchanged(&info), Protocol::Ssh).unwrap();
        assert_eq!(s, host.settings);
        assert_eq!(
            info.status_checks.inherited,
            "Every 1 min \u{b7} App default"
        );
    }

    #[test]
    fn too_long_ignore_lists_are_refused() {
        let (host, ws) = bare(HostSettings::default());
        let info = sections_info(&host, &[], &ws, &[]);
        let mut s = host.settings.clone();
        let mut input = unchanged(&info);
        input.ignore_mounts = Some((0..65).map(|i| format!("/m{i}")).collect());
        let e = apply_sections(&mut s, &input, Protocol::Ssh).unwrap_err();
        assert!(e.to_string().contains("at most 64 entries"), "{e}");
        input.ignore_mounts = Some(vec!["x".repeat(4097)]);
        let e = apply_sections(&mut s, &input, Protocol::Ssh).unwrap_err();
        assert!(e.to_string().contains("longer than 4096"), "{e}");
    }

    #[test]
    fn every_new_setting_round_trips() {
        let (host, ws) = bare(HostSettings::default());
        let info = sections_info(&host, &[], &ws, &[]);
        let mut input = unchanged(&info);
        input.tmux = Some(true);
        input.use_agent = Some(false);
        input.agent_forwarding = Some(true);
        input.command_history = Some(false);
        input.su_autofill = Some(true);
        input.container_alerts = Some(false);
        input.job_alerts = Some(false);
        input.keepalive_max_misses = "5".into();
        input.on_drop = "reconnect".into();
        input.on_exit = "keep_tab".into();
        input.status_checks = "900".into();
        input.main_mount = Some("/data".into());
        input.proxy_command = Some(String::new());
        input.ignore_mounts = Some(vec![" /rom ".into(), "/rom".into(), "".into()]);
        input.watch_paths = vec!["/srv/bind".into()];
        input.env = vec!["LANG=C".into()];
        input.quick_actions = vec![HostQuickAction {
            label: "Up".into(),
            command: "uptime".into(),
        }];
        input.legacy_algorithms = Some(true);
        input.forwards = vec![ForwardInfo {
            kind: "socks".into(),
            listen_port: 1080,
            host: String::new(),
            port: 0,
            allow_others: false,
            enabled: false,
            text: String::new(),
        }];
        let mut s = host.settings.clone();
        apply_sections(&mut s, &input, Protocol::Ssh).unwrap();
        assert_eq!(s.on_exit, Inheritable::Value(OnExit::KeepTab));
        assert_eq!(s.on_drop, Inheritable::Value(OnDrop::Reconnect));
        assert_eq!(s.status_check_secs, Inheritable::Value(Some(900)));
        assert_eq!(s.main_mount, Inheritable::Value(Some("/data".into())));
        assert_eq!(s.proxy_command, Inheritable::Value(None));
        assert_eq!(
            s.ignore_mounts,
            Inheritable::Value(vec!["/rom".to_string()])
        );
        assert!(!s.forwards[0].enabled);
        assert_eq!(s.env, vec![("LANG".to_string(), "C".to_string())]);
        // Read back and written again: nothing changes.
        let (host2, ws2) = bare(s.clone());
        let info2 = sections_info(&host2, &[], &ws2, &[]);
        assert_eq!(info2.on_exit.own, "keep_tab");
        assert_eq!(info2.status_checks.own, "900");
        assert_eq!(info2.main_mount.own.as_deref(), Some("/data"));
        assert_eq!(info2.proxy_command.own.as_deref(), Some(""));
        assert_eq!(info2.legacy_algorithms.own, Some(true));
        assert!(!info2.forwards[0].enabled);
        let mut again = s.clone();
        apply_sections(&mut again, &unchanged(&info2), Protocol::Ssh).unwrap();
        assert_eq!(again, s);

        // Bad values are refused.
        for bad in [
            HostSectionsInput {
                status_checks: "45".into(),
                ..input.clone()
            },
            HostSectionsInput {
                env: vec!["NOEQUALS".into()],
                ..input.clone()
            },
            HostSectionsInput {
                on_exit: "x".into(),
                ..input.clone()
            },
            HostSectionsInput {
                quick_actions: vec![HostQuickAction {
                    label: "a".into(),
                    command: String::new(),
                }],
                ..input.clone()
            },
        ] {
            assert!(apply_sections(&mut s.clone(), &bad, Protocol::Ssh).is_err());
        }
    }

    #[test]
    fn sections_round_trip_and_check() {
        let (host, ws) = bare(HostSettings::default());
        let base = unchanged(&sections_info(&host, &[], &ws, &[]));
        let mut s = HostSettings::default();
        let input = HostSectionsInput {
            keepalive: "30".into(),
            scrollback: "".into(),
            font_size: "13.5".into(),
            log_session: Some(true),
            device_profile: "auto".into(),
            metrics: Some(false),
            forwards: vec![ForwardInfo {
                kind: "local".into(),
                listen_port: 5433,
                host: "db".into(),
                port: 5432,
                allow_others: false,
                enabled: true,
                text: String::new(),
            }],
            start_tunnels: true,
            ..base
        };
        apply_sections(&mut s, &input, Protocol::Ssh).unwrap();
        assert_eq!(s.keepalive_secs, Inheritable::Value(30));
        assert_eq!(s.scrollback, Inheritable::Inherit);
        assert_eq!(s.font_size, Inheritable::Value(13.5));
        assert_eq!(s.device_profile, Inheritable::Value(DeviceProfile::Auto));
        assert_eq!(s.forwards, vec![PortForward::local(5433, "db", 5432)]);
        assert!(s.start_tunnels);

        let bad = HostSectionsInput {
            scrollback: "lots".into(),
            ..input.clone()
        };
        assert!(apply_sections(&mut s, &bad, Protocol::Ssh).is_err());
        let twice = HostSectionsInput {
            forwards: vec![input.forwards[0].clone(), input.forwards[0].clone()],
            ..input
        };
        assert!(apply_sections(&mut s, &twice, Protocol::Ssh).is_err());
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
            Source::Kind => "kind",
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
    /// and `opnterm-web-core`'s connect tests.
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
        let chain = folder_chain(&folders, host.folder);
        let e = resolve(&host, &chain, &workspace, &[]);
        assert_eq!(project(&e, &host), fx["expected"]);
    }

    /// The part of "On · From folder Linux" after the dot.
    fn from_of(text: &str) -> String {
        let (_, from) = text.rsplit_once(" \u{b7} ").expect("a source");
        from.to_string()
    }

    /// What the phone connects the fixture's host with, built in a real
    /// `Core` (the folders two deep, as saved) and read through the
    /// functions the screens call: `host_sections` (what the editor shows
    /// and its "from" text), `behaviour_of` (what the terminal does) and
    /// `target` (what the session signs in with, with the folder's sudo
    /// password).
    #[test]
    fn the_phone_connects_the_host_as_the_others_do() {
        let fx: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        let input = &fx["input"];
        let fx_ws: opnterm_core::model::Workspace =
            serde_json::from_value(input["workspace"].clone()).unwrap();
        let folders: Vec<opnterm_core::model::Folder> =
            serde_json::from_value(input["folders"].clone()).unwrap();
        let mut host: opnterm_core::model::Host =
            serde_json::from_value(input["host"].clone()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let core = crate::Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        core.create_vault("correct horse".into()).unwrap();
        let ws = core.data().workspaces()[0].id;
        {
            let mut data = core.data();
            data.save_workspace_defaults(ws, &fx_ws.defaults).unwrap();
            for mut f in folders {
                f.workspace = ws;
                data.save_folder(&f).unwrap();
            }
            host.workspace = ws;
            data.save_host(&host).unwrap();
        }
        let id = host.id.0.to_string();
        let info = core
            .host_sections(
                Some(id.clone()),
                ws.0.to_string(),
                host.folder.unwrap().0.to_string(),
            )
            .unwrap();
        let behaviour = core.behaviour_of(&id).unwrap();
        let (target, ..) = core.target(&id, None).unwrap();
        let opnterm_connect::Target::Remote { host: planned, .. } = target else {
            panic!("not a remote target")
        };
        let got = serde_json::json!({
            "sudo_autofill": !behaviour.sudo_off,
            "su_autofill": behaviour.su_on,
            "sudo_password": planned.settings.about.sudo_password.as_ref().map(|p| p.expose().to_string()),
            "on_drop_reconnect": behaviour.auto_reconnect,
            "close_on_exit": behaviour.close_on_exit,
            "from": {
                "sudo_autofill": from_of(&info.sudo_autofill.inherited),
                "su_autofill": from_of(&info.su_autofill.inherited),
                "on_exit": from_of(&info.on_exit.inherited),
                "on_drop": from_of(&info.on_drop.inherited),
                "keepalive_max_misses": from_of(&info.keepalive_max_misses.inherited),
                "command_history": from_of(&info.command_history.inherited),
            },
        });
        assert_eq!(got, fx["paths"]);
    }
}
