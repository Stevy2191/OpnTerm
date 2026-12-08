// SPDX-License-Identifier: GPL-3.0-or-later
//! WireGuard networks: the list with each one's status, import from a
//! `.conf` (file or QR code), "Create new", "Add this device to your
//! router", Test, and the Network setting of hosts and the workspace.
//! Same rules and words as the desktop's Settings > Networks. The tunnel
//! runs in the app's own process (no `VpnService`), as on the desktop.

use std::time::{SystemTime, UNIX_EPOCH};

use opnterm_connect::{NetworkStatus, shared_manager};
use opnterm_core::files::bytes_text;
use opnterm_core::ids::{NetworkId, WorkspaceId};
use opnterm_core::inherit::source_label;
use opnterm_core::model::{Host, HostSettings, Inheritable, Protocol};
use opnterm_core::network::{Network, NetworkKey, UseNetwork};
use opnterm_core::order::OrderKey;
use opnterm_state::AppData;
use opnterm_state::account::ago_text;
use opnterm_state::host_draft::effective;
use opnterm_state::networks::{
    USE_CHOICES, UpNetwork, delete_text, network_choices, network_label, network_outcome,
    network_users, networks_line,
};
use opnterm_state::server_flow::qr_modules;
use opnterm_wg::config::{
    FormField, NetworkForm, WgConf, next_address, parse, parse_addresses, peer_block,
};
use opnterm_wg::keys;
use uuid::Uuid;

use crate::core::Core;
use crate::error::MobileError;

/// A host's or the workspace's Network setting.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum NetworkChoice {
    /// Follow the folder, or the workspace default.
    Inherit,
    /// No network: connect directly ("None" on the desktop).
    Direct,
    /// Through this network.
    Through { id: String },
}

/// The colour of a network's status dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NetworkTone {
    Up,
    Busy,
    Stopped,
    Failed,
}

/// A host that uses a network, to test the network with.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NetworkHost {
    pub id: String,
    pub name: String,
}

/// A network as the Networks screen lists it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NetworkInfo {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    /// "away" (only when away) or "always".
    pub use_when: String,
    /// This device has its key for the network.
    pub has_key: bool,
    pub tone: NetworkTone,
    /// "Up · last handshake 2 min ago · 2.5 MB in, 900 bytes out".
    pub status: String,
    /// Up or connecting, so Stop makes sense.
    pub running: bool,
    /// "2 hosts and 1 folder", when anything names it.
    pub used_by: Option<String>,
    /// The hosts that connect through it, for Test.
    pub hosts: Vec<NetworkHost>,
    /// What to say to confirm deleting it.
    pub delete_text: String,
}

/// A "Use this network" choice and the line that explains it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UseChoice {
    /// "away" or "always".
    pub value: String,
    pub label: String,
    pub detail: String,
}

/// What an imported `.conf` holds, shown before it is added.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConfPreview {
    pub endpoint: String,
    /// What the tunnel reaches: "192.168.1.0/24, 10.8.0.0/24".
    pub reaches: String,
    pub has_private_key: bool,
    /// What the file has that is not used, one line each.
    pub ignored: Vec<String>,
}

/// "Create new": what the user typed, from the router's setup page.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NetworkFormInput {
    pub endpoint: String,
    pub public_key: String,
    pub addresses: String,
    pub allowed_ips: String,
    pub dns: String,
}

/// A network just added.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AddedNetwork {
    pub id: String,
    /// This device made its own key, so the router needs to hear about it:
    /// show the device sheet next.
    pub made_key: bool,
}

/// A QR code as dark (true) and light modules, row by row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QrCode {
    pub width: u32,
    pub modules: Vec<bool>,
}

