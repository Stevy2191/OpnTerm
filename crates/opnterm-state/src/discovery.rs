// SPDX-License-Identifier: GPL-3.0-or-later
//! The Discovery tab's logic, kept apart from drawing so it can be tested:
//!
//! - **Devices** ([`DiscoveredDevice`]): what a scan found, merged as
//!   details come in, with when it was first and last seen in this scan.
//! - **Table**: the columns ([`Column`]), their order and which are shown
//!   ([`DiscoveryPrefs`], kept in `settings.json`), sorting (the IP sorts
//!   numerically) and the filter ([`view_rows`]).
//! - **What to scan**: address lists with subnets, ranges and single
//!   addresses ([`parse_targets`]) and port lists ([`parse_ports`]), both
//!   capped.
//! - **Actions**: which apply to a device (Open in browser, Wake-on-LAN),
//!   the saved host Connect uses, and the host Add as host creates.
//! - **Export** to CSV ([`export_csv`], with correct quoting and a guard
//!   against spreadsheet formulas) and JSON ([`export_json`]).
//!
//! Discovery data stays on this computer: nothing here is stored or synced
//! except the column choices and the saved address lists.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

use chrono::{Local, TimeZone, Utc};
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::{Host, Protocol};
use opnterm_core::repo::WorkspaceSnapshot;
use serde_json::{Map, Value, json};

use crate::scan_import::{FoundDevice, ScanRow, hosts_from_rows};

/// The most addresses one scan probes (a /22), as in the scanner.
pub const MAX_TARGETS: usize = 1024;
/// The most ports one scan probes on each address.
pub const MAX_PORTS: usize = 1024;
/// Saved address lists kept in the settings, at most.
pub const MAX_SAVED_TARGETS: usize = 32;
/// The longest name of a saved address list, in characters.
pub const MAX_LIST_NAME: usize = 100;
/// The longest saved address list, in characters.
pub const MAX_LIST_TEXT: usize = 4000;
/// The longest custom port list, in characters.
pub const MAX_CUSTOM_PORTS: usize = 2000;
/// Parallel connections offered.
pub const PARALLEL_RANGE: std::ops::RangeInclusive<u32> = 8..=1024;
/// Parallel connections by default (the scanner's default).
pub const DEFAULT_PARALLEL: u32 = 128;

// --- Devices ------------------------------------------------------------

/// A device in the Discovery table. The UI converts the scanner's result
/// into this.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoveredDevice {
    pub addr: Option<Ipv4Addr>,
    /// The best of its names.
    pub name: Option<String>,
    /// Every name found: (source, name), such as ("Bonjour", "Sean's iPhone").
    pub names: Vec<(String, String)>,
    /// Its host names (reverse DNS, `nas.local`), for matching saved hosts.
    pub host_names: Vec<String>,
    /// mDNS service types it advertises (`_airplay._tcp`).
    pub services: Vec<String>,
    /// From its UPnP description.
    pub upnp_model: Option<String>,
    pub upnp_manufacturer: Option<String>,
    pub upnp_type: Option<String>,
    /// Its NetBIOS workgroup.
    pub workgroup: Option<String>,
    /// Its SNMP `sysDescr`.
    pub sys_descr: Option<String>,
    /// It answered ping.
    pub ping: bool,
    /// Ping round-trip time in microseconds.
    pub rtt_us: Option<u64>,
    /// Ports that accepted a connection, ascending.
    pub open_ports: Vec<u16>,
    /// `a4:83:e7:01:02:03`.
    pub mac: Option<String>,
    /// The manufacturer, or "Private address".
    pub vendor: Option<String>,
    /// Found only in the neighbour table.
    pub arp_only: bool,
    /// When this scan first and last heard from it (Unix ms).
    pub first_seen: i64,
    pub last_seen: i64,
    /// It answered the last scan or rescan.
    pub answering: bool,
}

impl DiscoveredDevice {
    /// Its address (devices always have one; `Option` only for `Default`).
    pub fn ip(&self) -> Ipv4Addr {
        self.addr.unwrap_or(Ipv4Addr::UNSPECIFIED)
    }

