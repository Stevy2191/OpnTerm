// SPDX-License-Identifier: GPL-3.0-or-later
//! "Scan network" results: one row per device found, which ones you already
//! have, the protocol to suggest, and the hosts to add for the ticked rows.

use std::net::Ipv4Addr;

use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::{Host, HostSettings, Protocol};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;

use opnterm_core::repo::next_order_key;

/// A device the scan found (the UI converts the scanner's result into this).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundDevice {
    pub addr: Ipv4Addr,
    /// The best of its names (Bonjour, UPnP, NetBIOS, SNMP, DNS), shown as
    /// the row's title and used as the new host's name.
    pub name: Option<String>,
    /// Every name found: (source, name), such as ("Bonjour", "Sean's
    /// iPhone") or ("DNS", "nas.lan").
    pub names: Vec<(String, String)>,
    /// The model from its UPnP description.
    pub model: Option<String>,
    /// Its host names: the reverse DNS name and the Bonjour host name
    /// (`nas.local`). Only these are matched against saved hosts'
    /// addresses; names a device picks for itself are not.
    pub host_names: Vec<String>,
    pub ping: bool,
    /// Ports that accepted a connection, ascending.
    pub open_ports: Vec<u16>,
    /// `a4:83:e7:01:02:03`, for a device on a directly attached subnet.
    pub mac: Option<String>,
    /// The manufacturer, or "Private address" for a randomised MAC.
    pub vendor: Option<String>,
    /// Found only in the neighbour table: it answered ARP, nothing else.
    pub arp_only: bool,
}

/// One row of the results list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanRow {
    pub device: FoundDevice,
    pub protocol: Protocol,
    /// The name of a saved host with this address, if any.
    pub existing: Option<String>,
    /// The name of a saved host whose address is one of this device's host
    /// names: it may be that host ("may be saved as …"), but the row stays
    /// ticked, since two devices can share a name.
    pub maybe_saved: Option<String>,
    /// Ticked for import. New devices start ticked, saved ones unticked.
    pub selected: bool,
}

impl ScanRow {
    /// The name the new host gets: the best name found, else the address.
    pub fn host_name(&self) -> String {
        self.device
            .name
            .clone()
            .unwrap_or_else(|| self.device.addr.to_string())
    }
}

/// SSH if port 22 is open, else Telnet if 23 is, else SSH.
pub fn suggested_protocol(open_ports: &[u16]) -> Protocol {
    if open_ports.contains(&22) {
        Protocol::Ssh
    } else if open_ports.contains(&23) {
        Protocol::Telnet
    } else {
        Protocol::Ssh
    }
}

/// What answered, for the list: "SSH, Telnet, HTTPS", "Ping", "Answered",
/// "ARP only".
pub fn answered_text(d: &FoundDevice) -> String {
    let mut parts: Vec<String> = d
        .open_ports
        .iter()
        .map(|p| match p {
            22 => "SSH".to_string(),
            23 => "Telnet".to_string(),
            80 => "HTTP".to_string(),
            443 => "HTTPS".to_string(),
            3389 => "RDP".to_string(),
            5900 => "VNC".to_string(),
            p => format!("port {p}"),
        })
        .collect();
    if d.ping {
        parts.push("ping".into());
    }
    if parts.is_empty() {
        if d.arp_only {
            return "ARP only".into();
        }
        // It only refused a connection: something is there.
        return "Answered".into();
    }
    let mut s = parts.join(", ");
    if let Some(c) = s.get(..1) {
        s = c.to_uppercase() + &s[1..];
    }
    s
}

/// "names: Bonjour → Sean's iPhone, DNS → seans-iphone.lan", for the
/// row's details; `None` when no name was found.
pub fn names_text(d: &FoundDevice) -> Option<String> {
    if d.names.is_empty() {
        return None;
    }
    let list: Vec<String> = d
        .names
        .iter()
        .map(|(source, name)| format!("{source} \u{2192} {name}"))
        .collect();
    Some(format!("names: {}", list.join(", ")))
}

/// A host name without a trailing `.` or `.local`, for matching.
fn bare(s: &str) -> &str {
    let s = s.trim().trim_end_matches('.');
    match s.len().checked_sub(6) {
        Some(i) if s.is_char_boundary(i) && s[i..].eq_ignore_ascii_case(".local") => &s[..i],
        _ => s,
    }
}

