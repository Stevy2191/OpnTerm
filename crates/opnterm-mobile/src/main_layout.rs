// SPDX-License-Identifier: GPL-3.0-or-later
//! The main-window rules the phone shares with the desktop and the web
//! ([`opnterm_core::main_layout`], [`opnterm_state::sidebar`]): which
//! buttons a host card shows, the More menu and the workspace switcher's
//! entries, in shapes UniFFI can hand to Kotlin.

use opnterm_core::ids::WorkspaceId;
use opnterm_core::main_layout as core;
use opnterm_core::model::{HostSettings, Protocol, Workspace, WorkspaceKind};
use opnterm_state::sidebar::{WorkspaceMenuItem, WorkspaceView, menu_pick, workspace_menu as menu};
use uuid::Uuid;

use crate::server::WorkspaceInfo;

/// A button on a host's card, in the locked icon order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HostAction {
    Terminal,
    Files,
    Tmux,
    Metrics,
    Docker,
    Services,
    Tunnels,
    More,
}

impl From<core::HostAction> for HostAction {
    fn from(a: core::HostAction) -> Self {
        match a {
            core::HostAction::Terminal => Self::Terminal,
            core::HostAction::Files => Self::Files,
            core::HostAction::Tmux => Self::Tmux,
            core::HostAction::Metrics => Self::Metrics,
            core::HostAction::Docker => Self::Docker,
            core::HostAction::Services => Self::Services,
            core::HostAction::Tunnels => Self::Tunnels,
            core::HostAction::More => Self::More,
        }
    }
}

impl From<HostAction> for core::HostAction {
    fn from(a: HostAction) -> Self {
        match a {
            HostAction::Terminal => Self::Terminal,
            HostAction::Files => Self::Files,
            HostAction::Tmux => Self::Tmux,
            HostAction::Metrics => Self::Metrics,
            HostAction::Docker => Self::Docker,
            HostAction::Services => Self::Services,
            HostAction::Tunnels => Self::Tunnels,
            HostAction::More => Self::More,
        }
    }
}

pub(crate) fn protocol_of(name: &str) -> Option<Protocol> {
    Some(match name.to_ascii_lowercase().as_str() {
        "ssh" => Protocol::Ssh,
        "telnet" => Protocol::Telnet,
        "serial" => Protocol::Serial,
        "rdp" => Protocol::Rdp,
        "vnc" => Protocol::Vnc,
        "winrm" => Protocol::WinRm,
        "unknown" => Protocol::Unknown,
        _ => return None,
    })
}

/// A host's type as the page names it ("PowerShell"), or what to do about
/// one that only a newer version knows.
#[uniffi::export]
pub fn protocol_label(protocol: String) -> String {
    protocol_of(&protocol).map_or(protocol, |p| p.label().to_string())
}

/// Said on a host of a type that only a newer version knows.
#[uniffi::export]
pub fn update_to_open() -> String {
    opnterm_core::model::UPDATE_TO_OPEN.into()
}

/// The words about PowerShell hosts and their certificates, the same in
/// every app.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostKeyWords {
    pub title: String,
    pub text: String,
    /// The fingerprint, for comparing by eye.
    pub digits: String,
    pub note: String,
}

/// The question about a certificate seen for the first time; `None`: the
/// host showed an SSH key.
#[uniffi::export]
pub fn certificate_words(
    host: String,
    port: u16,
    algorithm: String,
    fingerprint: String,
) -> Option<HostKeyWords> {
    use opnterm_core::winrm_text as w;
    if !w::is_certificate(&algorithm) {
        return None;
    }
    let address = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let (title, mut lines) = w::certificate_text(&host, &address, &fingerprint);
    let digits = lines.pop().unwrap_or_default();
    Some(HostKeyWords {
        title,
        text: lines.join(" "),
        digits,
        note: w::CERTIFICATE_NOTE.into(),
    })
}

/// Asked before a PowerShell host is set to HTTP.
#[uniffi::export]
pub fn winrm_http_warning() -> String {
    opnterm_core::winrm_text::HTTP_WARNING.into()
}

/// What to do when a PowerShell host doesn't answer over HTTPS.
#[derive(uniffi::Record, Debug, Clone, PartialEq)]
pub struct WinRmSetup {
    pub note: String,
    /// Sets HTTPS up, to be run on the host.
    pub command: String,
    /// The button that copies it.
    pub copy: String,
}

/// That help, when `reason` is why a session closed for it.
#[uniffi::export]
pub fn winrm_setup(reason: String) -> Option<WinRmSetup> {
    use opnterm_core::winrm_text as w;
    reason.contains(w::NO_HTTPS_ANSWER).then(|| WinRmSetup {
        note: format!(
            "{} Or set Connection to HTTP in the host's settings.",
            w::SETUP_NOTE
        ),
        command: w::HTTPS_SETUP.into(),
        copy: w::COPY_SETUP.into(),
    })
}

/// The host buttons that work for a protocol ("ssh", "telnet"...), in
/// order; none for a protocol that is not known.
#[uniffi::export]
pub fn host_actions(protocol: String) -> Vec<HostAction> {
    protocol_of(&protocol)
        .map(core::host_actions)
        .unwrap_or_default()
        .into_iter()
        .map(Into::into)
        .collect()
}