    /// The name to show, else the address.
    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.ip().to_string())
    }

    /// Takes in newer details of the same device, seen at `now`. Names,
    /// MAC and the other details `newer` does not have yet (a report from
    /// during the sweep has none) are kept; ports and ping, which every
    /// report has, are replaced.
    pub fn merge(&mut self, newer: DiscoveredDevice, now: i64) {
        fn keep<T>(old: &mut Option<T>, new: Option<T>) {
            if new.is_some() {
                *old = new;
            }
        }
        fn keep_list<T>(old: &mut Vec<T>, new: Vec<T>) {
            if !new.is_empty() {
                *old = new;
            }
        }
        keep(&mut self.name, newer.name);
        keep_list(&mut self.names, newer.names);
        keep_list(&mut self.host_names, newer.host_names);
        keep_list(&mut self.services, newer.services);
        keep(&mut self.upnp_model, newer.upnp_model);
        keep(&mut self.upnp_manufacturer, newer.upnp_manufacturer);
        keep(&mut self.upnp_type, newer.upnp_type);
        keep(&mut self.workgroup, newer.workgroup);
        keep(&mut self.sys_descr, newer.sys_descr);
        keep(&mut self.mac, newer.mac);
        keep(&mut self.vendor, newer.vendor);
        self.ping = newer.ping;
        self.rtt_us = newer.rtt_us;
        self.open_ports = newer.open_ports;
        self.arp_only = newer.arp_only;
        self.last_seen = now;
        self.answering = true;
    }

    /// The scan-import view of it, for Add as host and matching saved hosts.
    pub fn to_found(&self) -> FoundDevice {
        FoundDevice {
            addr: self.ip(),
            name: self.name.clone(),
            names: self.names.clone(),
            model: self.upnp_model.clone(),
            host_names: self.host_names.clone(),
            ping: self.ping,
            open_ports: self.open_ports.clone(),
            mac: self.mac.clone(),
            vendor: self.vendor.clone(),
            arp_only: self.arp_only,
        }
    }
}

/// A port's service, for the table: "SSH", "HTTPS"; `None` for one
/// without a common name (shown as its number).
pub fn service_name(port: u16) -> Option<&'static str> {
    Some(match port {
        21 => "FTP",
        22 => "SSH",
        23 => "Telnet",
        25 => "SMTP",
        53 => "DNS",
        80 => "HTTP",
        110 => "POP3",
        139 => "NetBIOS",
        143 => "IMAP",
        161 => "SNMP",
        443 => "HTTPS",
        445 => "SMB",
        548 => "AFP",
        554 => "RTSP",
        631 => "IPP",
        993 => "IMAPS",
        1433 => "MSSQL",
        1883 => "MQTT",
        3306 => "MySQL",
        3389 => "RDP",
        5432 => "PostgreSQL",
        5900 => "VNC",
        8080 => "HTTP 8080",
        8443 => "HTTPS 8443",
        9100 => "Printer",
        _ => return None,
    })
}

/// "SSH, HTTPS, 8081": its open ports, by service where known.
pub fn ports_text(d: &DiscoveredDevice) -> String {
    d.open_ports
        .iter()
        .map(|p| service_name(*p).map_or_else(|| p.to_string(), str::to_string))
        .collect::<Vec<_>>()
        .join(", ")
}

/// "0.4 ms", "12 ms".
pub fn rtt_text(us: u64) -> String {
    let ms = us as f64 / 1000.0;
    if ms < 10.0 {
        format!("{ms:.1} ms")
    } else {
        format!("{ms:.0} ms")
    }
}

/// A time of this scan, local: "14:03:27".
pub fn time_text(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%H:%M:%S").to_string())
        .unwrap_or_default()
}

// --- Columns ------------------------------------------------------------

/// A column of the Discovery table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    Status,
    /// The device type (filled in by a later part; hidden by default).
    Type,
    Name,
    Ip,
    Mac,
    Vendor,
    Ports,
    Rtt,
    FirstSeen,
    LastSeen,
}