/// "Add this device to your router".
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeviceSheet {
    pub network_name: String,
    pub endpoint: String,
    pub public_key: String,
    /// The key is saved already. Otherwise (a network synced from another
    /// device) the user enters this device's address and saves.
    pub saved: bool,
    /// This device's addresses, when saved.
    pub addresses: String,
    /// A guess at this device's address, as a placeholder.
    pub address_hint: String,
    /// The addresses of the device that set the network up.
    pub network_addresses: String,
    /// Why the typed address cannot be used; `None` while it is empty.
    pub address_error: Option<String>,
    /// The `[Peer]` block for the router, once the address is known.
    pub peer_block: Option<String>,
    pub qr: Option<QrCode>,
}

/// One step of a network's Test.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TestStepInfo {
    pub what: String,
    pub ok: bool,
    /// How long it took, or why it failed.
    pub detail: String,
}

/// A network's status in words, and its dot. `now`: the time to count
/// "last handshake" from. (The desktop's Settings > Networks says the same.)
pub(crate) fn status_text(status: &NetworkStatus, now: SystemTime) -> (NetworkTone, String) {
    let secs = |t: SystemTime| {
        t.duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    };
    match status {
        NetworkStatus::Stopped => (NetworkTone::Stopped, "Stopped".into()),
        NetworkStatus::Handshaking => (NetworkTone::Busy, "Connecting\u{2026}".into()),
        NetworkStatus::Up(stats) => {
            let handshake = match stats.last_handshake {
                Some(t) => format!("last handshake {}", ago_text(secs(now), secs(t))),
                None => "no handshake yet".into(),
            };
            (
                NetworkTone::Up,
                format!(
                    "Up \u{b7} {handshake} \u{b7} {} in, {} out",
                    bytes_text(stats.bytes_in),
                    bytes_text(stats.bytes_out)
                ),
            )
        }
        NetworkStatus::Failed(why) => (NetworkTone::Failed, format!("Failed: {why}")),
    }
}

fn use_value(u: UseNetwork) -> &'static str {
    match u {
        UseNetwork::OnlyWhenAway => "away",
        UseNetwork::Always => "always",
    }
}

fn parse_use(value: &str) -> Result<UseNetwork, MobileError> {
    match value {
        "away" => Ok(UseNetwork::OnlyWhenAway),
        "always" => Ok(UseNetwork::Always),
        other => Err(MobileError::Invalid(format!("unknown choice: {other}"))),
    }
}

fn parse_network_id(id: &str) -> Result<NetworkId, MobileError> {
    Uuid::parse_str(id)
        .map(NetworkId)
        .map_err(|_| MobileError::NotFound)
}

fn choice_of(setting: &Inheritable<Option<NetworkId>>) -> NetworkChoice {
    match setting {
        Inheritable::Inherit => NetworkChoice::Inherit,
        Inheritable::Value(None) => NetworkChoice::Direct,
        Inheritable::Value(Some(id)) => NetworkChoice::Through {
            id: id.0.to_string(),
        },
    }
}

/// The setting for `choice`. An unknown id is an error, so a host is never
/// set to a network that does not exist.
pub(crate) fn setting_of(
    choice: &NetworkChoice,
    networks: &[Network],
) -> Result<Inheritable<Option<NetworkId>>, MobileError> {
    Ok(match choice {
        NetworkChoice::Inherit => Inheritable::Inherit,
        NetworkChoice::Direct => Inheritable::Value(None),
        NetworkChoice::Through { id } => {
            let id = parse_network_id(id)?;
            if !networks.iter().any(|n| n.id == id) {
                return Err(MobileError::NotFound);
            }
            Inheritable::Value(Some(id))
        }
    })
}

pub(crate) fn host_choice(h: &Host) -> NetworkChoice {
    choice_of(&h.settings.network)
}

/// A fresh key for this device. `addresses` empty: the network's.
fn new_key(network: NetworkId) -> NetworkKey {
    NetworkKey {
        network,
        private_key: keys::generate(),
        preshared_key: None,
        addresses: Vec::new(),
    }
}

