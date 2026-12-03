// SPDX-License-Identifier: GPL-3.0-or-later
//! Remembered networks and their devices (Discovery part 5), kept apart
//! from the store and the UI so it can be tested:
//!
//! - **Networks** ([`match_network`]): a scanned network is known by its
//!   subnet and its gateway's MAC address, with the Wi-Fi name to help
//!   when the MAC is not known this time. A different gateway on the same
//!   subnet is a different network. The user can name it
//!   ([`clean_user_name`]).
//! - **Devices** ([`Inventory`]): per network, keyed by the part 4
//!   [`DeviceKey`] (a MAC only while no other device shows it), with first
//!   and last seen, the addresses it had, the names, types and open ports
//!   seen, and the user's own name, type and notes.
//! - **After a scan** ([`Inventory::apply_scan`]): which devices are New,
//!   which Changed (address, name, ports) and which are Gone, and a
//!   [`ScanSummary`]. A device counts as gone only when the scan covered
//!   its address, so scanning part of a network does not lose the rest.
//!
//! Records are stored as JSON by `opnterm_core::discovery_store`; unknown
//! fields are ignored and missing ones take their defaults, so other
//! versions of the app can read each other's records.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;

use opnterm_core::discovery_store::{DiscoveryDb, NetworkRow};
use opnterm_core::store::StoreError;
use serde::{Deserialize, Serialize};

use crate::device_kind::{DeviceKey, DeviceKind, DeviceOverride, DeviceOverrides};
pub use crate::device_kind::{clean_user_name, clean_user_notes};
use crate::discovery::{DiscoveredDevice, device_id, mac_counts};

/// Addresses remembered per device, the most recent kept.
pub const MAX_IP_HISTORY: usize = 16;
/// Names remembered per device, the most recent kept.
pub const MAX_NAMES_SEEN: usize = 16;
/// Guessed types remembered per device, the most recent kept.
pub const MAX_KINDS_SEEN: usize = 8;
/// Open ports remembered per device.
pub const MAX_PORTS_SEEN: usize = 256;

// --- Networks -----------------------------------------------------------

/// The network a scan ran on, as the store compares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeenNetwork<'a> {
    /// `192.168.1.0/24`.
    pub subnet: &'a str,
    /// The gateway's MAC address, when known (any case).
    pub gateway_mac: Option<&'a str>,
    pub wifi: Option<&'a str>,
}

/// Which remembered network a scan ran on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkMatch {
    /// This one.
    Known(i64),
    /// None of them: remember it as a new network.
    New,
    /// Several could be it and nothing tells them apart (the gateway's MAC
    /// was not learned this time). Nothing is remembered for this scan.
    Unsure,
}

fn same_text(a: Option<&str>, b: Option<&str>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
}

/// The Wi-Fi names do not tell the networks apart (one is unknown, or
/// they are the same).
fn wifi_fits(row: &NetworkRow, seen: &SeenNetwork) -> bool {
    row.wifi.is_none() || seen.wifi.is_none() || row.wifi.as_deref() == seen.wifi
}

/// Which of `rows` the network `seen` is:
///
/// - With the gateway's MAC: the network with this subnet and MAC; else
///   the only one with this subnet, no MAC yet and no other Wi-Fi name
///   (the MAC was not learned when it was first scanned); else new.
/// - Without it (no gateway, or the neighbour table lacked it): the only
///   network with this subnet and this Wi-Fi name, else the only one with
///   this subnet that fits; new when none does, unsure when several do,
///   or when the only one has a gateway MAC and no Wi-Fi name confirms it.
pub fn match_network(rows: &[NetworkRow], seen: &SeenNetwork) -> NetworkMatch {
    let on_subnet: Vec<&NetworkRow> = rows.iter().filter(|r| r.subnet == seen.subnet).collect();
    if let Some(mac) = seen.gateway_mac {
        if let Some(r) = on_subnet
            .iter()
            .find(|r| same_text(r.gateway_mac.as_deref(), Some(mac)))
        {
            return NetworkMatch::Known(r.id);
        }
        let open: Vec<&&NetworkRow> = on_subnet
            .iter()
            .filter(|r| r.gateway_mac.is_none() && wifi_fits(r, seen))
            .collect();
        return match open.as_slice() {
            [r] => NetworkMatch::Known(r.id),
            _ => NetworkMatch::New,
        };
    }
    if seen.wifi.is_some() {
        let same_wifi: Vec<&&NetworkRow> = on_subnet
            .iter()
            .filter(|r| r.wifi.as_deref() == seen.wifi)
            .collect();
        match same_wifi.as_slice() {
            [r] => return NetworkMatch::Known(r.id),
            [] => {}
            _ => return NetworkMatch::Unsure,
        }
    }
    let fits: Vec<&&NetworkRow> = on_subnet.iter().filter(|r| wifi_fits(r, seen)).collect();
    match fits.as_slice() {
        [] => NetworkMatch::New,
        [r] if r.gateway_mac.is_none() => NetworkMatch::Known(r.id),
        _ => NetworkMatch::Unsure,
    }
}