impl Column {
    /// Every column, in the default order.
    pub const ALL: [Column; 10] = [
        Column::Status,
        Column::Type,
        Column::Name,
        Column::Ip,
        Column::Mac,
        Column::Vendor,
        Column::Ports,
        Column::Rtt,
        Column::FirstSeen,
        Column::LastSeen,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Column::Status => "status",
            Column::Type => "type",
            Column::Name => "name",
            Column::Ip => "ip",
            Column::Mac => "mac",
            Column::Vendor => "vendor",
            Column::Ports => "ports",
            Column::Rtt => "rtt",
            Column::FirstSeen => "first_seen",
            Column::LastSeen => "last_seen",
        }
    }

    pub fn from_key(k: &str) -> Option<Column> {
        Column::ALL.into_iter().find(|c| c.key() == k)
    }

    /// The header ("" for the status dot and type icon).
    pub fn label(self) -> &'static str {
        match self {
            Column::Status => "",
            Column::Type => "",
            Column::Name => "Name",
            Column::Ip => "IP address",
            Column::Mac => "MAC address",
            Column::Vendor => "Manufacturer",
            Column::Ports => "Open ports",
            Column::Rtt => "Response",
            Column::FirstSeen => "First seen",
            Column::LastSeen => "Last seen",
        }
    }

    /// The name in the column menu and exports.
    pub fn title(self) -> &'static str {
        match self {
            Column::Status => "Status",
            Column::Type => "Type",
            c => c.label(),
        }
    }

    /// Name and IP address are always shown.
    pub fn can_hide(self) -> bool {
        !matches!(self, Column::Name | Column::Ip)
    }
}

/// A port preset of the scan setup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PortPreset {
    /// The ports OpnTerm connects to (SSH, Telnet, web, RDP).
    #[default]
    OpnTerm,
    /// The 100 most common ports.
    Common,
    /// The user's own list.
    Custom,
}

impl PortPreset {
    pub const ALL: [PortPreset; 3] = [PortPreset::OpnTerm, PortPreset::Common, PortPreset::Custom];

    pub fn key(self) -> &'static str {
        match self {
            PortPreset::OpnTerm => "opnterm",
            PortPreset::Common => "common100",
            PortPreset::Custom => "custom",
        }
    }

    pub fn from_key(k: &str) -> PortPreset {
        PortPreset::ALL
            .into_iter()
            .find(|p| p.key() == k)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            PortPreset::OpnTerm => "OpnTerm ports",
            PortPreset::Common => "Common 100",
            PortPreset::Custom => "Custom",
        }
    }
}

/// A named address list the user saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedTargets {
    pub name: String,
    pub targets: String,
}

/// The Discovery tab's choices, kept in `settings.json` (never the
/// devices).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryPrefs {
    /// Every column, in the order shown.
    pub columns: Vec<Column>,
    /// Columns not shown.
    pub hidden: Vec<Column>,
    pub sort: Column,
    pub descending: bool,
    pub ports: PortPreset,
    pub custom_ports: String,
    pub parallel: u32,
    pub saved_targets: Vec<SavedTargets>,
}

impl Default for DiscoveryPrefs {
    fn default() -> Self {
        DiscoveryPrefs {
            columns: Column::ALL.to_vec(),
            hidden: vec![Column::Type],
            sort: Column::Ip,
            descending: false,
            ports: PortPreset::OpnTerm,
            custom_ports: String::new(),
            parallel: DEFAULT_PARALLEL,
            saved_targets: Vec::new(),
        }
    }
}

impl DiscoveryPrefs {
    /// The columns shown, in order.
    pub fn visible(&self) -> Vec<Column> {
        self.columns
            .iter()
            .copied()
            .filter(|c| !self.hidden.contains(c))
            .collect()
    }

    pub fn is_shown(&self, c: Column) -> bool {
        !self.hidden.contains(&c)
    }

    /// Shows or hides `c` (Name and IP address always stay).
    pub fn toggle(&mut self, c: Column) {
        if let Some(i) = self.hidden.iter().position(|h| *h == c) {
            self.hidden.remove(i);
        } else if c.can_hide() {
            self.hidden.push(c);
        }
    }

    /// Moves `c` one place earlier (`-1`) or later (`1`) among all columns.
    pub fn move_column(&mut self, c: Column, by: i32) {
        let Some(i) = self.columns.iter().position(|x| *x == c) else {
            return;
        };
        let j = i as i64 + i64::from(by);
        if j < 0 || j as usize >= self.columns.len() {
            return;
        }
        self.columns.swap(i, j as usize);
    }

