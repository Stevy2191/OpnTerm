// SPDX-License-Identifier: GPL-3.0-or-later
//! The folder settings panel: who inherits a folder's defaults, and
//! "also apply to hosts with their own".

use opnterm_core::ids::{FolderId, HostId};
use opnterm_core::inherit::{InheritField, clear_override, folder_chain};
use opnterm_core::model::{CredentialChoice, Host, HostSettings, Inheritable};
use opnterm_core::repo::WorkspaceSnapshot;

use crate::credentials::hosts_text;
use crate::library::subtree;

/// Whether `s` sets `field` itself (rather than inheriting it).
pub fn field_is_set(s: &HostSettings, field: InheritField) -> bool {
    fn set<T>(i: &Inheritable<T>) -> bool {
        matches!(i, Inheritable::Value(_))
    }
    match field {
        InheritField::Credential => !matches!(s.credential, CredentialChoice::Inherit),
        InheritField::DeviceProfile => set(&s.device_profile),
        InheritField::Route => set(&s.route),
        InheritField::Algorithms => set(&s.algorithms),
        InheritField::Keepalive => set(&s.keepalive_secs),
        InheritField::Scrollback => set(&s.scrollback),
        InheritField::FontSize => set(&s.font_size),
        InheritField::LogSession => set(&s.log_session),
        InheritField::Tmux => set(&s.tmux),
        InheritField::SudoAutofill => set(&s.sudo_autofill),
        InheritField::Metrics => set(&s.metrics),
        InheritField::JumpHost => set(&s.jump_host),
        InheritField::ProxyCommand => set(&s.proxy_command),
        InheritField::Network => set(&s.network),
        InheritField::IgnoreMounts => set(&s.ignore_mounts),
        InheritField::KeepaliveMaxMisses => set(&s.keepalive_max_misses),
        InheritField::AgentForwarding => set(&s.agent_forwarding),
        InheritField::UseAgent => set(&s.use_agent),
        InheritField::CommandHistory => set(&s.command_history),
        InheritField::OnDrop => set(&s.on_drop),
        InheritField::OnExit => set(&s.on_exit),
        InheritField::StartupSnippet => set(&s.startup_snippet),
        InheritField::ConfigSave => set(&s.config_save),
        InheritField::SuAutofill => set(&s.su_autofill),
        InheritField::StatusCheckSecs => set(&s.status_check_secs),
        InheritField::MainMount => set(&s.main_mount),
        InheritField::ContainerAlerts => set(&s.container_alerts),
        InheritField::JobAlerts => set(&s.job_alerts),
        InheritField::SerialLine => set(&s.serial_line),
    }
}

/// Who below a folder gets one of its settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InheritSummary {
    /// Hosts anywhere below the folder.
    pub hosts: usize,
    /// Direct subfolders, by name.
    pub subfolders: Vec<String>,
    /// Hosts that take the setting from this folder.
    pub inheriting: usize,
    /// Hosts that set it themselves.
    pub own: usize,
    /// Subfolders that set it themselves, with the hosts that get theirs.
    pub overridden_by: Vec<(String, usize)>,
}

pub fn inherit_summary(
    snap: &WorkspaceSnapshot,
    folder: FolderId,
    field: InheritField,
) -> InheritSummary {
    let (_, host_ids) = subtree(snap, folder);
    let mut sum = InheritSummary {
        hosts: host_ids.len(),
        subfolders: snap
            .folders
            .iter()
            .filter(|f| f.parent == Some(folder))
            .map(|f| f.name.clone())
            .collect(),
        ..Default::default()
    };
    for h in snap.hosts.iter().filter(|h| host_ids.contains(&h.id)) {
        if field_is_set(&h.settings, field) {
            sum.own += 1;
            continue;
        }
        let overriding = folder_chain(&snap.folders, h.folder)
            .into_iter()
            .take_while(|f| f.id != folder)
            .find(|f| field_is_set(&f.defaults, field));
        match overriding {
            Some(f) => match sum.overridden_by.iter_mut().find(|(n, _)| *n == f.name) {
                Some(entry) => entry.1 += 1,
                None => sum.overridden_by.push((f.name.clone(), 1)),
            },
            None => sum.inheriting += 1,
        }
    }
    sum
}

/// "14 hosts · 1 subfolder (Legacy)".
pub fn summary_header(s: &InheritSummary) -> String {
    let mut out = hosts_text(s.hosts);
    match s.subfolders.len() {
        0 => {}
        1 => out.push_str(&format!(" \u{b7} 1 subfolder ({})", s.subfolders[0])),
        n => out.push_str(&format!(
            " \u{b7} {n} subfolders ({})",
            s.subfolders.join(", ")
        )),
    }
    out
}

/// The "Who inherits this" lines; `what` names the setting ("credential").
pub fn summary_lines(s: &InheritSummary, what: &str) -> Vec<String> {
    let verb = |n: usize| if n == 1 { "uses" } else { "use" };
    let mut lines = vec![format!(
        "{} {} the folder\u{2019}s settings.",
        hosts_text(s.inheriting),
        verb(s.inheriting)
    )];
    if s.own > 0 {
        let set = if s.own == 1 { "sets its" } else { "set their" };
        let keep = if s.own == 1 { "keeps" } else { "keep" };
        lines.push(format!(
            "{} {set} own {what} and {keep} it.",
            hosts_text(s.own)
        ));
    }
    for (name, n) in &s.overridden_by {
        lines.push(format!(
            "Subfolder \u{201c}{name}\u{201d} overrides it for {}.",
            hosts_text(*n)
        ));
    }
    lines
}

/// "Also apply to the 3 hosts with their own".
pub fn apply_to_own_label(own: usize) -> String {
    if own == 1 {
        "Also apply to the 1 host with its own".into()
    } else {
        format!("Also apply to the {own} hosts with their own")
    }
}

/// Hosts below `folder` that set `field` themselves.
pub fn hosts_with_own(
    snap: &WorkspaceSnapshot,
    folder: FolderId,
    field: InheritField,
) -> Vec<HostId> {
    let (_, hosts) = subtree(snap, folder);
    snap.hosts
        .iter()
        .filter(|h| hosts.contains(&h.id) && field_is_set(&h.settings, field))
        .map(|h| h.id)
        .collect()
}

/// Copies of the hosts below `folder` with their own `field`, with the
/// override cleared, ready to save.
pub fn apply_to_own(snap: &WorkspaceSnapshot, folder: FolderId, field: InheritField) -> Vec<Host> {
    let ids = hosts_with_own(snap, folder, field);
    snap.hosts
        .iter()
        .filter(|h| ids.contains(&h.id))
        .map(|h| {
            let mut h = h.clone();
            clear_override(&mut h, field);
            h
        })
        .collect()
}
