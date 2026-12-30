// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings > Networks: the words for a workspace's WireGuard networks.

use opnterm_core::files::bytes_text;
use opnterm_core::ids::NetworkId;
use opnterm_core::inherit::EffectiveSettings;
use opnterm_core::model::{HostSettings, Inheritable};
use opnterm_core::network::{Network, NetworkRoute, UseNetwork, network_route};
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
    defaults: Option<&HostSettings>,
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
        workspace: defaults
            .is_some_and(|d| names(&d.network) || d.kinds.values().any(|k| names(&k.network))),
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

/// A network setting's value in a picker: "None", the network's name, or
/// "a deleted network".
pub fn network_label(id: Option<NetworkId>, networks: &[Network]) -> String {
    match network_route(id, networks) {
        NetworkRoute::None => "None".into(),
        NetworkRoute::Through(n) => n.name.clone(),
        NetworkRoute::Deleted(_) => "a deleted network".into(),
    }
}

/// The picker's choices: "None", then each network by name.
pub fn network_choices(networks: &[Network]) -> Vec<(String, Option<NetworkId>)> {
    std::iter::once(("None".to_string(), None))
        .chain(networks.iter().map(|n| (n.name.clone(), Some(n.id))))
        .collect()
}

/// What the Network setting does for a host with these effective
/// settings, under the picker.
pub fn network_outcome(e: &EffectiveSettings, networks: &[Network]) -> String {
    let n = match network_route(e.network.value, networks) {
        NetworkRoute::None => return "Connects without a network.".into(),
        NetworkRoute::Deleted(_) => return NetworkRoute::DELETED_NOTICE.into(),
        NetworkRoute::Through(n) => n,
    };
    let jump = e.jump_host.value.is_some();
    // The proxy command of the host itself makes the first connection only
    // without a jump host (else the jump host's own settings count).
    if e.proxy_command.value.is_some() && !jump {
        return format!(
            "{} is not used: the proxy command makes the connection.",
            n.name
        );
    }
    let to = if jump { "the jump host" } else { "the host" };
    let mut out = match n.use_when {
        UseNetwork::OnlyWhenAway => format!(
            "Tries {to} directly first and goes through {} when that fails (SSH with a \
             saved host key; otherwise always through it).",
            n.name
        ),
        UseNetwork::Always => format!("Always reaches {to} through {}.", n.name),
    };
    if e.route.value == opnterm_core::model::Route::ViaServer {
        out.push_str(
            " The server connects by itself and does not use it; it is used when this computer \
             connects.",
        );
    }
    out
}

/// A network that is up, for the status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpNetwork {
    pub name: String,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// The status bar's network item: "Home (WG) ↓ 2.5 MB ↑ 900 bytes", the