    /// Sorts by `c`; the same column again turns the order around.
    pub fn sort_by(&mut self, c: Column) {
        if self.sort == c {
            self.descending = !self.descending;
        } else {
            self.sort = c;
            self.descending = false;
        }
    }

    /// Saves `targets` as `name`, replacing a list of that name; the
    /// newest first, at most [`MAX_SAVED_TARGETS`].
    /// The error is a sentence for the setup.
    pub fn save_targets(&mut self, name: &str, targets: &str) -> Result<(), String> {
        let (name, targets) = (name.trim(), targets.trim());
        if name.is_empty() {
            return Err("Give the list a name.".into());
        }
        if targets.is_empty() {
            return Err("Choose or enter the addresses to save.".into());
        }
        if name.chars().count() > MAX_LIST_NAME {
            return Err(format!(
                "Use a shorter name (at most {MAX_LIST_NAME} characters)."
            ));
        }
        if targets.chars().count() > MAX_LIST_TEXT {
            return Err(format!(
                "The list is too long to save (at most {MAX_LIST_TEXT} characters)."
            ));
        }
        self.saved_targets.retain(|s| s.name != name);
        self.saved_targets.insert(
            0,
            SavedTargets {
                name: name.to_string(),
                targets: targets.to_string(),
            },
        );
        self.saved_targets.truncate(MAX_SAVED_TARGETS);
        Ok(())
    }

    /// Keeps the custom port list, if it is not too long to save.
    pub fn set_custom_ports(&mut self, text: &str) -> Result<(), String> {
        if text.chars().count() > MAX_CUSTOM_PORTS {
            return Err(format!(
                "The port list is too long (at most {MAX_CUSTOM_PORTS} characters)."
            ));
        }
        self.custom_ports = text.to_string();
        Ok(())
    }

    pub fn forget_targets(&mut self, name: &str) {
        self.saved_targets.retain(|s| s.name != name);
    }

    /// Reads the settings' `discovery` object leniently: anything missing
    /// or invalid gets its default; every column appears once.
    pub fn from_json(v: Option<&Value>) -> Self {
        let d = DiscoveryPrefs::default();
        let Some(o) = v.and_then(Value::as_object) else {
            return d;
        };
        let cols = |k: &str| -> Option<Vec<Column>> {
            o.get(k).and_then(Value::as_array).map(|a| {
                let mut out: Vec<Column> = Vec::new();
                for c in a
                    .iter()
                    .filter_map(Value::as_str)
                    .filter_map(Column::from_key)
                {
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
                out
            })
        };
        let mut columns = cols("columns").unwrap_or_else(|| d.columns.clone());
        for c in Column::ALL {
            if !columns.contains(&c) {
                columns.push(c);
            }
        }
        let hidden = cols("hidden")
            .map(|h| h.into_iter().filter(|c| c.can_hide()).collect())
            .unwrap_or_else(|| d.hidden.clone());
        let text = |k: &str, max: usize| {
            o.get(k)
                .and_then(Value::as_str)
                .filter(|s| s.chars().count() <= max)
                .map(str::to_string)
        };
        let saved_targets = o
            .get("saved_targets")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        let name = e.get("name")?.as_str()?.trim();
                        let targets = e.get("targets")?.as_str()?.trim();
                        (!name.is_empty()
                            && name.chars().count() <= MAX_LIST_NAME
                            && !targets.is_empty()
                            && targets.chars().count() <= MAX_LIST_TEXT)
                            .then(|| SavedTargets {
                                name: name.to_string(),
                                targets: targets.to_string(),
                            })
                    })
                    .take(MAX_SAVED_TARGETS)
                    .collect()
            })
            .unwrap_or_default();
        DiscoveryPrefs {
            columns,
            hidden,
            sort: o
                .get("sort")
                .and_then(Value::as_str)
                .and_then(Column::from_key)
                .unwrap_or(d.sort),
            descending: o
                .get("descending")
                .and_then(Value::as_bool)
                .unwrap_or(d.descending),
            ports: o
                .get("ports")
                .and_then(Value::as_str)
                .map_or(d.ports, PortPreset::from_key),
            custom_ports: text("custom_ports", MAX_CUSTOM_PORTS).unwrap_or_default(),
            parallel: o
                .get("parallel")
                .and_then(Value::as_u64)
                .map_or(d.parallel, |n| {
                    n.clamp(
                        u64::from(*PARALLEL_RANGE.start()),
                        u64::from(*PARALLEL_RANGE.end()),
                    ) as u32
                }),
            saved_targets,
        }
    }

    pub fn to_json(&self) -> Value {
        let keys = |c: &[Column]| c.iter().map(|c| c.key()).collect::<Vec<_>>();
        json!({
            "columns": keys(&self.columns),
            "hidden": keys(&self.hidden),
            "sort": self.sort.key(),
            "descending": self.descending,
            "ports": self.ports.key(),
            "custom_ports": self.custom_ports,
            "parallel": self.parallel,
            "saved_targets": self.saved_targets.iter().map(|s| json!({
                "name": s.name,
                "targets": s.targets,
            })).collect::<Vec<_>>(),
        })
    }
}