fn join<T: std::fmt::Display>(items: &[T]) -> String {
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The form's field names, as the screen labels them.
fn field_name(f: FormField) -> &'static str {
    match f {
        FormField::Endpoint => "Router address",
        FormField::PublicKey => "Router public key",
        FormField::Addresses => "This device\u{2019}s address",
        FormField::AllowedIps => "Reaches",
        FormField::Dns => "DNS",
    }
}

fn name_or_error(name: &str) -> Result<String, MobileError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(MobileError::Invalid(
            "Give the network a name, such as Home.".into(),
        ));
    }
    Ok(name.to_string())
}

/// Reads a `.conf` (from a file or a QR code).
fn read_conf(text: &str) -> Result<WgConf, MobileError> {
    parse(text).map_err(|e| MobileError::Invalid(format!("This file cannot be used: {e}.")))
}

/// Shows what a `.conf` (from a file or a QR code) holds, or why it cannot
/// be used.
#[uniffi::export]
pub fn preview_network_conf(text: String) -> Result<ConfPreview, MobileError> {
    let conf = read_conf(&text)?;
    Ok(ConfPreview {
        endpoint: conf.peer.endpoint.clone(),
        reaches: join(&conf.peer.allowed_ips),
        has_private_key: conf.private_key.is_some(),
        ignored: conf.ignored.iter().map(ToString::to_string).collect(),
    })
}

/// The "Use this network" choices.
#[uniffi::export]
pub fn network_use_choices() -> Vec<UseChoice> {
    USE_CHOICES
        .iter()
        .map(|(u, label, detail)| UseChoice {
            value: use_value(*u).into(),
            label: (*label).into(),
            detail: (*detail).into(),
        })
        .collect()
}

impl Core {
    fn find_network(data: &AppData, ws: WorkspaceId, id: &str) -> Result<Network, MobileError> {
        let id = parse_network_id(id)?;
        data.networks(ws)
            .iter()
            .find(|n| n.id == id)
            .cloned()
            .ok_or(MobileError::NotFound)
    }

    /// Saves a new network and this device's key for it.
    fn add_network(&self, name: &str, conf: WgConf) -> Result<AddedNetwork, MobileError> {
        let mut data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let (network, key) = conf.into_network(ws, name);
        // Without a key in the file, this device makes its own; the router
        // then needs to hear about it.
        let made_key = key.is_none();
        let key = key.unwrap_or_else(|| new_key(network.id));
        data.save_network(&network)?;
        data.save_network_key(ws, &key)?;
        Ok(AddedNetwork {
            id: network.id.0.to_string(),
            made_key,
        })
    }

    /// The hosts whose connections go through `network`, by name.
    fn hosts_using(data: &AppData, ws: WorkspaceId, network: NetworkId) -> Vec<NetworkHost> {
        let (Some(snap), Some(w)) = (data.snapshot(ws), data.workspace(ws)) else {
            return Vec::new();
        };
        let mut out: Vec<NetworkHost> = snap
            .hosts
            .iter()
            .filter(|h| effective(h, snap, w).network.value == Some(network))
            .map(|h| NetworkHost {
                id: h.id.0.to_string(),
                name: h.name.clone(),
            })
            .collect();
        out.sort_by_key(|h| h.name.to_lowercase());
        out
    }

    /// A host as the Network picker sees it: the saved one, or a new one
    /// at the top level.
    fn host_for_picker(data: &AppData, ws: WorkspaceId, host_id: Option<&str>) -> Host {
        let saved = host_id
            .and_then(|id| Uuid::parse_str(id).ok())
            .and_then(|uuid| {
                data.snapshot(ws)?
                    .hosts
                    .iter()
                    .find(|h| h.id.0 == uuid)
                    .cloned()
            });
        saved.unwrap_or_else(|| Host {
            id: opnterm_core::ids::HostId::new(),
            workspace: ws,
            folder: None,
            name: String::new(),
            protocol: Protocol::Ssh,
            address: String::new(),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        })
    }
}