/// How a network is shown: the user's name, else its Wi-Fi name, else its
/// subnet.
pub fn network_label(row: &NetworkRow) -> String {
    row.name
        .clone()
        .or_else(|| row.wifi.clone())
        .unwrap_or_else(|| row.subnet.clone())
}

// --- Devices ------------------------------------------------------------

/// An address a device had, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenIp {
    pub ip: Ipv4Addr,
    /// Unix ms.
    pub first_seen: i64,
    pub last_seen: i64,
}

/// What is remembered about one device of a network.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RememberedDevice {
    /// Unix ms.
    pub first_seen: i64,
    pub last_seen: i64,
    /// Its addresses, oldest first; the last is the current one.
    pub ips: Vec<SeenIp>,
    pub mac: Option<String>,
    pub vendor: Option<String>,
    /// Its best name at the last scan that found one.
    pub name: Option<String>,
    /// Every name it has had, oldest first.
    pub names: Vec<String>,
    /// Every type it was guessed to be ([`DeviceKind::key`]), oldest first.
    pub kinds: Vec<String>,
    /// Its open ports, ascending, as last seen.
    pub ports: Vec<u16>,
    /// The user's own name, type ([`DeviceKind::key`]) and notes.
    pub user_name: Option<String>,
    pub user_kind: Option<String>,
    pub notes: Option<String>,
}

impl RememberedDevice {
    /// Its current address.
    pub fn ip(&self) -> Option<Ipv4Addr> {
        self.ips.last().map(|s| s.ip)
    }

    /// How it is shown when gone: the user's name, its name, its address.
    pub fn title(&self) -> String {
        self.user_name
            .clone()
            .or_else(|| self.name.clone())
            .or_else(|| self.ip().map(|i| i.to_string()))
            .unwrap_or_default()
    }

    /// The user's name, type and notes.
    pub fn user(&self) -> DeviceOverride {
        DeviceOverride {
            name: self.user_name.clone(),
            kind: self.user_kind.as_deref().and_then(DeviceKind::from_key),
            notes: self.notes.clone(),
        }
    }

    fn set_user(&mut self, o: &DeviceOverride) {
        self.user_name = o.name.clone();
        self.user_kind = o.kind.map(|k| k.key().to_string());
        self.notes = o.notes.clone();
    }

    /// Records the device as this scan found it.
    fn update(&mut self, d: &DiscoveredDevice, probed: &[u16], now: i64) {
        self.last_seen = self.last_seen.max(now);
        let ip = d.ip();
        match self.ips.iter().position(|s| s.ip == ip) {
            // Back at an address it had before: it becomes the current one.
            Some(i) => {
                let mut s = self.ips.remove(i);
                s.last_seen = s.last_seen.max(now);
                self.ips.push(s);
            }
            None => self.ips.push(SeenIp {
                ip,
                first_seen: now,
                last_seen: now,
            }),
        }
        cap_front(&mut self.ips, MAX_IP_HISTORY);
        if let Some(m) = d.mac.as_deref() {
            self.mac = Some(m.trim().to_ascii_lowercase());
        }
        if d.vendor.is_some() {
            self.vendor = d.vendor.clone();
        }
        if let Some(n) = d.name.as_deref() {
            self.name = Some(n.to_string());
            remember(&mut self.names, n, MAX_NAMES_SEEN);
        }
        if d.guess.kind != DeviceKind::Unknown {
            remember(&mut self.kinds, d.guess.kind.key(), MAX_KINDS_SEEN);
        }
        self.ports = ports_now(&self.ports, &d.open_ports, probed);
    }
}

