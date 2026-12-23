// SPDX-License-Identifier: GPL-3.0-or-later
//! Which hosts' configs can be saved, and where each one goes (#161).

use std::collections::BTreeMap;

use crate::destinations::{Destination, config_destination};
use crate::ids::{FolderId, HostId};
use crate::inherit::{EffectiveSettings, folder_chain, resolve};
use crate::model::{ConfigSave, DeviceProfile, Folder, Host, Protocol, Workspace};

/// Where a run's files go.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum RunSave {
    /// With the run: its folder, or a download on the page.
    #[default]
    WithRun,
    /// All to one backup destination (#21).
    One(Destination),
    /// Each host's to its own ([`save_places`]), or why it has none.
    PerHost(BTreeMap<HostId, Result<Destination, String>>),
}

impl RunSave {
    /// Where `host`'s files go; `None`: with the run. An error is told
    /// before the host is signed in to.
    pub fn of(&self, host: HostId) -> Result<Option<Destination>, String> {
        match self {
            RunSave::WithRun => Ok(None),
            RunSave::One(d) => Ok(Some(d.clone())),
            RunSave::PerHost(m) => match m.get(&host) {
                Some(p) => p.clone().map(Some),
                None => Err(NOT_SET.into()),
            },
        }
    }

    /// Whether anything goes to a destination.
    pub fn to_destination(&self) -> bool {
        *self != RunSave::WithRun
    }
}

/// Shown when Save config is chosen and nothing says where to.
pub const NOT_SET: &str = "Choose where configs are saved first.";
/// Under the question before a folder's configs are saved.
pub const FOLDER_NOTE: &str = "Hosts whose device type is Cisco IOS or UniFi EdgeSwitch. Set the \
                               device type on a folder to include its hosts.";

/// The button beside [`NOT_SET`].
pub const CHOOSE_NOW: &str = "Choose now";
/// A folder with no switch in it to save.
pub const NO_SWITCHES: &str = "No switches to save in this folder.";

/// "Save the configs of 4 switches?"
pub fn folder_question(n: usize) -> String {
    match n {
        1 => "Save the config of 1 switch?".into(),
        n => format!("Save the configs of {n} switches?"),
    }
}

fn has_a_shell(p: Protocol) -> bool {
    matches!(p, Protocol::Ssh | Protocol::Telnet)
}

fn effective(host: &Host, ws: &Workspace, folders: &[Folder]) -> EffectiveSettings {
    resolve(host, &folder_chain(folders, host.folder), ws, &[])
}

/// Whether `host`, whose device type is `resolved`, has Save config: a
/// type that can be saved, or one not known yet (it is tried).
/// `can_save`: whether OpnTerm knows how to read that type's config.
pub fn host_offers_save(
    host: &Host,
    resolved: &DeviceProfile,
    can_save: impl Fn(&str) -> bool,
) -> bool {
    has_a_shell(host.protocol)
        && match resolved {
            DeviceProfile::Auto => true,
            DeviceProfile::Named(id) => can_save(id),
        }
}

/// The switches Save configs takes from `folder` and the folders in it:
/// only those whose device type is set to one that can be saved, so a
/// folder that mixes servers and switches does not fill a run with
/// failures. In the order of `hosts`.
pub fn folder_targets(
    folder: FolderId,
    ws: &Workspace,
    hosts: &[Host],
    folders: &[Folder],
    can_save: impl Fn(&str) -> bool,
) -> Vec<HostId> {
    hosts
        .iter()
        .filter(|h| h.workspace == ws.id && has_a_shell(h.protocol))
        .filter(|h| {
            folder_chain(folders, h.folder)
                .iter()
                .any(|f| f.id == folder)
        })
        .filter(|h| match effective(h, ws, folders).device_profile.value {
            DeviceProfile::Named(id) => can_save(&id),
            DeviceProfile::Auto => false,
        })
        .map(|h| h.id)
        .collect()
}

/// Where `host`'s config goes, as set on it, its folders or its workspace.
pub fn config_save_of(host: &Host, ws: &Workspace, folders: &[Folder]) -> Option<ConfigSave> {
    effective(host, ws, folders).config_save.value
}

/// The destination of each of `hosts` for its config, or why it has none.
/// `known`: the destinations this device can use.
pub fn save_places(
    hosts: &[&Host],
    ws: &Workspace,
    folders: &[Folder],
    known: &[Destination],
) -> BTreeMap<HostId, Result<Destination, String>> {
    hosts
        .iter()
        .map(|h| {
            let place = match config_save_of(h, ws, folders) {
                None => Err(NOT_SET.to_string()),
                Some(s) => match known.iter().find(|d| d.id == s.destination) {
                    Some(d) => config_destination(d, &s),
                    None => Err(gone(&s.label)),
                },
            };
            (h.id, place)
        })
        .collect()
}

/// A Folder destination is known only on the computer it was made on.
fn gone(label: &str) -> String {
    let what = match label.trim() {
        "" => "a destination".into(),
        l => format!("{l},"),
    };
    format!(
        "Save configs to uses {what} which is on another computer. Choose a destination on this one."
    )
}
