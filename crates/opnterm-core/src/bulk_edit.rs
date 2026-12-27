// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing several hosts at once. The editor opens empty; a row that is
//! given a value sets it on every chosen host, a row that is put back lets
//! every one of them follow its folder again, and any other row leaves
//! each host as it is.

use crate::host_editor::{RowId, Target, applies, row_applies, rows};
use crate::model::{Host, HostSettings, Inheritable};

/// What the editor of several hosts changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BulkEdit {
    /// The values picked; everything else is as in
    /// [`HostSettings::default`].
    pub settings: HostSettings,
    /// Rows put back to what the folder (or Host defaults) says.
    back: Vec<RowId>,
}

/// Copies what row `id` edits. False when several hosts can't share it.
fn copy_row(id: RowId, from: &HostSettings, to: &mut HostSettings) -> bool {
    use RowId::*;
    macro_rules! copy {
        ($($f:ident).+) => {
            to.$($f).+ = from.$($f).+.clone()
        };
    }
    match id {
        SignInAs => copy!(credential),
        SudoPassword => {
            copy!(about.sudo_password);
            copy!(sudo_autofill);
        }
        JumpHosts => {
            copy!(jump_host);
            copy!(about.then_through);
        }
        ColourIcon => copy!(about.look),
        Tags => copy!(about.tags),
        FilesOpenIn => copy!(about.files_path),
        TerminalTheme => copy!(about.terminal_theme),
        DeviceType => copy!(device_profile),
        Scrollback => copy!(scrollback),
        FontSize => copy!(font_size),
        Tmux => copy!(tmux),
        StartupSnippet => copy!(startup_snippet),
        SaveConfigsTo => copy!(config_save),
        SerialLine => copy!(serial_line),
        CommandHistory => copy!(command_history),
        LogSession => copy!(log_session),
        OnDrop => copy!(on_drop),
        OnExit => copy!(on_exit),
        FillSu => copy!(su_autofill),
        UseAgent => copy!(use_agent),
        Keepalive => copy!(keepalive_secs),
        KeepaliveMaxMisses => copy!(keepalive_max_misses),
        Network => copy!(network),
        ProxyCommand => copy!(proxy_command),
        AgentForwarding => copy!(agent_forwarding),
        Metrics => copy!(metrics),
        StatusChecks => copy!(status_check_secs),
        MainDisk => copy!(main_mount),
        IgnoreMounts => copy!(ignore_mounts),
        ContainerAlerts => copy!(container_alerts),
        JobAlerts => copy!(job_alerts),
        LegacyAlgorithms | AlgorithmLists => copy!(algorithms),
        Protocol | NameFolder | Address | Features | ListedUnder | Notes | QuickActions
        | Environment | PortForwards | WatchPaths | HostKey | SerialDevice | SerialAutoOpen
        | WinRmLink => {
            return false;
        }
    }
    true
}

impl BulkEdit {
    /// The editor's title.
    pub fn title(hosts: usize) -> String {
        let s = if hosts == 1 { "" } else { "s" };
        format!("Edit {hosts} host{s}")
    }

    /// Whether row `id` can be saved to several hosts.
    pub fn handles(id: RowId) -> bool {
        copy_row(id, &HostSettings::default(), &mut HostSettings::default())
    }

    /// Whether `s` sets row `id` itself.
    pub fn has_own(id: RowId, s: &HostSettings) -> bool {
        let unset = HostSettings::default();
        let mut own = unset.clone();
        copy_row(id, s, &mut own) && own != unset
    }

    /// Makes the hosts follow their folder in `rows`.
    pub fn following(rows: impl IntoIterator<Item = RowId>) -> Self {
        let mut b = Self::default();
        for id in rows {
            b.reset(id);
        }
        b
    }

    /// Said in a folder's editor of a setting `n` hosts inside have their
    /// own value of.
    pub fn own_text(n: usize) -> String {
        if n == 1 {
            "1 host inside has its own.".into()
        } else {
            format!("{n} hosts inside have their own.")
        }
    }

    fn given(&self, id: RowId) -> bool {
        Self::has_own(id, &self.settings)
    }

    /// Whether row `id` was put back to what the folder says.
    pub fn goes_back(&self, id: RowId) -> bool {
        self.back.contains(&id) && !self.given(id)
    }

    /// Whether row `id` changes the hosts.
    pub fn changes(&self, id: RowId) -> bool {
        self.given(id) || self.back.contains(&id)
    }

    /// Whether no row changes anything.
    pub fn is_empty(&self) -> bool {
        !rows().iter().any(|r| self.changes(r.id))
    }

    /// Row `id` lets every host follow its folder again.
    pub fn reset(&mut self, id: RowId) {
        self.leave(id);
        self.back.push(id);
    }

    /// Row `id` leaves each host as it is.
    pub fn leave(&mut self, id: RowId) {
        copy_row(id, &HostSettings::default(), &mut self.settings);
        self.back.retain(|r| *r != id);
    }

    /// The hosts that change, as they are saved. `Err`: why it can't be.
    pub fn apply(&self, hosts: &[Host]) -> Result<Vec<Host>, String> {
        let mut through: Vec<_> = self.settings.about.then_through.clone();
        if let Inheritable::Value(Some(j)) = &self.settings.jump_host {
            through.push(*j);
        }
        if let Some(h) = hosts.iter().find(|h| through.contains(&h.id)) {
            return Err(format!(
                "{} is one of the hosts you are editing, so it can\u{2019}t be their jump host.",
                h.name
            ));
        }
        let unset = HostSettings::default();
        Ok(hosts
            .iter()
            .filter_map(|h| {
                let mut new = h.clone();
                for r in rows().iter().filter(|r| applies(Target::Many, r.id)) {
                    if !row_applies(r.id, h.protocol) {
                        continue;
                    }
                    if self.given(r.id) {
                        if r.id == RowId::Tags {
                            let tags = &self.settings.about.tags;
                            new.settings.about.tags = crate::about::clean_tags(
                                h.settings.about.tags.iter().chain(tags).map(String::as_str),
                            );
                        } else {
                            copy_row(r.id, &self.settings, &mut new.settings);
                        }
                    } else if self.back.contains(&r.id) {
                        copy_row(r.id, &unset, &mut new.settings);
                    }
                }
                (new != *h).then_some(new)
            })
            .collect())
    }
}