#[uniffi::export]
impl Core {
    /// The Local workspace's networks, by name, with their status now.
    pub fn networks(&self) -> Result<Vec<NetworkInfo>, MobileError> {
        let data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let defaults = data.workspace(ws).map(|w| &w.defaults.network);
        let manager = shared_manager();
        let now = SystemTime::now();
        Ok(data
            .networks(ws)
            .iter()
            .map(|n| {
                let status = manager.status(n.id).borrow().clone();
                let (tone, text) = status_text(&status, now);
                let users = network_users(snap, defaults, n.id);
                NetworkInfo {
                    id: n.id.0.to_string(),
                    name: n.name.clone(),
                    endpoint: n.peer.endpoint.clone(),
                    use_when: use_value(n.use_when).into(),
                    has_key: matches!(data.network_key(ws, n.id), Ok(Some(_))),
                    tone,
                    status: text,
                    running: matches!(status, NetworkStatus::Up(_) | NetworkStatus::Handshaking),
                    used_by: users.text(),
                    hosts: Self::hosts_using(&data, ws, n.id),
                    delete_text: delete_text(&n.name, users),
                }
            })
            .collect())
    }

    /// "Home (WG) ↓ 2.5 MB ↑ 900 bytes" while a network is up, else `None`.
    pub fn networks_line(&self) -> Option<String> {
        let data = self.data();
        let ws = Self::unlocked_local(&data).ok()?;
        let manager = shared_manager();
        let up: Vec<UpNetwork> = data
            .networks(ws)
            .iter()
            .filter_map(|n| match &*manager.status(n.id).borrow() {
                NetworkStatus::Up(stats) => Some(UpNetwork {
                    name: n.name.clone(),
                    bytes_in: stats.bytes_in,
                    bytes_out: stats.bytes_out,
                }),
                _ => None,
            })
            .collect();
        networks_line(&up)
    }

    /// Adds a network from a `.conf`'s text (a file or a QR code).
    pub fn import_network(&self, name: String, text: String) -> Result<AddedNetwork, MobileError> {
        let name = name_or_error(&name)?;
        let conf = read_conf(&text)?;
        self.add_network(&name, conf)
    }

    /// Adds a network from the router's details; this device makes its key.
    pub fn create_network(
        &self,
        name: String,
        form: NetworkFormInput,
    ) -> Result<AddedNetwork, MobileError> {
        let name = name_or_error(&name)?;
        let conf = NetworkForm {
            endpoint: form.endpoint,
            public_key: form.public_key,
            addresses: form.addresses,
            allowed_ips: form.allowed_ips,
            dns: form.dns,
        }
        .check()
        .map_err(|(f, why)| MobileError::Invalid(format!("{}: {why}", field_name(f))))?;
        self.add_network(&name, conf)
    }

    /// Sets "Use this network": "away" or "always".
    pub fn set_network_use(&self, id: String, use_when: String) -> Result<(), MobileError> {
        let use_when = parse_use(&use_when)?;
        let mut data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let mut network = Self::find_network(&data, ws, &id)?;
        network.use_when = use_when;
        data.save_network(&network)?;
        Ok(())
    }

    /// Deletes a network and this device's key for it, stopping its tunnel.
    pub fn delete_network(&self, id: String) -> Result<(), MobileError> {
        let nid = parse_network_id(&id)?;
        {
            let mut data = self.data();
            let ws = Self::unlocked_local(&data)?;
            data.delete_network(ws, nid)?;
        }
        self.pending_keys().remove(&nid);
        self.runtime.block_on(shared_manager().stop(nid));
        Ok(())
    }

    /// Stops a network's tunnel. It starts again with the next connection
    /// through it.
    pub fn stop_network(&self, id: String) -> Result<(), MobileError> {
        let nid = parse_network_id(&id)?;
        self.runtime.block_on(shared_manager().stop(nid));
        Ok(())
    }