/// Drops the oldest entries past `max`.
fn cap_front<T>(v: &mut Vec<T>, max: usize) {
    if v.len() > max {
        v.drain(..v.len() - max);
    }
}

/// Adds `s` as the most recent of `list` (moving it there when present).
fn remember(list: &mut Vec<String>, s: &str, max: usize) {
    list.retain(|x| x != s);
    list.push(s.to_string());
    cap_front(list, max);
}

/// The open ports after a scan: those open now, and those open before
/// that this scan did not try (empty `probed`: it is not known, so none
/// are taken as closed).
fn ports_now(before: &[u16], open: &[u16], probed: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = before
        .iter()
        .copied()
        .filter(|p| !probed.is_empty() && !probed.contains(p))
        .chain(open.iter().copied())
        .collect();
    if probed.is_empty() {
        out.extend(before.iter().copied());
    }
    out.sort_unstable();
    out.dedup();
    out.truncate(MAX_PORTS_SEEN);
    out
}

/// What changed about a device since the last scan that found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// It has a new address; this was its previous one.
    Ip(Ipv4Addr),
    /// Its name changed from this.
    Name(String),
    /// Ports open now that were not.
    PortsOpened(Vec<u16>),
    /// Ports this scan tried and found closed that were open.
    PortsClosed(Vec<u16>),
}

/// A device of this scan, compared with what was remembered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceStatus {
    /// Never seen on this network.
    New,
    /// Seen before, with these changes.
    Changed(Vec<Change>),
    /// Seen before, nothing changed.
    Known,
}

/// A remembered device this scan did not find, though it covered its
/// address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoneDevice {
    /// Its key in the store.
    pub key: String,
    pub title: String,
    pub ip: Option<Ipv4Addr>,
    pub mac: Option<String>,
    pub last_seen: i64,
}

/// "3 new, 1 gone".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanSummary {
    pub new: usize,
    pub changed: usize,
    pub gone: usize,
    /// The network had no remembered devices: everything is new.
    pub first_scan: bool,
}