// --- Sorting and filtering ----------------------------------------------

/// `None` sorts after any value, whichever the direction.
fn opt_cmp<T: Ord>(a: Option<T>, b: Option<T>, desc: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            if desc {
                b.cmp(&a)
            } else {
                a.cmp(&b)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn lower(s: &Option<String>) -> Option<String> {
    s.as_ref().map(|s| s.to_lowercase())
}

/// Orders two devices by `col`; ties go by IP address, ascending.
pub fn compare(a: &DiscoveredDevice, b: &DiscoveredDevice, col: Column, desc: bool) -> Ordering {
    let by = match col {
        // Answering first.
        Column::Status => opt_cmp(Some(!a.answering), Some(!b.answering), desc),
        Column::Type => Ordering::Equal,
        Column::Name => opt_cmp(lower(&a.name), lower(&b.name), desc),
        Column::Ip => opt_cmp(Some(u32::from(a.ip())), Some(u32::from(b.ip())), desc),
        Column::Mac => opt_cmp(lower(&a.mac), lower(&b.mac), desc),
        Column::Vendor => opt_cmp(lower(&a.vendor), lower(&b.vendor), desc),
        // Fewest open ports first, then by the ports themselves.
        Column::Ports => opt_cmp(
            (!a.open_ports.is_empty()).then_some((a.open_ports.len(), &a.open_ports)),
            (!b.open_ports.is_empty()).then_some((b.open_ports.len(), &b.open_ports)),
            desc,
        ),
        Column::Rtt => opt_cmp(a.rtt_us, b.rtt_us, desc),
        Column::FirstSeen => opt_cmp(Some(a.first_seen), Some(b.first_seen), desc),
        Column::LastSeen => opt_cmp(Some(a.last_seen), Some(b.last_seen), desc),
    };
    by.then_with(|| u32::from(a.ip()).cmp(&u32::from(b.ip())))
}

/// Whether `d` matches every word of `filter` (case-insensitive), in its
/// address, names, MAC, manufacturer, model, workgroup, services or open
/// ports (number or service name).
pub fn matches(d: &DiscoveredDevice, filter: &str) -> bool {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return true;
    }
    let mut hay = vec![d.ip().to_string()];
    hay.extend(d.name.clone());
    hay.extend(d.names.iter().map(|(_, n)| n.clone()));
    hay.extend(d.host_names.iter().cloned());
    hay.extend(d.mac.clone());
    hay.extend(d.vendor.clone());
    hay.extend(d.upnp_model.clone());
    hay.extend(d.upnp_manufacturer.clone());
    hay.extend(d.workgroup.clone());
    hay.extend(d.services.iter().cloned());
    for p in &d.open_ports {
        hay.push(p.to_string());
        hay.extend(service_name(*p).map(str::to_string));
    }
    let hay: Vec<String> = hay.into_iter().map(|h| h.to_lowercase()).collect();
    words
        .iter()
        .all(|w| hay.iter().any(|h| h.contains(w.as_str())))
}

/// The rows to show: indexes into `devices` of those matching `filter`,
/// sorted by `col`.
pub fn view_rows(
    devices: &[DiscoveredDevice],
    filter: &str,
    col: Column,
    desc: bool,
) -> Vec<usize> {
    let mut rows: Vec<usize> = (0..devices.len())
        .filter(|i| matches(&devices[*i], filter))
        .collect();
    rows.sort_by(|a, b| compare(&devices[*a], &devices[*b], col, desc));
    rows
}

// --- What to scan -------------------------------------------------------

/// 65534 → "65,534".
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// One entry: the first and last address (inclusive).
fn parse_entry(t: &str) -> Result<(u32, u32), String> {
    let bad = || {
        format!(
            "\u{201c}{t}\u{201d} is not an address, subnet or range. Use 192.168.1.7, \
             192.168.1.0/24, 192.168.1.10-192.168.1.50 or 192.168.1.10-50."
        )
    };
    if let Some((addr, prefix)) = t.split_once('/') {
        let addr: Ipv4Addr = addr.trim().parse().map_err(|_| bad())?;
        let prefix: u8 = prefix.trim().parse().map_err(|_| bad())?;
        if prefix > 32 {
            return Err(bad());
        }
        let mask = if prefix == 0 {
            0
        } else {
            u32::MAX << (32 - u32::from(prefix))
        };
        let first = u32::from(addr) & mask;
        let last = first | !mask;
        // Without the network and broadcast addresses, except on /31 and /32.
        return Ok(if prefix >= 31 {
            (first, last)
        } else {
            (first + 1, last - 1)
        });
    }
    if let Some((from, to)) = t.split_once('-') {
        let from: Ipv4Addr = from.trim().parse().map_err(|_| bad())?;
        let to = to.trim();
        let to: Ipv4Addr = match to.parse::<u8>() {
            Ok(last) => {
                let o = from.octets();
                Ipv4Addr::new(o[0], o[1], o[2], last)
            }
            Err(_) => to.parse().map_err(|_| bad())?,
        };
        if u32::from(to) < u32::from(from) {
            return Err(format!("The range ends before it starts ({from} to {to})."));
        }
        return Ok((u32::from(from), u32::from(to)));
    }
    let a: Ipv4Addr = t.parse().map_err(|_| bad())?;
    Ok((u32::from(a), u32::from(a)))
}

/// The addresses to scan from a list of addresses, subnets (CIDR) and
/// ranges (`10.1.1.1-10.1.1.254` or `10.1.1.1-254`), split by commas,
/// semicolons, spaces or new lines; sorted, each once, at most
/// [`MAX_TARGETS`]. The error is a sentence for the setup.
pub fn parse_targets(text: &str) -> Result<Vec<Ipv4Addr>, String> {
    let entries: Vec<&str> = text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .collect();
    if entries.is_empty() {
        return Err("Choose a network, or enter addresses such as 192.168.1.0/24.".into());
    }
    let mut ranges = Vec::new();
    for e in &entries {
        ranges.push(parse_entry(e)?);
    }
    // The union of the ranges, merged, so its size is known before a
    // single address is listed.
    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (a, b) in ranges {
        match merged.last_mut() {
            Some((_, end)) if u64::from(a) <= u64::from(*end) + 1 => *end = (*end).max(b),
            _ => merged.push((a, b)),
        }
    }
    let total: u64 = merged.iter().map(|(a, b)| u64::from(b - a) + 1).sum();
    let too_many = |n: u64| {
        format!(
            "That is {} addresses. Scan at most {} (a /22) at a time.",
            group(n),
            group(MAX_TARGETS as u64)
        )
    };
    if total > MAX_TARGETS as u64 {
        return Err(too_many(total));
    }
    // Sorted and without overlaps already.
    Ok(merged
        .into_iter()
        .flat_map(|(a, b)| (a..=b).map(Ipv4Addr::from))
        .collect())
}

/// Ports from a list such as `22, 80, 8000-8100`: sorted, each once, at
/// most [`MAX_PORTS`].
pub fn parse_ports(text: &str) -> Result<Vec<u16>, String> {
    let mut set = BTreeSet::new();
    for e in text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        let bad = || format!("\u{201c}{e}\u{201d} is not a port (1\u{2013}65535) or range.");
        let port = |s: &str| s.trim().parse::<u16>().ok().filter(|p| *p > 0);
        let (a, b) = match e.split_once('-') {
            Some((a, b)) => (port(a).ok_or_else(bad)?, port(b).ok_or_else(bad)?),
            None => {
                let p = port(e).ok_or_else(bad)?;
                (p, p)
            }
        };
        if b < a {
            return Err(bad());
        }
        if usize::from(b - a) + set.len() >= MAX_PORTS * 2 {
            return Err(format!("Scan at most {MAX_PORTS} ports at a time."));
        }
        set.extend(a..=b);
        if set.len() > MAX_PORTS {
            return Err(format!("Scan at most {MAX_PORTS} ports at a time."));
        }
    }
    if set.is_empty() {
        return Err("Enter the ports to try, such as 22, 80, 443.".into());
    }
    Ok(set.into_iter().collect())
}

