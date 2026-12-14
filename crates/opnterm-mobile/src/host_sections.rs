// SPDX-License-Identifier: GPL-3.0-or-later
//! The host editor's sections on the phone (#103), as on the desktop:
//! Terminal and keepalive (keepalive, scrollback, font size, session
//! logging, device profile, sudo fill), Tunnels (port forwards, start
//! tunnels) and Metrics. Each setting is the host's own or inherited from
//! its folder, the workspace defaults or the app, as everywhere else.

use opnterm_core::forms::{parse_font_size, parse_inheritable, parse_scrollback};
use opnterm_core::forward::{ForwardKind, PortForward, validate_forwards};
use opnterm_core::host_editor::{Section, rows, search, section_summary};
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::{Sourced, folder_chain, resolve, source_label};
use opnterm_core::model::{
    DeviceProfile, Folder, Host, HostSettings, Inheritable, Protocol, Workspace,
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
/// and what it inherits, e.g. "30 s (From folder “Lab”)".
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingText {
    pub own: String,
    pub inherited: String,
}

/// An on/off setting: the host's own (`None`: inherited) and what it
/// inherits.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingSwitch {
    pub own: Option<bool>,
    pub inherited_on: bool,
    pub inherited: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostSectionsInfo {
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

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

fn own_text<T: std::fmt::Display>(v: &Inheritable<T>) -> String {
    opnterm_core::forms::inheritable_text(v)
}

fn switch(own: &Inheritable<bool>, got: &Sourced<bool>, folders: &[Folder]) -> SettingSwitch {
    SettingSwitch {
        own: match own {
            Inheritable::Value(v) => Some(*v),
            Inheritable::Inherit => None,
        },
        inherited_on: got.value,
        inherited: format!(
            "{} ({})",
            on_off(got.value),
            source_label(&got.source, folders)
        ),
    }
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
) -> HostSectionsInfo {
    // What it would get with nothing of its own.
    let bare = Host {
        settings: HostSettings::default(),
        ..host.clone()
    };
    let chain = folder_chain(folders, host.folder);
    let e = resolve(&bare, &chain, workspace, &[]);
    let from = |s| source_label(s, folders);
    let s = &host.settings;
    HostSectionsInfo {
        keepalive: SettingText {
            own: own_text(&s.keepalive_secs),
            inherited: format!(
                "{} ({})",
                match e.keepalive_secs.value {
                    0 => "Off".to_string(),
                    n => format!("{n} s"),
                },
                from(&e.keepalive_secs.source)
            ),
        },
        scrollback: SettingText {
            own: own_text(&s.scrollback),
            inherited: format!(
                "{} lines ({})",
                e.scrollback.value,
                from(&e.scrollback.source)
            ),
        },
        font_size: SettingText {
            own: own_text(&s.font_size),
            inherited: format!(
                "{} ({})",
                if e.font_size.value > 0.0 {
                    format!("{} pt", e.font_size.value)
                } else {
                    "Skin default".into()
                },
                from(&e.font_size.source)
            ),
        },
        log_session: switch(&s.log_session, &e.log_session, folders),
        device_profile: SettingText {
            own: match &s.device_profile {
                Inheritable::Inherit => String::new(),
                Inheritable::Value(DeviceProfile::Auto) => "auto".into(),
                Inheritable::Value(DeviceProfile::Named(id)) => id.clone(),
            },
            inherited: format!(
                "{} ({})",
                device_text(&e.device_profile.value),
                from(&e.device_profile.source)
            ),
        },
        sudo_autofill: switch(&s.sudo_autofill, &e.sudo_autofill, folders),
        metrics: switch(&s.metrics, &e.metrics, folders),
        forwards: s.forwards.iter().map(forward_info).collect(),
        start_tunnels: s.start_tunnels,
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
    if protocol == Protocol::Ssh {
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
        Ok(sections_info(&host, &snap.folders, workspace))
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

    /// The ids of the rows whose label or help match `term` (empty: all).
    pub fn host_editor_search(&self, term: String) -> Vec<String> {
        search(&term).iter().map(|r| format!("{r:?}")).collect()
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
}

pub(crate) fn editor_rows() -> Vec<EditorRow> {
    rows()
        .iter()
        .map(|r| EditorRow {
            id: format!("{:?}", r.id),
            section: format!("{:?}", r.section),
            label: r.label.into(),
            help: r.help.into(),
            field: r.field.map(|f| format!("{f:?}")).unwrap_or_default(),
        })
        .collect()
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
        None => Host {
            id: HostId::new(),
            workspace: ws,
            folder,
            name: String::new(),
            protocol: Protocol::Ssh,
            address: String::new(),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        },
    };
    Ok((host, ws))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_rows_follow_the_shared_model() {
        let r = editor_rows();
        assert_eq!(r.len(), opnterm_core::host_editor::rows().len());
        let keep = r.iter().find(|r| r.id == "Keepalive").unwrap();
        assert_eq!(keep.section, "Connection");
        assert_eq!(keep.field, "Keepalive");
        assert_eq!(r.iter().find(|r| r.id == "Address").unwrap().field, "");
    }

    #[test]
    fn sections_round_trip_and_check() {
        let mut s = HostSettings::default();
        let input = HostSectionsInput {
            keepalive: "30".into(),
            scrollback: "".into(),
            font_size: "13.5".into(),
            log_session: Some(true),
            device_profile: "auto".into(),
            sudo_autofill: None,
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
}