    /// "Add this device to your router" for a network. Without a saved key
    /// (a network synced from another device) the key made here is kept
    /// until [`Core::save_device`], so the public key stays the same while
    /// the user types `address`. `label` names this device in the block.
    pub fn device_sheet(
        &self,
        id: String,
        address: String,
        label: String,
    ) -> Result<DeviceSheet, MobileError> {
        let (network, saved_key) = {
            let data = self.data();
            let ws = Self::unlocked_local(&data)?;
            let network = Self::find_network(&data, ws, &id)?;
            let key = data.network_key(ws, network.id)?;
            (network, key)
        };
        let saved = saved_key.is_some();
        let key = match saved_key {
            Some(k) => k,
            None => self
                .pending_keys()
                .entry(network.id)
                .or_insert_with(|| new_key(network.id))
                .clone(),
        };
        let public_key = keys::public_key(&key.private_key)
            .map_err(|_| MobileError::Invalid("This device\u{2019}s key is damaged.".into()))?;
        let (key, address_error) = if saved {
            (Some(key), None)
        } else if address.trim().is_empty() {
            (None, None)
        } else {
            match parse_addresses(&address) {
                Ok(addresses) => (Some(NetworkKey { addresses, ..key }), None),
                Err(e) => (None, Some(e)),
            }
        };
        let block = key
            .as_ref()
            .and_then(|k| peer_block(&network, k, &format!("{} (OpnTerm)", label.trim())).ok());
        let qr = block
            .as_ref()
            .and_then(|b| qr_modules(b))
            .map(|(w, m)| QrCode {
                width: w as u32,
                modules: m,
            });
        Ok(DeviceSheet {
            network_name: network.name.clone(),
            endpoint: network.peer.endpoint.clone(),
            public_key,
            saved,
            addresses: key
                .as_ref()
                .filter(|_| saved)
                .map_or(String::new(), |k| join(k.addresses(&network))),
            address_hint: network
                .addresses
                .first()
                .and_then(next_address)
                .map_or("10.8.0.3/32".to_string(), |a| a.to_string()),
            network_addresses: join(&network.addresses),
            address_error,
            peer_block: block.map(|b| b.to_string()),
            qr,
        })
    }

    /// Saves the key [`Core::device_sheet`] made, with this device's
    /// address inside the tunnel.
    pub fn save_device(&self, id: String, address: String) -> Result<(), MobileError> {
        let addresses = parse_addresses(&address).map_err(MobileError::Invalid)?;
        let nid = parse_network_id(&id)?;
        let mut data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let network = Self::find_network(&data, ws, &id)?;
        if data.network_key(ws, nid)?.is_some() {
            return Ok(());
        }
        let key = self
            .pending_keys()
            .get(&nid)
            .cloned()
            .unwrap_or_else(|| new_key(network.id));
        data.save_network_key(ws, &NetworkKey { addresses, ..key })?;
        self.pending_keys().remove(&nid);
        Ok(())
    }

    /// Tests a network: this device's key, the handshake, then (with
    /// `host_id`) a connection to that host through it. Blocks until done.
    pub fn test_network(
        &self,
        id: String,
        host_id: Option<String>,
    ) -> Result<Vec<TestStepInfo>, MobileError> {
        let (network, key, host) = {
            let data = self.data();
            let ws = Self::unlocked_local(&data)?;
            let network = Self::find_network(&data, ws, &id)?;
            let key = data.network_key(ws, network.id)?;
            let host = match host_id {
                None => None,
                Some(h) => {
                    let uuid = Uuid::parse_str(&h).map_err(|_| MobileError::NotFound)?;
                    let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
                    let host = snap
                        .hosts
                        .iter()
                        .find(|x| x.id.0 == uuid)
                        .ok_or(MobileError::NotFound)?;
                    Some((
                        host.address.clone(),
                        host.port.or(host.protocol.default_port()).unwrap_or(22),
                    ))
                }
            };
            (network, key, host)
        };
        let mut steps = Vec::new();
        self.runtime.block_on(opnterm_connect::test_network(
            &shared_manager(),
            &network,
            key.as_ref(),
            host.as_ref().map(|(a, p)| (a.as_str(), *p)),
            |s| {
                steps.push(TestStepInfo {
                    what: s.what,
                    ok: s.result.is_ok(),
                    detail: match s.result {
                        Ok(t) | Err(t) => t,
                    },
                })
            },
        ));
        Ok(steps)
    }