// --- Actions ------------------------------------------------------------

/// The addresses to open in a browser: HTTPS before HTTP, standard ports
/// before 8443 and 8080. Empty when no web port is open.
pub fn browser_urls(d: &DiscoveredDevice) -> Vec<String> {
    let ip = d.ip();
    [
        (443, "https", false),
        (80, "http", false),
        (8443, "https", true),
        (8080, "http", true),
    ]
    .into_iter()
    .filter(|(p, _, _)| d.open_ports.contains(p))
    .map(|(p, scheme, show_port)| {
        if show_port {
            format!("{scheme}://{ip}:{p}/")
        } else {
            format!("{scheme}://{ip}/")
        }
    })
    .collect()
}

/// Wake-on-LAN needs the device's MAC address.
pub fn can_wake(d: &DiscoveredDevice) -> bool {
    d.mac.is_some()
}

/// How Connect reaches a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectKind {
    Ssh,
    Telnet,
    Rdp,
    Vnc,
    /// The Files tab (SFTP), over SSH.
    Files,
}

impl ConnectKind {
    pub const ALL: [ConnectKind; 5] = [
        ConnectKind::Ssh,
        ConnectKind::Telnet,
        ConnectKind::Rdp,
        ConnectKind::Vnc,
        ConnectKind::Files,
    ];

