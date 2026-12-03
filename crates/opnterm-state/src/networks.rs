// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings > Networks: the words for a workspace's WireGuard networks.

use opnterm_core::ids::NetworkId;
use opnterm_core::model::Inheritable;
use opnterm_core::network::UseNetwork;
use opnterm_core::repo::WorkspaceSnapshot;

/// What is set to use a network: hosts and folders that name it
/// themselves, and whether it is the workspace's default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetworkUsers {
    pub hosts: usize,
    pub folders: usize,
    pub workspace: bool,
}

impl NetworkUsers {
    /// "2 hosts and 1 folder", "the workspace default", or `None` when
    /// nothing uses it.
    pub fn text(&self) -> Option<String> {
        let count = |n: usize, one: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {one}s")),
        };
        let parts: Vec<String> = [
            count(self.hosts, "host"),
            count(self.folders, "folder"),
            self.workspace.then(|| "the workspace default".to_string()),
        ]
        .into_iter()
        .flatten()
        .collect();
        match parts.as_slice() {
            [] => None,
            [one] => Some(one.clone()),
            [rest @ .., last] => Some(format!("{} and {last}", rest.join(", "))),
        }
    }
}

/// What in `snap` (and its workspace's defaults, `defaults`) names
/// `network` itself. Hosts that only inherit it are not counted: they
/// follow their folder or the workspace.
pub fn network_users(
    snap: &WorkspaceSnapshot,
    defaults: Option<&Inheritable<Option<NetworkId>>>,
    network: NetworkId,
) -> NetworkUsers {
    let names = |s: &Inheritable<Option<NetworkId>>| *s == Inheritable::Value(Some(network));
    NetworkUsers {
        hosts: snap
            .hosts
            .iter()
            .filter(|h| names(&h.settings.network))
            .count(),
        folders: snap
            .folders
            .iter()
            .filter(|f| names(&f.defaults.network))
            .count(),
        workspace: defaults.is_some_and(names),
    }
}

/// The "Use this network" choices, with the line that explains each.
pub const USE_CHOICES: [(UseNetwork, &str, &str); 2] = [
    (
        UseNetwork::OnlyWhenAway,
        "Only when away",
        "SSH hosts are tried directly first; the network is used when that fails, or when \
         another machine answers at the address. Telnet and hosts never connected to always \
         go through the network.",
    ),
    (
        UseNetwork::Always,
        "Always",
        "Every connection to these hosts goes through the network, at home too.",
    ),
];

/// What to say to confirm deleting a network.
pub fn delete_text(name: &str, users: NetworkUsers) -> String {
    let base = "This device\u{2019}s key for \
                it is deleted; remove this device\u{2019}s peer from your router too.";
    match users.text() {
        Some(t) => format!(
            "{t} set to \u{201c}{name}\u{201d} will connect directly (set to None) until you \
             choose another network. {base}"
        ),
        None => base.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
    use opnterm_core::model::{Folder, Host, HostSettings, Protocol, SortMode};
    use opnterm_core::order::OrderKey;

    fn host(network: Inheritable<Option<NetworkId>>) -> Host {
        Host {
            id: HostId::new(),
            workspace: WorkspaceId::new(),
            folder: None,
            name: "h".into(),
            protocol: Protocol::Ssh,
            address: "10.0.0.1".into(),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings {
                network,
                ..HostSettings::default()
            },
        }
    }

    #[test]
    fn counts_what_names_the_network() {
        let home = NetworkId::new();
        let other = NetworkId::new();
        let mut folder = Folder {
            id: FolderId::new(),
            workspace: WorkspaceId::new(),
            parent: None,
            name: "f".into(),
            sort_mode: SortMode::Custom,
            order_key: OrderKey::first(),
            defaults: HostSettings::default(),
        };
        folder.defaults.network = Inheritable::Value(Some(home));
        let snap = WorkspaceSnapshot {
            hosts: vec![
                host(Inheritable::Value(Some(home))),
                host(Inheritable::Value(Some(home))),
                host(Inheritable::Value(Some(other))),
                host(Inheritable::Value(None)),
                host(Inheritable::Inherit),
            ],
            folders: vec![folder],
            ..Default::default()
        };
        let users = network_users(&snap, None, home);
        assert_eq!(
            users,
            NetworkUsers {
                hosts: 2,
                folders: 1,
                workspace: false
            }
        );
        assert_eq!(users.text().unwrap(), "2 hosts and 1 folder");
        let ws = Inheritable::Value(Some(home));
        let users = network_users(&snap, Some(&ws), home);
        assert_eq!(
            users.text().unwrap(),
            "2 hosts, 1 folder and the workspace default"
        );
        assert_eq!(network_users(&snap, None, NetworkId::new()).text(), None);
    }

    #[test]
    fn delete_says_what_changes() {
        let users = NetworkUsers {
            hosts: 1,
            ..Default::default()
        };
        let t = delete_text("Home", users);
        assert!(
            t.starts_with("1 host set to \u{201c}Home\u{201d} will connect directly"),
            "{t}"
        );
        assert!(!delete_text("Home", NetworkUsers::default()).contains("set to None"));
    }
}