    /// The workspace's Network default (hosts and folders that inherit
    /// use it): `Direct` or `Through`.
    pub fn workspace_network(&self) -> Result<NetworkChoice, MobileError> {
        let data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let w = data.workspace(ws).ok_or(MobileError::Locked)?;
        Ok(match choice_of(&w.defaults.network) {
            // The workspace has nothing to inherit from: the app default.
            NetworkChoice::Inherit => NetworkChoice::Direct,
            c => c,
        })
    }

    pub fn set_workspace_network(&self, choice: NetworkChoice) -> Result<(), MobileError> {
        let mut data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let setting = match setting_of(&choice, data.networks(ws))? {
            Inheritable::Inherit => Inheritable::Value(None),
            s => s,
        };
        let mut defaults = data
            .workspace(ws)
            .ok_or(MobileError::Locked)?
            .defaults
            .clone();
        defaults.network = setting;
        data.save_workspace_defaults(ws, &defaults)?;
        Ok(())
    }

    /// The host editor's Network choices: "Inherit: …", "None", then each
    /// network. `host_id`: the host being edited, `None` for a new one.
    pub fn host_network_choices(
        &self,
        host_id: Option<String>,
    ) -> Result<Vec<NetworkPick>, MobileError> {
        let data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let w = data.workspace(ws).ok_or(MobileError::Locked)?;
        let mut host = Self::host_for_picker(&data, ws, host_id.as_deref());
        host.settings.network = Inheritable::Inherit;
        let e = effective(&host, snap, w);
        let mut out = vec![NetworkPick {
            label: format!(
                "Inherit: {} ({})",
                network_label(e.network.value, &snap.networks),
                source_label(&e.network.source, &snap.folders)
            ),
            choice: NetworkChoice::Inherit,
        }];
        out.extend(
            network_choices(&snap.networks)
                .into_iter()
                .map(|(label, id)| NetworkPick {
                    label,
                    choice: choice_of(&Inheritable::Value(id)),
                }),
        );
        Ok(out)
    }

    /// What `choice` does for the host, under the picker.
    pub fn host_network_outcome(
        &self,
        host_id: Option<String>,
        choice: NetworkChoice,
    ) -> Result<String, MobileError> {
        let data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let w = data.workspace(ws).ok_or(MobileError::Locked)?;
        let mut host = Self::host_for_picker(&data, ws, host_id.as_deref());
        host.settings.network = setting_of(&choice, &snap.networks)?;
        Ok(network_outcome(&effective(&host, snap, w), &snap.networks))
    }
}