/// The buttons that fit in `room` slots: Terminal and More always stay,
/// the others are dropped from the end of the middle.
#[uniffi::export]
pub fn fit_actions(actions: Vec<HostAction>, room: u32) -> Vec<HostAction> {
    core::fit_actions(actions.into_iter().map(Into::into).collect(), room as usize)
        .into_iter()
        .map(Into::into)
        .collect()
}

/// The entries of a host's More menu.
#[uniffi::export]
pub fn host_more_menu() -> Vec<String> {
    core::MORE_MENU.iter().map(|s| s.to_string()).collect()
}

/// What a switcher entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum WorkspaceMenuKind {
    /// The phone's own workspace, which works without a server.
    Local,
    Workspace,
    NewWorkspace,
    Manage,
}

/// One entry of the workspace switcher's dropdown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceMenuEntry {
    pub kind: WorkspaceMenuKind,
    /// The workspace picking it opens; `None` for "+ New workspace" and
    /// "Manage...".
    pub workspace_id: Option<String>,
    pub label: String,
    /// Picking it asks to unlock first.
    pub unlock: bool,
}

/// The switcher's dropdown over the phone's workspaces: Local first, then
/// the others in their order, then "+ New workspace" and "Manage...".
#[uniffi::export]
pub fn workspace_menu(workspaces: Vec<WorkspaceInfo>) -> Vec<WorkspaceMenuEntry> {
    let views: Vec<WorkspaceView> = workspaces
        .iter()
        .filter_map(|w| {
            Some(WorkspaceView {
                workspace: Workspace {
                    id: WorkspaceId(Uuid::parse_str(&w.id).ok()?),
                    name: w.name.clone(),
                    kind: match &w.server {
                        None => WorkspaceKind::Local,
                        Some(_) => WorkspaceKind::Server { url: String::new() },
                    },
                    defaults: HostSettings::default(),
                },
                // The app unlocks every workspace at once.
                locked: false,
                snapshot: None,
                account: None,
            })
        })
        .collect();
    menu(&views)
        .into_iter()
        .map(|item| {
            let pick = menu_pick(&views, &item);
            let (kind, label) = match &item {
                WorkspaceMenuItem::Local => (WorkspaceMenuKind::Local, "This phone".to_string()),
                WorkspaceMenuItem::Workspace { name, .. } => {
                    (WorkspaceMenuKind::Workspace, name.clone())
                }
                WorkspaceMenuItem::NewWorkspace => {
                    (WorkspaceMenuKind::NewWorkspace, "+ New workspace".into())
                }
                WorkspaceMenuItem::Manage => (WorkspaceMenuKind::Manage, "Manage\u{2026}".into()),
            };
            WorkspaceMenuEntry {
                kind,
                workspace_id: pick.map(|p| p.workspace.0.to_string()),
                label,
                unlock: pick.is_some_and(|p| p.unlock),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(id: u128, name: &str, server: bool) -> WorkspaceInfo {
        WorkspaceInfo {
            id: Uuid::from_u128(id).to_string(),
            name: name.into(),
            server: server.then(|| "me@x".to_string()),
            role: None,
            can_edit: true,
            guest: false,
        }
    }

    #[test]
    fn a_telnet_host_has_no_files_button() {
        use HostAction::*;
        assert_eq!(host_actions("telnet".into()), vec![Terminal, More]);
        assert_eq!(host_actions("SSH".into()).len(), 8);
        assert_eq!(host_actions("rdp".into()), vec![More]);
        assert!(host_actions("gopher".into()).is_empty());
    }

    #[test]
    fn fitting_keeps_terminal_and_more() {
        let all = host_actions("ssh".into());
        let fit = fit_actions(all.clone(), 5);
        assert_eq!(fit.len(), 5);
        assert_eq!(fit.first(), Some(&HostAction::Terminal));
        assert_eq!(fit.last(), Some(&HostAction::More));
        assert_eq!(fit_actions(all.clone(), 20), all);
    }

    #[test]
    fn the_more_menu_is_the_shared_one() {
        let m = host_more_menu();
        assert_eq!(m.first().map(String::as_str), Some("Edit"));
        assert!(m.iter().any(|s| s == "Delete"));
    }

    #[test]
    fn the_menu_lists_local_first_then_the_rest_then_the_dialogs() {
        let all = vec![
            ws(3, "Team", true),
            ws(1, "Mine", false),
            ws(2, "Lab", true),
        ];
        let m = workspace_menu(all);
        let kinds: Vec<_> = m.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![
                WorkspaceMenuKind::Local,
                WorkspaceMenuKind::Workspace,
                WorkspaceMenuKind::Workspace,
                WorkspaceMenuKind::NewWorkspace,
                WorkspaceMenuKind::Manage,
            ]
        );
        // Local opens the local workspace and is not listed twice.
        assert_eq!(
            m[0].workspace_id.as_deref(),
            Some(&*Uuid::from_u128(1).to_string())
        );
        assert_eq!(m[1].label, "Team");
        assert_eq!(m[3].workspace_id, None);
        assert!(m.iter().all(|e| !e.unlock));
    }

    #[test]
    fn without_a_local_workspace_the_menu_starts_with_the_servers() {
        let m = workspace_menu(vec![ws(2, "Lab", true)]);
        assert_eq!(m[0].kind, WorkspaceMenuKind::Workspace);
        assert_eq!(m.len(), 3);
    }
}
