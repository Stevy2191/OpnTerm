// SPDX-License-Identifier: GPL-3.0-or-later
//! WireGuard networks (Settings > Networks): how the apps reach hosts on a
//! home or work network while away, through the user's own WireGuard
//! endpoint. `opnterm-wg` runs them; this is what is stored.
//!
//! A [`Network`] belongs to a workspace and syncs like a host. It holds
//! nothing secret. Each device makes its own [`NetworkKey`] the first time
//! it uses a network and never syncs or exports it: a WireGuard key used on
//! two devices at once makes the endpoint switch between them and breaks
//! both.

use std::net::IpAddr;

pub use ipnet::IpNet;
use serde::{Deserialize, Serialize};

use crate::ids::{NetworkId, WorkspaceId};
use crate::secret::Secret;

/// The MTU when a configuration sets none (as `wg-quick` uses).
pub const DEFAULT_MTU: u16 = 1420;
/// Seconds between keepalives when a configuration sets none: keeps the
/// way back open through the NAT of a phone hotspot or hotel Wi-Fi.
pub const DEFAULT_KEEPALIVE: u16 = 25;

fn default_mtu() -> u16 {
    DEFAULT_MTU
}

/// A WireGuard network: this device's side of the tunnel and the one peer
/// (the endpoint) it talks to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    pub id: NetworkId,
    pub workspace: WorkspaceId,
    pub name: String,
    /// This device's addresses inside the tunnel (`Address` in a `.conf`).
    pub addresses: Vec<IpNet>,
    /// Name servers inside the tunnel. Empty: names are looked up with the
    /// computer's own resolver.
    #[serde(default)]
    pub dns: Vec<IpAddr>,
    #[serde(default = "default_mtu")]
    pub mtu: u16,
    /// This version uses one peer (the usual "road warrior" setup).
    pub peer: Peer,
    #[serde(default)]
    pub use_when: UseNetwork,
}

/// The endpoint this device connects to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    /// The endpoint's public key, base64 as WireGuard writes it.
    pub public_key: String,
    /// `host:port` (`[v6]:port` for an IPv6 address); the host may be a
    /// name, looked up when the network starts.
    pub endpoint: String,
    /// The addresses reached through the tunnel. A connection to an address
    /// outside them is refused before any packet is sent.
    pub allowed_ips: Vec<IpNet>,
    /// Seconds between keepalives; `None` sends none.
    #[serde(default)]
    pub persistent_keepalive: Option<u16>,
}

/// When a host set to use the network goes through it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UseNetwork {
    /// Try the host directly first and use the network only when that
    /// fails, so on the home network nothing goes through WireGuard.
    #[default]
    OnlyWhenAway,
    Always,
}

/// This device's own key for a network. Device-local: never part of the
/// snapshot, exports, backups or sync.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkKey {
    pub network: NetworkId,
    /// base64, as `wg genkey` writes it.
    pub private_key: Secret,
    /// The preshared key the router has for this device, if any. It is
    /// per device too: each device is its own peer on the router.
    #[serde(default)]
    pub preshared_key: Option<Secret>,
    /// This device's addresses inside the tunnel. Per device as well: the
    /// router tells its peers apart by address, so a second device needs
    /// its own. Empty: the network's [`Network::addresses`] (the device
    /// that imported or created the network).
    #[serde(default)]
    pub addresses: Vec<IpNet>,
}

impl NetworkKey {
    /// This device's addresses in `network`: its own, else the network's.
    pub fn addresses<'a>(&'a self, network: &'a Network) -> &'a [IpNet] {
        if self.addresses.is_empty() {
            &network.addresses
        } else {
            &self.addresses
        }
    }
}

/// The network a host is set to use, looked up in the workspace's networks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkRoute<'a> {
    /// No network: the host is reached directly.
    None,
    Through(&'a Network),
    /// The network was deleted (perhaps on another device). The host is
    /// treated as set to "None", and the app says why.
    Deleted(NetworkId),
}

impl NetworkRoute<'_> {
    /// What the app shows for [`NetworkRoute::Deleted`].
    pub const DELETED_NOTICE: &'static str =
        "The network this host used was deleted, so it is set to None.";
}

/// Looks up the network a host's effective setting points at.
pub fn network_route(setting: Option<NetworkId>, networks: &[Network]) -> NetworkRoute<'_> {
    match setting {
        None => NetworkRoute::None,
        Some(id) => networks
            .iter()
            .find(|n| n.id == id)
            .map_or(NetworkRoute::Deleted(id), NetworkRoute::Through),
    }
}

/// The record id of a network's [`NetworkKey`]: derived from the network
/// id, so a device has at most one key per network.
pub fn network_key_id(network: NetworkId) -> uuid::Uuid {
    uuid::Uuid::new_v5(&network.0, b"opnterm network key")
}

#[cfg(feature = "sqlite")]
mod repo {
    use super::*;
    use crate::repo::WorkspaceRepo;
    use crate::store::{RecordKind, StoreError};

    impl WorkspaceRepo<'_> {
        /// The workspace's networks, by name.
        pub fn networks(&self) -> Result<Vec<Network>, StoreError> {
            let mut v: Vec<Network> = self
                .load_with_ids(RecordKind::Network)?
                .into_iter()
                .map(|(_, n)| n)
                .collect();
            v.sort_by_key(|n| (n.name.to_lowercase(), n.id));
            Ok(v)
        }

        pub fn save_network(&self, n: &Network) -> Result<(), StoreError> {
            if n.workspace != self.workspace {
                return Err(StoreError::Corrupt("workspace mismatch".into()));
            }
            self.save(RecordKind::Network, n.id.0, n)
        }

        /// Deletes the network and this device's key for it. Hosts that
        /// pointed at it are left as they are: they read as
        /// [`NetworkRoute::Deleted`], here and on every other device.
        pub fn delete_network(&self, id: NetworkId) -> Result<(), StoreError> {
            self.delete_network_key(id)?;
            self.delete(id.0)
        }

        /// This device's key for `network`, if it has made one.
        pub fn network_key(&self, network: NetworkId) -> Result<Option<NetworkKey>, StoreError> {
            let id = network_key_id(network);
            Ok(self
                .load_with_ids::<NetworkKey>(RecordKind::NetworkKey)?
                .into_iter()
                .find(|(k, _)| *k == id)
                .map(|(_, k)| k))
        }

        pub fn save_network_key(&self, key: &NetworkKey) -> Result<(), StoreError> {
            self.save(RecordKind::NetworkKey, network_key_id(key.network), key)
        }

        /// Forgets this device's key (the payload becomes an encrypted
        /// tombstone, so the key does not linger).
        pub fn delete_network_key(&self, network: NetworkId) -> Result<(), StoreError> {
            self.delete(network_key_id(network))
        }
    }
}