impl ScanSummary {
    /// The line shown after a scan.
    pub fn text(&self) -> String {
        if self.first_scan {
            return match self.new {
                0 => "No devices found".to_string(),
                1 => "First scan of this network: 1 device remembered".to_string(),
                n => format!("First scan of this network: {n} devices remembered"),
            };
        }
        let parts: Vec<String> = [
            (self.new, "new"),
            (self.changed, "changed"),
            (self.gone, "gone"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, w)| format!("{n} {w}"))
        .collect();
        if parts.is_empty() {
            "No changes since the last scan".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// What [`Inventory::apply_scan`] found, and what to store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// One per device of the scan, in its order.
    pub statuses: Vec<DeviceStatus>,
    pub gone: Vec<GoneDevice>,
    pub summary: ScanSummary,
    /// Keys whose records to write (`DiscoveryDb::save_scan`'s `devices`):
    /// first one per device of the scan, in its order (each device's key
    /// in the inventory), then none other.
    pub write: Vec<String>,
    /// Keys to drop: records that moved to a better key.
    pub removed: Vec<String>,
}

/// How strong a key is: a MAC of its own beats a shared MAC with an
/// address, which beats an address alone.
fn strength(k: &DeviceKey) -> u8 {
    match k {
        DeviceKey::Mac(_) => 2,
        DeviceKey::MacIp(..) => 1,
        DeviceKey::Ip(_) => 0,
    }
}

/// One network's remembered devices, by store key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    devices: HashMap<String, RememberedDevice>,
}

impl Inventory {
    /// From the store's rows (`DiscoveryDb::devices`). Rows whose key is
    /// not a [`DeviceKey`] are left out.
    pub fn from_rows(rows: Vec<(String, RememberedDevice)>) -> Inventory {
        Inventory {
            devices: rows
                .into_iter()
                .filter(|(k, _)| DeviceKey::from_store(k).is_some())
                .collect(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&RememberedDevice> {
        self.devices.get(key)
    }

    pub fn len(&self) -> usize {
        self.devices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    /// Every device, by key.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &RememberedDevice)> {
        self.devices.iter()
    }

    /// The user's names, types and notes, for the Discovery table.
    pub fn overrides(&self) -> DeviceOverrides {
        let mut o = DeviceOverrides::default();
        for (k, d) in &self.devices {
            if let Some(key) = DeviceKey::from_store(k) {
                o.insert(key, d.user());
            }
        }
        o
    }

    /// Stores the user's name, type and notes from `overrides` in the
    /// records of `devices` (after the user edited one). Returns the keys
    /// to write; devices not remembered are left out (their override lasts
    /// for the session).
    pub fn take_overrides(
        &mut self,
        devices: &[DiscoveredDevice],
        overrides: &DeviceOverrides,
    ) -> Vec<String> {
        let counts = mac_counts(devices);
        let mut write = Vec::new();
        for d in devices {
            let key = DeviceKey::of(device_id(d, &counts));
            let k = key.to_store();
            let Some(rec) = self.devices.get_mut(&k) else {
                continue;
            };
            let o = overrides.get_key(&key).cloned().unwrap_or_default();
            if rec.user() != o {
                rec.set_user(&o);
                write.push(k);
            }
        }
        write
    }

    /// The remembered record a device of this scan is, if any: its own
    /// key first (`exact`), then (not `exact`) the weaker or stronger keys
    /// it may have been stored under before.
    fn find(&self, key: &DeviceKey, d: &DiscoveredDevice, exact: bool) -> Option<String> {
        let ip = d.ip();
        let k = key.to_store();
        if exact {
            return self.devices.contains_key(&k).then_some(k);
        }
        let is_at = |k: &str, want_no_mac: bool| {
            self.devices
                .get(k)
                .is_some_and(|r| r.ip() == Some(ip) && (!want_no_mac || r.mac.is_none()))
        };
        let try_keys: Vec<(DeviceKey, bool)> = match key {
            // Stored with a shared MAC, or by address before its MAC was
            // learned.
            DeviceKey::Mac(m) => vec![
                (DeviceKey::MacIp(m.clone(), ip), false),
                (DeviceKey::Ip(ip), true),
            ],
            // Its MAC became shared: its old record if it is at the same
            // address.
            DeviceKey::MacIp(m, _) => vec![
                (DeviceKey::Mac(m.clone()), false),
                (DeviceKey::Ip(ip), true),
            ],
            DeviceKey::Ip(_) => Vec::new(),
        };
        for (k, no_mac) in try_keys {
            let k = k.to_store();
            let fits = match DeviceKey::from_store(&k) {
                Some(DeviceKey::MacIp(..)) => self.devices.contains_key(&k),
                _ => is_at(&k, no_mac),
            };
            if fits {
                return Some(k);
            }
        }
        // No MAC this time (the neighbour table missed it): the device
        // remembered at this address.
        if matches!(key, DeviceKey::Ip(_)) {
            let mut at: Vec<&String> = self
                .devices
                .iter()
                .filter(|(_, r)| r.ip() == Some(ip))
                .map(|(k, _)| k)
                .collect();
            at.sort();
            return at.first().map(|k| (*k).clone());
        }
        None
    }

    /// Compares a finished scan with what is remembered and records it:
    /// `devices` are what the scan found, `scanned` tells which addresses
    /// it covered and `probed` the ports it tried (empty: not known).
    /// Returns each device's status, the devices gone, a summary, and the
    /// keys to store (with [`Inventory::get`]).
    pub fn apply_scan(
        &mut self,
        devices: &[DiscoveredDevice],
        scanned: impl Fn(Ipv4Addr) -> bool,
        probed: &[u16],
        now: i64,
    ) -> ScanReport {
        let first_scan = self.devices.is_empty();
        let counts = mac_counts(devices);
        let keys: Vec<DeviceKey> = devices
            .iter()
            .map(|d| DeviceKey::of(device_id(d, &counts)))
            .collect();

        // Which record each device is: exact keys first, so a looser match
        // cannot take a record another device owns.
        let mut matched: Vec<Option<String>> = vec![None; devices.len()];
        let mut used: HashSet<String> = HashSet::new();
        for exact in [true, false] {
            // Stronger keys choose first.
            let mut order: Vec<usize> = (0..devices.len()).collect();
            order.sort_by_key(|&i| std::cmp::Reverse(strength(&keys[i])));
            for i in order {
                if matched[i].is_some() {
                    continue;
                }
                if let Some(k) = self.find(&keys[i], &devices[i], exact)
                    && !used.contains(&k)
                {
                    used.insert(k.clone());
                    matched[i] = Some(k);
                }
            }
        }

        let mut report = ScanReport::default();
        for (i, d) in devices.iter().enumerate() {
            let own = keys[i].to_store();
            let status = match &matched[i] {
                None => {
                    let mut rec = RememberedDevice {
                        first_seen: now,
                        ..Default::default()
                    };
                    rec.update(d, probed, now);
                    self.devices.insert(own.clone(), rec);
                    report.write.push(own);
                    DeviceStatus::New
                }
                Some(k) => {
                    let mut rec = self.devices.remove(k).unwrap_or_default();
                    let changes = changes(&rec, d, probed);
                    rec.update(d, probed, now);
                    // A record moves to the device's key, unless that would
                    // lose its MAC (no MAC learned this time).
                    let old = DeviceKey::from_store(k);
                    let keep_old = matches!(keys[i], DeviceKey::Ip(_))
                        && old.as_ref().is_some_and(|o| strength(o) > 0);
                    let to = if keep_old { k.clone() } else { own };
                    if &to != k {
                        report.removed.push(k.clone());
                    }
                    self.devices.insert(to.clone(), rec);
                    report.write.push(to);
                    if changes.is_empty() {
                        DeviceStatus::Known
                    } else {
                        DeviceStatus::Changed(changes)
                    }
                }
            };
            report.statuses.push(status);
        }

        // Remembered devices the scan should have found and did not.
        let seen: HashSet<&String> = report.write.iter().collect();
        let mut gone: Vec<GoneDevice> = self
            .devices
            .iter()
            .filter(|(k, _)| !seen.contains(k))
            .filter(|(_, r)| r.ip().is_some_and(&scanned))
            .map(|(k, r)| GoneDevice {
                key: k.clone(),
                title: r.title(),
                ip: r.ip(),
                mac: r.mac.clone(),
                last_seen: r.last_seen,
            })
            .collect();
        gone.sort_by_key(|g| (g.ip, g.key.clone()));
        report.gone = gone;

        report.summary = ScanSummary {
            new: count(&report.statuses, |s| matches!(s, DeviceStatus::New)),
            changed: count(&report.statuses, |s| matches!(s, DeviceStatus::Changed(_))),
            gone: report.gone.len(),
            first_scan,
        };
        report
    }

    /// Forgets one device (the user removed it from the network's list).
    /// Returns whether it was remembered.
    pub fn forget(&mut self, key: &str) -> bool {
        self.devices.remove(key).is_some()
    }
}

fn count(statuses: &[DeviceStatus], f: impl Fn(&DeviceStatus) -> bool) -> usize {
    statuses.iter().filter(|s| f(s)).count()
}

/// What is different about `d` from what `rec` remembers.
fn changes(rec: &RememberedDevice, d: &DiscoveredDevice, probed: &[u16]) -> Vec<Change> {
    let mut out = Vec::new();
    if let Some(old) = rec.ip()
        && old != d.ip()
    {
        out.push(Change::Ip(old));
    }
    if let (Some(old), Some(new)) = (rec.name.as_deref(), d.name.as_deref())
        && old != new
    {
        out.push(Change::Name(old.to_string()));
    }
    let opened: Vec<u16> = d
        .open_ports
        .iter()
        .copied()
        .filter(|p| !rec.ports.contains(p))
        .collect();
    if !opened.is_empty() {
        out.push(Change::PortsOpened(opened));
    }
    let closed: Vec<u16> = rec
        .ports
        .iter()
        .copied()
        .filter(|p| probed.contains(p) && !d.open_ports.contains(p))
        .collect();
    if !closed.is_empty() {
        out.push(Change::PortsClosed(closed));
    }
    out
}

/// A change, for the details pane: "New address (was 192.168.1.20)".
pub fn change_text(c: &Change) -> String {
    fn ports(p: &[u16]) -> String {
        p.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")
    }
    match c {
        Change::Ip(old) => format!("New address (was {old})"),
        Change::Name(old) => format!("New name (was {old})"),
        Change::PortsOpened(p) if p.len() == 1 => format!("Port {} opened", p[0]),
        Change::PortsOpened(p) => format!("Ports {} opened", ports(p)),
        Change::PortsClosed(p) if p.len() == 1 => format!("Port {} closed", p[0]),
        Change::PortsClosed(p) => format!("Ports {} closed", ports(p)),
    }
}

// --- Saving a scan --------------------------------------------------------

/// A scan saved to its network's inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remembered {
    /// The network, as stored after the scan.
    pub network: NetworkRow,
    pub inventory: Inventory,
    pub report: ScanReport,
}

/// Saves a finished scan of the network `seen` (blocking: run it off the
/// UI thread): the network is recognised or remembered as new, its
/// devices compared with `devices` ([`Inventory::apply_scan`]) and stored
/// in one transaction. `None` when the network cannot be told apart from
/// another ([`NetworkMatch::Unsure`]): nothing is saved.
pub fn remember_scan(
    db: &DiscoveryDb,
    seen: &SeenNetwork,
    devices: &[DiscoveredDevice],
    scanned: impl Fn(Ipv4Addr) -> bool,
    probed: &[u16],
    now: i64,
) -> Result<Option<Remembered>, StoreError> {
    let gateway_mac = seen.gateway_mac.map(str::to_ascii_lowercase);
    let id = match match_network(&db.networks()?, seen) {
        NetworkMatch::Known(id) => id,
        NetworkMatch::New => db.add_network(seen.subnet, gateway_mac.as_deref(), seen.wifi, now)?,
        NetworkMatch::Unsure => return Ok(None),
    };
    let mut inventory = Inventory::from_rows(db.devices(id)?);
    let report = inventory.apply_scan(devices, scanned, probed, now);
    let rows: Vec<(String, &RememberedDevice)> = report
        .write
        .iter()
        .filter_map(|k| inventory.get(k).map(|d| (k.clone(), d)))
        .collect();
    db.save_scan(
        id,
        gateway_mac.as_deref(),
        seen.wifi,
        now,
        &rows,
        &report.removed,
    )?;
    let network = db
        .network(id)?
        .ok_or_else(|| StoreError::Corrupt("the network was cleared during the scan".into()))?;
    Ok(Some(Remembered {
        network,
        inventory,
        report,
    }))
}

/// The records of `keys`, to hand to [`save_devices`].
pub fn rows_of(inventory: &Inventory, keys: &[String]) -> Vec<(String, RememberedDevice)> {
    keys.iter()
        .filter_map(|k| inventory.get(k).map(|d| (k.clone(), d.clone())))
        .collect()
}

/// Saves device records (after the user edited a device), blocking.
pub fn save_devices(
    db: &DiscoveryDb,
    network: i64,
    rows: &[(String, RememberedDevice)],
) -> Result<(), StoreError> {
    for (k, d) in rows {
        db.save_device(network, k, d)?;
    }
    Ok(())
}

/// A gone device as a row of the Discovery table: what was remembered
/// about it, at its last address, not answering.
pub fn gone_row(rec: &RememberedDevice, ip: Ipv4Addr) -> DiscoveredDevice {
    let mut d = DiscoveredDevice {
        addr: Some(ip),
        name: rec.name.clone(),
        mac: rec.mac.clone(),
        vendor: rec.vendor.clone(),
        open_ports: rec.ports.clone(),
        first_seen: rec.first_seen,
        last_seen: rec.last_seen,
        answering: false,
        ..Default::default()
    };
    d.refresh_guess();
    d
}

/// When something was seen, in local time: "3 Dec 2026, 14:05".
pub fn seen_text(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%-d %b %Y, %H:%M").to_string())
        .unwrap_or_default()
}
