// SPDX-License-Identifier: GPL-3.0-or-later
//! "Scan network" results: one row per device found, which ones you already
//! have, the protocol to suggest, and the hosts to add for the ticked rows.

use std::net::Ipv4Addr;

use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::{Host, HostSettings, Protocol};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;

use crate::library::next_order_key;

/// A device the scan found (the UI converts the scanner's result into this).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundDevice {
    pub addr: Ipv4Addr,
    /// From reverse DNS.
    pub name: Option<String>,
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
    /// Ticked for import. New devices start ticked, saved ones unticked.
    pub selected: bool,
}

impl ScanRow {
    /// The name the new host gets: the DNS name, else the address.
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

/// Rows for `devices`, sorted by address, matched against the saved hosts
/// of `snap` (same address, or same DNS name, ignoring case).
pub fn scan_rows(devices: Vec<FoundDevice>, snap: &WorkspaceSnapshot) -> Vec<ScanRow> {
    let mut rows: Vec<ScanRow> = devices
        .into_iter()
        .map(|device| {
            let addr = device.addr.to_string();
            let existing = snap
                .hosts
                .iter()
                .find(|h| {
                    let a = h.address.trim();
                    a == addr
                        || device
                            .name
                            .as_deref()
                            .is_some_and(|n| a.eq_ignore_ascii_case(n))
                })
                .map(|h| h.name.clone());
            ScanRow {
                protocol: suggested_protocol(&device.open_ports),
                selected: existing.is_none(),
                existing,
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