    pub fn protocol(self) -> Protocol {
        match self {
            ConnectKind::Ssh | ConnectKind::Files => Protocol::Ssh,
            ConnectKind::Telnet => Protocol::Telnet,
            ConnectKind::Rdp => Protocol::Rdp,
            ConnectKind::Vnc => Protocol::Vnc,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ConnectKind::Ssh => "SSH",
            ConnectKind::Telnet => "Telnet",
            ConnectKind::Rdp => "RDP",
            ConnectKind::Vnc => "VNC",
            ConnectKind::Files => "Files",
        }
    }
}

/// The protocol to suggest for a new host: SSH if port 22 is open, else
/// Telnet (23), RDP (3389) or VNC (5900), else SSH.
pub fn suggested_protocol(open_ports: &[u16]) -> Protocol {
    [
        (22, Protocol::Ssh),
        (23, Protocol::Telnet),
        (3389, Protocol::Rdp),
        (5900, Protocol::Vnc),
    ]
    .into_iter()
    .find(|(p, _)| open_ports.contains(p))
    .map_or(Protocol::Ssh, |(_, proto)| proto)
}

/// The saved host Connect uses for `kind`: one with that protocol whose
/// address is the device's IP address. Host names are not matched (two
/// devices can answer to the same name). `None`: Connect offers Add as
/// host first.
pub fn connect_host(
    d: &DiscoveredDevice,
    kind: ConnectKind,
    snap: &WorkspaceSnapshot,
) -> Option<HostId> {
    let proto = kind.protocol();
    let ip = d.ip().to_string();
    snap.hosts
        .iter()
        .find(|h| h.protocol == proto && h.address.trim() == ip)
        .map(|h| h.id)
}

/// The host Add as host creates: `name` (the device's title when blank),
/// `protocol` and `port` (`None`: the protocol's own), in `folder` of `ws`
/// after the hosts already there; it inherits the folder's defaults.
pub fn host_from_device(
    d: &DiscoveredDevice,
    name: &str,
    protocol: Protocol,
    port: Option<u16>,
    ws: WorkspaceId,
    folder: Option<FolderId>,
    snap: &WorkspaceSnapshot,
) -> Option<Host> {
    let mut device = d.to_found();
    let name = name.trim();
    if !name.is_empty() {
        device.name = Some(name.to_string());
    }
    let row = ScanRow {
        device,
        protocol,
        existing: None,
        maybe_saved: None,
        selected: true,
    };
    let mut host = hosts_from_rows(&[row], ws, folder, snap).pop()?;
    host.port = port.filter(|p| Some(*p) != protocol.default_port());
    Some(host)
}