/// names and the totals when several are up, `None` when none is.
pub fn networks_line(up: &[UpNetwork]) -> Option<String> {
    if up.is_empty() {
        return None;
    }
    let names: Vec<String> = up.iter().map(|n| format!("{} (WG)", n.name)).collect();
    let (rx, tx) = up
        .iter()
        .fold((0u64, 0u64), |(r, t), n| (r + n.bytes_in, t + n.bytes_out));
    Some(format!(
        "{} \u{2193} {} \u{2191} {}",
        names.join(", "),
        bytes_text(rx),
        bytes_text(tx)
    ))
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
        let mut ws = HostSettings {
            network: Inheritable::Value(Some(home)),
            ..HostSettings::default()
        };
        let users = network_users(&snap, Some(&ws), home);
        assert_eq!(
            users.text().unwrap(),
            "2 hosts, 1 folder and the workspace default"
        );
        // The defaults for one device type count as the workspace's.
        ws.network = Inheritable::Inherit;
        assert!(!network_users(&snap, Some(&ws), home).workspace);
        let kind = HostSettings {
            network: Inheritable::Value(Some(home)),
            ..HostSettings::default()
        };
        ws.kinds.insert("linux".into(), kind);
        assert!(network_users(&snap, Some(&ws), home).workspace);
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

    fn home(use_when: UseNetwork) -> Network {
        Network {
            id: NetworkId::new(),
            workspace: WorkspaceId::new(),
            name: "Home".into(),
            addresses: vec!["10.8.0.2/32".parse().unwrap()],
            dns: Vec::new(),
            mtu: 1420,
            peer: opnterm_core::network::Peer {
                public_key: "x".into(),
                endpoint: "home.example:51820".into(),
                allowed_ips: vec!["192.168.1.0/24".parse().unwrap()],
                persistent_keepalive: None,
            },
            use_when,
        }
    }

    fn effective(network: Option<NetworkId>) -> EffectiveSettings {
        let mut h = host(Inheritable::Value(network));
        h.settings.network = Inheritable::Value(network);
        let ws = opnterm_core::model::Workspace {
            id: h.workspace,
            name: "w".into(),
            kind: opnterm_core::model::WorkspaceKind::Local,
            defaults: HostSettings::default(),
        };
        opnterm_core::inherit::resolve(&h, &[], &ws, &[])
    }

    #[test]
    fn labels_and_choices() {
        let n = home(UseNetwork::OnlyWhenAway);
        let nets = [n.clone()];
        assert_eq!(network_label(None, &nets), "None");
        assert_eq!(network_label(Some(n.id), &nets), "Home");
        assert_eq!(
            network_label(Some(NetworkId::new()), &nets),
            "a deleted network"
        );
        assert_eq!(
            network_choices(&nets),
            [("None".to_string(), None), ("Home".to_string(), Some(n.id))]
        );
    }

    #[test]
    fn outcome_says_what_happens() {
        let away = home(UseNetwork::OnlyWhenAway);
        let nets = [away.clone()];
        assert_eq!(
            network_outcome(&effective(None), &nets),
            "Connects without a network."
        );
        let e = effective(Some(away.id));
        assert!(
            network_outcome(&e, &nets)
                .starts_with("Tries the host directly first and goes through Home"),
            "{}",
            network_outcome(&e, &nets)
        );
        let always = home(UseNetwork::Always);
        let e = effective(Some(always.id));
        assert_eq!(
            network_outcome(&e, std::slice::from_ref(&always)),
            "Always reaches the host through Home."
        );
        // A jump host: the network carries the connection to it.
        let mut j = e.clone();
        j.jump_host.value = Some(HostId::new());
        assert_eq!(
            network_outcome(&j, std::slice::from_ref(&always)),
            "Always reaches the jump host through Home."
        );
        // A proxy command wins.
        let mut p = e.clone();
        p.proxy_command.value = Some("nc %h %p".into());
        assert_eq!(
            network_outcome(&p, std::slice::from_ref(&always)),
            "Home is not used: the proxy command makes the connection."
        );
        // Connecting from the server: the server does not use it.
        let mut srv = e.clone();
        srv.route.value = opnterm_core::model::Route::ViaServer;
        assert!(
            network_outcome(&srv, std::slice::from_ref(&always))
                .contains("server connects by itself")
        );
        // A deleted network.
        let gone = effective(Some(NetworkId::new()));
        assert_eq!(network_outcome(&gone, &nets), NetworkRoute::DELETED_NOTICE);
    }

    #[test]
    fn status_bar_item() {
        assert_eq!(networks_line(&[]), None);
        let home = UpNetwork {
            name: "Home".into(),
            bytes_in: 2_500_000,
            bytes_out: 900,
        };
        assert_eq!(
            networks_line(std::slice::from_ref(&home)).unwrap(),
            "Home (WG) \u{2193} 2.5 MB \u{2191} 900 bytes"
        );
        let work = UpNetwork {
            name: "Work".into(),
            bytes_in: 500_000,
            bytes_out: 100,
        };
        assert_eq!(
            networks_line(&[home, work]).unwrap(),
            "Home (WG), Work (WG) \u{2193} 3.0 MB \u{2191} 1 KB"
        );
    }
}