/// One entry of the host editor's Network picker.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NetworkPick {
    pub label: String,
    pub choice: NetworkChoice,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::HostInput;
    use std::sync::Arc;
    use std::time::Duration;

    const PUBLIC: &str = "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=";

    fn core() -> (tempfile::TempDir, Arc<Core>) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        core.create_vault("correct horse".into()).unwrap();
        (dir, core)
    }

    fn conf(private: Option<&str>) -> String {
        let key = private.map_or(String::new(), |k| format!("PrivateKey = {k}\n"));
        format!(
            "[Interface]\n{key}Address = 10.8.0.2/32\nPostUp = iptables -A FORWARD\n\n\
             [Peer]\nPublicKey = {PUBLIC}\nEndpoint = vpn.example.net:51820\n\
             AllowedIPs = 192.168.1.0/24\n"
        )
    }

    fn form() -> NetworkFormInput {
        NetworkFormInput {
            endpoint: "vpn.example.net:51820".into(),
            public_key: PUBLIC.into(),
            addresses: "10.8.0.2/32".into(),
            allowed_ips: "192.168.1.0/24".into(),
            dns: String::new(),
        }
    }

    fn host(core: &Core, network: NetworkChoice) -> String {
        core.save_host(HostInput {
            id: None,
            name: "nas".into(),
            address: "192.168.1.10".into(),
            port: None,
            protocol: "ssh".into(),
            username: "admin".into(),
            password: None,
            network,
            workspace_id: None,
            tmux: None,
            private_key: None,
            key_passphrase: None,
            jump_host_id: None,
            on_server: None,
            about: None,
            credential_id: None,
            sections: None,
        })
        .unwrap()
    }

    #[test]
    fn preview_shows_what_a_file_holds() {
        let p = preview_network_conf(conf(None)).unwrap();
        assert_eq!(p.endpoint, "vpn.example.net:51820");
        assert_eq!(p.reaches, "192.168.1.0/24");
        assert!(!p.has_private_key);
        assert_eq!(p.ignored, vec!["PostUp (line 3): not used"]);
        assert!(
            matches!(preview_network_conf("hello".into()), Err(MobileError::Invalid(m)) if m.starts_with("This file cannot be used"))
        );
    }

    #[test]
    fn import_with_and_without_a_key() {
        let (_d, core) = core();
        let private = keys::generate();
        let with = core
            .import_network("Home".into(), conf(Some(private.expose())))
            .unwrap();
        assert!(!with.made_key);
        let without = core.import_network("Office".into(), conf(None)).unwrap();
        assert!(without.made_key);
        let list = core.networks().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|n| n.has_key && n.status == "Stopped"));
        assert!(list.iter().all(|n| n.use_when == "away" && !n.running));
        assert!(core.import_network(" ".into(), conf(None)).is_err());
        assert_eq!(core.networks_line(), None);
    }

    #[test]
    fn create_reports_the_field_that_is_wrong() {
        let (_d, core) = core();
        let bad = NetworkFormInput {
            public_key: "nope".into(),
            ..form()
        };
        assert!(
            matches!(core.create_network("Home".into(), bad), Err(MobileError::Invalid(m)) if m.starts_with("Router public key:"))
        );
        let added = core.create_network("Home".into(), form()).unwrap();
        assert!(added.made_key);
        let sheet = core
            .device_sheet(added.id.clone(), String::new(), "Pixel".into())
            .unwrap();
        assert!(sheet.saved);
        assert_eq!(sheet.addresses, "10.8.0.2/32");
        let block = sheet.peer_block.unwrap();
        assert!(block.contains("# Pixel (OpnTerm)"));
        assert!(block.contains("AllowedIPs = 10.8.0.2/32"));
        assert!(sheet.qr.is_some());
    }

    #[test]
    fn a_device_without_a_key_keeps_one_until_saved() {
        let (_d, core) = core();
        let added = core.create_network("Home".into(), form()).unwrap();
        // As if synced from another device: drop this device's key.
        {
            let mut data = core.data();
            let ws = Core::unlocked_local(&data).unwrap();
            let id = parse_network_id(&added.id).unwrap();
            let network = data.networks(ws)[0].clone();
            data.delete_network(ws, id).unwrap();
            data.save_network(&network).unwrap();
        }
        assert!(!core.networks().unwrap()[0].has_key);
        let first = core
            .device_sheet(added.id.clone(), String::new(), "Pixel".into())
            .unwrap();
        assert!(!first.saved && first.peer_block.is_none());
        assert_eq!(first.address_hint, "10.8.0.3/32");
        let typed = core
            .device_sheet(added.id.clone(), "10.8.0.7".into(), "Pixel".into())
            .unwrap();
        assert_eq!(typed.public_key, first.public_key);
        assert!(
            typed
                .peer_block
                .unwrap()
                .contains("AllowedIPs = 10.8.0.7/32")
        );
        let wrong = core
            .device_sheet(added.id.clone(), "ten".into(), "Pixel".into())
            .unwrap();
        assert!(wrong.address_error.is_some());
        assert!(core.save_device(added.id.clone(), "ten".into()).is_err());
        core.save_device(added.id.clone(), "10.8.0.7".into())
            .unwrap();
        let saved = core
            .device_sheet(added.id, String::new(), "Pixel".into())
            .unwrap();
        assert!(saved.saved);
        assert_eq!(saved.public_key, first.public_key);
        assert_eq!(saved.addresses, "10.8.0.7/32");
    }

    #[test]
    fn hosts_and_the_workspace_choose_a_network() {
        let (_d, core) = core();
        let added = core.create_network("Home".into(), form()).unwrap();
        let through = NetworkChoice::Through {
            id: added.id.clone(),
        };
        let nas = host(&core, through.clone());
        host(&core, NetworkChoice::Inherit);
        let h = core.hosts().unwrap();
        assert_eq!(h.iter().filter(|h| h.network == through).count(), 1);
        let n = &core.networks().unwrap()[0];
        assert_eq!(n.used_by.as_deref(), Some("1 host"));
        assert_eq!(n.hosts.len(), 1);
        assert_eq!(n.hosts[0].id, nas);

        assert_eq!(core.workspace_network().unwrap(), NetworkChoice::Direct);
        core.set_workspace_network(through.clone()).unwrap();
        assert_eq!(core.workspace_network().unwrap(), through);
        let n = &core.networks().unwrap()[0];
        assert_eq!(
            n.used_by.as_deref(),
            Some("1 host and the workspace default")
        );
        assert_eq!(n.hosts.len(), 2);

        let picks = core.host_network_choices(None).unwrap();
        let labels: Vec<&str> = picks.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels[1..], ["None", "Home"]);
        assert!(labels[0].starts_with("Inherit: Home"));
        assert!(
            core.host_network_outcome(Some(nas.clone()), through.clone())
                .unwrap()
                .contains("Home")
        );
        assert_eq!(
            core.host_network_outcome(Some(nas), NetworkChoice::Direct)
                .unwrap(),
            "Connects without a network."
        );
        let unknown = NetworkChoice::Through {
            id: Uuid::new_v4().to_string(),
        };
        assert!(core.set_workspace_network(unknown).is_err());

        core.set_network_use(added.id.clone(), "always".into())
            .unwrap();
        assert_eq!(core.networks().unwrap()[0].use_when, "always");
        core.delete_network(added.id).unwrap();
        assert!(core.networks().unwrap().is_empty());
    }

    #[test]
    fn test_without_a_key_stops_at_the_key() {
        let (_d, core) = core();
        let added = core.create_network("Home".into(), form()).unwrap();
        {
            let mut data = core.data();
            let ws = Core::unlocked_local(&data).unwrap();
            let network = data.networks(ws)[0].clone();
            data.delete_network(ws, network.id).unwrap();
            data.save_network(&network).unwrap();
        }
        let steps = core.test_network(added.id, None).unwrap();
        assert_eq!(steps.len(), 1);
        assert!(!steps[0].ok);
    }

    #[test]
    fn status_in_words() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let up = NetworkStatus::Up(opnterm_connect::network::TunnelStats {
            last_handshake: Some(now - Duration::from_secs(150)),
            bytes_in: 2_500_000,
            bytes_out: 900,
        });
        assert_eq!(
            status_text(&up, now),
            (
                NetworkTone::Up,
                "Up \u{b7} last handshake 2 min ago \u{b7} 2.5 MB in, 900 bytes out".into()
            )
        );
        assert_eq!(
            status_text(&NetworkStatus::Handshaking, now).0,
            NetworkTone::Busy
        );
    }
}