// --- Export -------------------------------------------------------------

/// One CSV cell: a value that starts like a formula (`=`, `+`, `-`, `@`,
/// tab or carriage return) gets a leading `'` so spreadsheets show it as
/// text; a value with a comma, quote or line break is quoted, with its
/// quotes doubled.
pub fn csv_cell(s: &str) -> String {
    let guarded = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// A cell's text for export ("" when unknown).
pub fn cell_text(d: &DiscoveredDevice, col: Column) -> String {
    match col {
        Column::Status => if d.answering {
            "Answering"
        } else {
            "No answer"
        }
        .into(),
        Column::Type => String::new(),
        Column::Name => d.name.clone().unwrap_or_default(),
        Column::Ip => d.ip().to_string(),
        Column::Mac => d.mac.clone().unwrap_or_default(),
        Column::Vendor => d.vendor.clone().unwrap_or_default(),
        Column::Ports => d
            .open_ports
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" "),
        Column::Rtt => d
            .rtt_us
            .map(|us| format!("{:.1}", us as f64 / 1000.0))
            .unwrap_or_default(),
        Column::FirstSeen => stamp(d.first_seen),
        Column::LastSeen => stamp(d.last_seen),
    }
}

/// "2026-12-03T14:03:27Z".
fn stamp(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

/// The rows as CSV, with the given columns (the table's): a header line,
/// then one line per device, lines ended by CRLF (RFC 4180).
pub fn export_csv(devices: &[DiscoveredDevice], rows: &[usize], columns: &[Column]) -> String {
    let header = |c: &Column| match c {
        Column::Rtt => "Response (ms)".to_string(),
        c => c.title().to_string(),
    };
    let mut out = columns
        .iter()
        .map(|c| csv_cell(&header(c)))
        .collect::<Vec<_>>()
        .join(",");
    out.push_str("\r\n");
    for d in rows.iter().filter_map(|i| devices.get(*i)) {
        let line = columns
            .iter()
            .map(|c| csv_cell(&cell_text(d, *c)))
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&line);
        out.push_str("\r\n");
    }
    out
}

/// The rows as a JSON array with everything known about each device.
pub fn export_json(devices: &[DiscoveredDevice], rows: &[usize]) -> String {
    let list: Vec<Value> = rows
        .iter()
        .filter_map(|i| devices.get(*i))
        .map(|d| {
            let mut o = Map::new();
            o.insert("ip".into(), json!(d.ip().to_string()));
            o.insert("name".into(), json!(d.name));
            o.insert(
                "names".into(),
                json!(
                    d.names
                        .iter()
                        .map(|(s, n)| json!({"source": s, "name": n}))
                        .collect::<Vec<_>>()
                ),
            );
            o.insert("mac".into(), json!(d.mac));
            o.insert("manufacturer".into(), json!(d.vendor));
            o.insert("open_ports".into(), json!(d.open_ports));
            o.insert("services".into(), json!(d.services));
            o.insert(
                "upnp".into(),
                json!({
                    "model": d.upnp_model,
                    "manufacturer": d.upnp_manufacturer,
                    "device_type": d.upnp_type,
                }),
            );
            o.insert("workgroup".into(), json!(d.workgroup));
            o.insert("snmp_sys_descr".into(), json!(d.sys_descr));
            o.insert("ping".into(), json!(d.ping));
            o.insert(
                "response_ms".into(),
                json!(d.rtt_us.map(|us| us as f64 / 1000.0)),
            );
            o.insert("answering".into(), json!(d.answering));
            o.insert("first_seen".into(), json!(stamp(d.first_seen)));
            o.insert("last_seen".into(), json!(stamp(d.last_seen)));
            Value::Object(o)
        })
        .collect();
    serde_json::to_string_pretty(&Value::Array(list)).unwrap_or_default()
}

/// The file name to suggest: "opnterm-discovery-2026-12-03-1403.csv".
pub fn export_file_name(ext: &str, now_ms: i64) -> String {
    let when = Local
        .timestamp_millis_opt(now_ms)
        .single()
        .map(|t| t.format("%Y-%m-%d-%H%M").to_string())
        .unwrap_or_default();
    format!("opnterm-discovery-{when}.{ext}")
}