/// The saved host with the device's address (`existing`), else one whose
/// address is one of its host names (`maybe_saved`). An address match
/// always wins over a name match.
fn saved_host(device: &FoundDevice, snap: &WorkspaceSnapshot) -> (Option<String>, Option<String>) {
    let addr = device.addr.to_string();
    if let Some(h) = snap.hosts.iter().find(|h| h.address.trim() == addr) {
        return (Some(h.name.clone()), None);
    }
    let maybe = snap
        .hosts
        .iter()
        .find(|h| {
            let a = bare(&h.address);
            !a.is_empty()
                && device
                    .host_names
                    .iter()
                    .any(|n| bare(n).eq_ignore_ascii_case(a))
        })
        .map(|h| h.name.clone());
    (None, maybe)
}

/// "may be saved as nas", for a row whose host name matches a saved host.
pub fn maybe_saved_text(row: &ScanRow) -> Option<String> {
    row.maybe_saved
        .as_ref()
        .map(|n| format!("may be saved as {n}"))
}

/// Updates a row with newer details of its device (names come in after
/// the sweep). The user's choices stay, except that a row that turns out
/// to be a saved host (same address) is unticked.
pub fn update_row(row: &mut ScanRow, device: FoundDevice, snap: &WorkspaceSnapshot) {
    let (existing, maybe_saved) = saved_host(&device, snap);
    if row.existing.is_none() && existing.is_some() {
        row.selected = false;
    }
    row.existing = existing;
    row.maybe_saved = maybe_saved;
    row.device = device;
}

/// Rows for `devices`, sorted by address, matched against the saved hosts
/// of `snap`: same address (unticked), or an address that is one of its
/// host names (a hint only).
pub fn scan_rows(devices: Vec<FoundDevice>, snap: &WorkspaceSnapshot) -> Vec<ScanRow> {
    let mut rows: Vec<ScanRow> = devices
        .into_iter()
        .map(|device| {
            let (existing, maybe_saved) = saved_host(&device, snap);
            ScanRow {
                protocol: suggested_protocol(&device.open_ports),
                selected: existing.is_none(),
                existing,
                maybe_saved,
                device,
            }
        })
        .collect();
    rows.sort_by_key(|r| r.device.addr);
    rows
}

/// New hosts for the ticked rows, in `folder` of `ws`, after the hosts
/// already there. They inherit the folder's defaults (credential, legacy
/// SSH and so on).
pub fn hosts_from_rows(
    rows: &[ScanRow],
    ws: WorkspaceId,
    folder: Option<FolderId>,
    snap: &WorkspaceSnapshot,
) -> Vec<Host> {
    let mut key = next_order_key(snap, folder, false);
    let mut out = Vec::new();
    for r in rows.iter().filter(|r| r.selected) {
        out.push(Host {
            id: HostId::new(),
            workspace: ws,
            folder,
            name: r.host_name(),
            protocol: r.protocol,
            address: r.device.addr.to_string(),
            port: None,
            order_key: key.clone(),
            settings: HostSettings::default(),
        });
        key = OrderKey::between(Some(&key), None);
    }
    out
}

/// "Found 12 devices (3 already saved)."
pub fn found_text(rows: &[ScanRow]) -> String {
    let saved = rows.iter().filter(|r| r.existing.is_some()).count();
    let found = match rows.len() {
        0 => return "No devices answered.".into(),
        1 => "Found 1 device".to_string(),
        n => format!("Found {n} devices"),
    };
    match saved {
        0 => format!("{found}."),
        n => format!("{found} ({n} already saved)."),
    }
}

/// The import button's label: "Add 4 hosts".
pub fn add_label(rows: &[ScanRow]) -> String {
    match rows.iter().filter(|r| r.selected).count() {
        1 => "Add 1 host".into(),
        n => format!("Add {n} hosts"),
    }
}

/// After importing: "Added 4 hosts to “Network”."
pub fn added_text(n: usize, target: &str) -> String {
    let hosts = if n == 1 {
        "1 host".to_string()
    } else {
        format!("{n} hosts")
    };
    format!("Added {hosts} to \u{201c}{target}\u{201d}.")
}
