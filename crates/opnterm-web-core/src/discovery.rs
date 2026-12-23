// SPDX-License-Identifier: GPL-3.0-or-later
//! The web page's Discovery tab, from the server's network discovery
//! (`opnterm_proto::discovery`): the server scans its own network and
//! keeps the inventory; the page shows it with the app's table, type
//! guess, actions and export (`opnterm-discovery`), and matches devices
//! against the person's saved hosts here, since the server cannot read
//! the vault.
//!
//! The server's guess of each device's type is shown as sent
//! ([`opnterm_discovery::wire::from_wire_as_sent`]): the page does not
//! run the type rules itself.
//!
//! Pure: no I/O, no clock. The calls are in `server` (WebAssembly only).

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

use opnterm_core::ids::{HostId, WorkspaceId};
pub use opnterm_discovery::device_kind::{DeviceKind, confidence_label};
pub use opnterm_discovery::discovery::PRIVATE_ADDRESS;
pub use opnterm_discovery::discovery::device_profile_hint;
pub use opnterm_discovery::discovery::{
    Column, ConnectKind, DiscoveredDevice, DiscoveryPrefs, browser_urls, can_wake, cell_text,
    export_csv, export_json, host_from_device, kind_text, port_list_text, ports_text, rtt_text,
    service_name, suggested_protocol, view_rows,
};
pub use opnterm_discovery::discovery::{
    DEFAULT_PARALLEL, PortPreset, all_ports_confirm_text, all_ports_limit, is_all_ports,
    parse_scan_ports, parse_targets,
};
pub use opnterm_discovery::page;
pub use opnterm_discovery::page::Square;
pub use opnterm_discovery::ports::{offers_text, port_words};
pub use opnterm_discovery::scan_import::{
    ScanRow, add_label, added_text, hosts_from_rows, scan_rows,
};
use opnterm_discovery::wire::from_wire_as_sent;
pub use opnterm_proto::discovery::{
    Device, DeviceEdit, DeviceStatus, Interface, LogEntry, MAX_EVERY_MINUTES, MIN_EVERY_MINUTES,
    Network, NetworkMode, ScanEvents, ScanInfo, ScanRequest, ScanResult, ScanStarted, ScanState,
    Schedule, ScheduleRequest, SnmpVersion, Status, Switch, SwitchRequest, Topology,
};

use crate::metrics::age_text;
use crate::view::VaultView;

/// What the tab says on Docker's bridge network.
pub const BRIDGE_NOTE: &str = "This server is on Docker's bridge network, so scans find \
    addresses, ports and some names, but no MAC addresses, manufacturers or Bonjour names. \
    It also cannot tell when a network is its own.";

/// The columns the Columns list offers, in order: the app's, without the
/// response time, which the server does not send.
pub fn menu_columns(p: &DiscoveryPrefs) -> Vec<Column> {
    let mut c = p.columns.clone();
    c.retain(|c| *c != Column::Rtt);
    c
}

/// The columns the table shows, in order.
pub fn visible_columns(p: &DiscoveryPrefs) -> Vec<Column> {
    let mut c = menu_columns(p);
    c.retain(|c| p.is_shown(*c));
    c
}

/// Moves `c` one place among the columns the list offers.
pub fn move_column(p: &mut DiscoveryPrefs, c: Column, by: i32) {
    let before = menu_columns(p);
    p.move_column(c, by);
    // It only passed the one that is not offered: once more.
    if menu_columns(p) == before {
        p.move_column(c, by);
    }
}

/// The columns kept in the browser; anything missing or unreadable gives
/// the app's defaults.
pub fn columns_from_text(text: Option<&str>) -> DiscoveryPrefs {
    DiscoveryPrefs::from_json(text.and_then(|t| serde_json::from_str(t).ok()).as_ref())
}

pub fn columns_to_text(p: &DiscoveryPrefs) -> String {
    p.to_json().to_string()
}

/// A device as the page shows it: as the server sent it, and in the
/// app's form (for the table, actions and export).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub wire: Device,
    pub dev: DiscoveredDevice,
}

impl Item {
    /// `None` for an address that is not IPv4.
    pub fn new(wire: Device) -> Option<Item> {
        let dev = from_wire_as_sent(&wire)?;
        Some(Item { wire, dev })
    }

    /// Where it is remembered: (network, key).
    pub fn place(&self) -> Option<(i64, &str)> {
        Some((self.wire.network?, self.wire.key.as_deref()?))
    }
}

/// Puts `d` in `items`, replacing the one at its address (a scan sends
/// each device's newest state). Returns its index.
pub fn upsert(items: &mut Vec<Item>, d: Device) -> Option<usize> {
    let item = Item::new(d)?;
    match items.iter().position(|i| i.wire.addr == item.wire.addr) {
        Some(at) => {
            items[at] = item;
            Some(at)
        }
        None => {
            items.push(item);
            Some(items.len() - 1)
        }
    }
}

/// The devices of `items`, with `d` in place of the one with its network
/// and key (an edit's answer).
pub fn replace(items: &mut [Item], d: Device) {
    let Some(item) = Item::new(d) else { return };
    if let Some(slot) = items
        .iter_mut()
        .find(|i| i.place().is_some() && i.place() == item.place())
    {
        *slot = item;
    }
}

/// A row's badge: (CSS class, text, title) for New, Changed and Gone.
pub fn badge(d: &Device) -> Option<(&'static str, &'static str, String)> {
    match &d.status {
        DeviceStatus::Known => None,
        DeviceStatus::New => Some(("new", "New", "Never seen on this network before".into())),
        DeviceStatus::Changed(c) => Some(("changed", "Changed", c.join("; "))),
        DeviceStatus::Gone => Some((
            "gone",
            "Gone",
            "Remembered, and not found by the last scan of it".into(),
        )),
    }
}

/// One subnet's rows (Panopticon's grouping).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// "Office · 192.168.1.0/24", or the subnet.
    pub label: String,
    /// Indexes into the items, in the table's order.
    pub rows: Vec<usize>,
}

/// The /24 that holds `ip`, as `192.168.1.0/24`.
fn slash24(ip: Ipv4Addr) -> String {
    let o = ip.octets();
    format!("{}.{}.{}.0/24", o[0], o[1], o[2])
}

fn subnet_start(subnet: &str) -> u32 {
    subnet
        .split('/')
        .next()
        .and_then(|a| a.parse::<Ipv4Addr>().ok())
        .map_or(u32::MAX, u32::from)
}

/// `rows` grouped by the network each device is remembered in (its
/// name and subnet), else by the /24 that holds it; groups in address
/// order, rows keeping their order.
pub fn groups(items: &[Item], rows: &[usize], networks: &[Network]) -> Vec<Group> {
    let mut by: BTreeMap<(u32, String), Vec<usize>> = BTreeMap::new();
    for &i in rows {
        let Some(item) = items.get(i) else { continue };
        let label = item
            .wire
            .network
            .and_then(|id| networks.iter().find(|n| n.id == id))
            .map(network_label)
            .unwrap_or_else(|| slash24(item.dev.ip()));
        let start = item
            .wire
            .network
            .and_then(|id| networks.iter().find(|n| n.id == id))
            .map_or_else(
                || subnet_start(&slash24(item.dev.ip())),
                |n| subnet_start(&n.subnet),
            );
        by.entry((start, label)).or_default().push(i);
    }
    by.into_iter()
        .map(|((_, label), rows)| Group { label, rows })
        .collect()
}

/// "Office · 192.168.1.0/24", or the subnet alone.
pub fn network_label(n: &Network) -> String {
    match &n.name {
        Some(name) => format!("{name} \u{b7} {}", n.subnet),
        None => n.subnet.clone(),
    }
}

/// A saved host the device may be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub workspace: WorkspaceId,
    pub host: HostId,
    pub name: String,
    pub workspace_name: String,
}

fn bare(s: &str) -> String {
    s.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// The person's saved hosts, in any workspace, whose address is the
/// device's IP address or one of its host names (`nas.local`). Matched
/// here, since the server cannot read the vault. Sorted by workspace,
/// then name.
pub fn known_hosts(view: &VaultView, d: &DiscoveredDevice) -> Vec<Known> {
    let ip = d.ip().to_string();
    let names: Vec<String> = d.host_names.iter().map(|n| bare(n)).collect();
    let mut out = Vec::new();
    for w in &view.workspaces {
        for h in &w.hosts {
            let a = bare(&h.address);
            if a == ip || (!a.is_empty() && names.contains(&a)) {
                out.push(Known {
                    workspace: w.id(),
                    host: h.id,
                    name: h.name.clone(),
                    workspace_name: w.name().to_string(),
                });
            }
        }
    }
    // By name (the vault keeps hosts in no particular order).
    out.sort_by_cached_key(|k| (k.workspace_name.to_lowercase(), k.name.to_lowercase()));
    out
}

/// What to scan when nothing was typed: the server's first network the
/// relay allows.
pub fn default_targets(status: &Status) -> String {
    status
        .interfaces
        .iter()
        .find(|i| i.allowed)
        .map(|i| i.subnet.clone())
        .unwrap_or_default()
}

/// What the router answer lacks: said when no router answered the question.
pub const ROUTER_SILENT: &str =
    "The router did not answer. Check that SNMP is on there and the community string is right.";

/// `1 device`, `17 devices`.
fn devices_text(n: usize) -> String {
    match n {
        1 => "1 device".to_string(),
        n => format!("{n} devices"),
    }
}

/// How many addresses `ranges` (a scan's `checked`) names.
pub fn checked_count(ranges: &str) -> usize {
    parse_targets(ranges).map_or(0, |a| a.len())
}

/// The status line, as the app's: `Looking for devices: 120 of 254
/// addresses`, `Identifying 12 of 17 devices`, `17 devices, 3 new, 1 gone,
/// scanned just now`, `Stopped. 9 devices so far`. `checked`: the addresses
/// checked so far; `now_ms`: Unix milliseconds.
pub fn status_line(info: &ScanInfo, checked: usize, items: &[Item], now_ms: i64) -> String {
    let found = items
        .iter()
        .filter(|i| !matches!(i.wire.status, DeviceStatus::Gone))
        .count();
    let total = info.total as usize;
    match info.state {
        ScanState::Running => {
            let looked = checked.max(info.done as usize).min(total);
            if looked < total {
                return format!("Looking for devices: {looked} of {total} addresses");
            }
            let identified = items
                .iter()
                .filter(|i| i.dev.kind() != DeviceKind::Unknown)
                .count();
            format!("Identifying {} of {found} devices", identified.min(found))
        }
        ScanState::Stopped => format!("Stopped. {} so far", devices_text(found)),
        ScanState::Failed => "The scan failed.".into(),
        ScanState::Finished => {
            let mut parts = vec![devices_text(found)];
            let count =
                |f: fn(&DeviceStatus) -> bool| items.iter().filter(|i| f(&i.wire.status)).count();
            for (n, word) in [
                (count(|s| matches!(s, DeviceStatus::New)), "new"),
                (count(|s| matches!(s, DeviceStatus::Changed(_))), "changed"),
                (count(|s| matches!(s, DeviceStatus::Gone)), "gone"),
            ] {
                if n > 0 {
                    parts.push(format!("{n} {word}"));
                }
            }
            let at = info.ended_ms.unwrap_or(now_ms);
            parts.push(format!("scanned {}", age_text(now_ms - at)));
            parts.join(", ")
        }
    }
}

/// The addresses of a scan that answered with no MAC address (the server
/// is not on that network, so it cannot read them).
pub fn missing_macs(items: &[Item]) -> usize {
    items
        .iter()
        .filter(|i| i.dev.answering && i.dev.mac.is_none() && !i.dev.ip().is_loopback())
        .count()
}

/// What to say of a network the server is not on, once scanned: `None`
/// when it is on it, or nothing was scanned.
pub fn away_note(info: &ScanInfo, items: &[Item]) -> Option<String> {
    if info.attached || info.total == 0 {
        return None;
    }
    let missing = if info.state == ScanState::Running {
        0
    } else {
        missing_macs(items)
    };
    Some(page::away_text("The server", missing))
}

/// "Ask the router (SNMP)" is offered: the scan is done, the server is not
/// on its network and a MAC address is missing.
pub fn can_ask_router(info: &ScanInfo, items: &[Item]) -> bool {
    !info.attached && info.state == ScanState::Finished && missing_macs(items) > 0
}

/// "12,000 of 65,535".
pub fn thousands(n: u32) -> String {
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

/// How the device was found, for the details.
pub fn found_by(d: &DiscoveredDevice) -> &'static str {
    if d.arp_only {
        "The network's address table; it ignores ping"
    } else if d.ping {
        "Ping"
    } else {
        "An open port"
    }
}

/// The words of an address square, in the key and its tooltip.
pub fn square_words(s: page::Square) -> &'static str {
    match s {
        page::Square::Answered => "Answered",
        page::Square::Quiet => "Found, but ignores ping",
        page::Square::Nothing => "Nothing there",
        page::Square::Waiting => "Not checked yet",
        page::Square::Left => "Not in this scan",
    }
}

/// The class of an address square (`answered`, `quiet`, `nothing`,
/// `waiting`, `left`).
pub fn square_class(s: page::Square) -> &'static str {
    match s {
        page::Square::Answered => "answered",
        page::Square::Quiet => "quiet",
        page::Square::Nothing => "nothing",
        page::Square::Waiting => "waiting",
        page::Square::Left => "left",
    }
}

/// The share of the scan done, 0 to 100.
pub fn progress_percent(info: &ScanInfo) -> u32 {
    if info.total == 0 {
        return 100;
    }
    (u64::from(info.done) * 100 / u64::from(info.total)).min(100) as u32
}

/// What the end of a scan says: its summary lines, and the notes about
/// ping and refusals.
pub fn result_lines(r: &ScanResult) -> Vec<String> {
    let mut out = r.summary.clone();
    if !r.ping_available {
        out.push("Ping was not available to the server, so only ports were tried.".into());
    }
    if r.refusals_ignored {
        out.push(
            "Nearly every address refused connections, as a firewall in the way does, so \
             refusals were not counted as devices."
                .into(),
        );
    }
    if r.router_answered == Some(false) {
        out.push(ROUTER_SILENT.into());
    }
    if let Some(e) = &r.error {
        out.push(format!("The scan failed: {e}"));
    }
    out
}

/// "Started with 2 addresses left out: the server's relay rules do not
/// allow them."
pub fn left_out_text(s: &ScanStarted) -> Option<String> {
    match s.left_out {
        0 => None,
        1 => Some("1 address was left out: this server's relay rules do not allow it.".to_string()),
        n => Some(format!(
            "{n} addresses were left out: this server's relay rules do not allow them."
        )),
    }
}

/// The file an export is saved as: `opnterm-discovery-2026-12-04.csv`.
pub fn export_name(ext: &str, local_date: &str) -> String {
    format!("opnterm-discovery-{local_date}.{ext}")
}

/// The type choices of the details pane: (key, label), "Unknown" last.
pub fn kind_choices() -> Vec<(&'static str, &'static str)> {
    let mut v: Vec<(&str, &str)> = DeviceKind::ALL
        .iter()
        .filter(|k| **k != DeviceKind::Unknown)
        .map(|k| (k.key(), k.label()))
        .collect();
    v.sort_by_key(|(_, l)| *l);
    v
}

/// The person's name, type and notes for a device, from the details
/// pane's fields (blank clears each).
pub fn device_edit(name: &str, kind: &str, notes: &str) -> DeviceEdit {
    let some = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_string())
    };
    DeviceEdit {
        name: some(name),
        kind: some(kind),
        notes: some(notes),
    }
}

/// How often a schedule may run: (minutes, label).
pub const EVERY_CHOICES: [(u32, &str); 7] = [
    (15, "Every 15 minutes"),
    (30, "Every 30 minutes"),
    (60, "Every hour"),
    (180, "Every 3 hours"),
    (360, "Every 6 hours"),
    (720, "Every 12 hours"),
    (1440, "Every day"),
];

/// "Every hour", or "Every 45 minutes" for a time not in the list.
pub fn every_text(minutes: u32) -> String {
    EVERY_CHOICES
        .iter()
        .find(|(m, _)| *m == minutes)
        .map_or_else(
            || format!("Every {minutes} minutes"),
            |(_, l)| l.to_string(),
        )
}

/// What a device's details list: (label, value) lines in the app's
/// order, leaving out what is not known.
pub fn detail_lines(item: &Item) -> Vec<(&'static str, String)> {
    let d = &item.dev;
    let w = &item.wire;
    let mut out = vec![("Type", kind_text(d))];
    if let Some(os) = page::system_text(d) {
        out.push(("System", os));
    }
    if let Some(g) = page::group_text(d) {
        out.push(("Group", g));
    }
    if let Some(s) = d.uptime_s {
        out.push(("Running for", page::uptime_text(s)));
    }
    if let Some(ms) = d.clock_skew_ms {
        out.push(("Its clock", page::clock_text(ms, "the server")));
    }
    out.push(("Found by", found_by(d).to_string()));
    if !d.guess.why.is_empty() {
        out.push(("Why", d.guess.why.join(", ")));
    }
    out.push(("IP address", d.ip().to_string()));
    if let Some(m) = &d.mac {
        out.push(("MAC address", m.clone()));
        if let Some(from) = &d.mac_source {
            out.push(("MAC from", from.clone()));
        }
    }
    if let Some(v) = &d.vendor {
        out.push(("Manufacturer", v.clone()));
    }
    for (source, name) in &d.names {
        out.push(("Name", format!("{name} ({source})")));
    }
    if !d.host_names.is_empty() {
        out.push(("Host names", d.host_names.join(", ")));
    }
    if !d.services.is_empty() {
        out.push(("Bonjour", d.services.join(", ")));
    }
    if let Some(m) = &d.device_model {
        out.push(("Bonjour model", m.clone()));
    }
    if let Some(v) = &d.os_version {
        out.push(("Bonjour OS version", v.clone()));
    }
    if let Some(m) = &d.upnp_model {
        out.push(("UPnP model", m.clone()));
    }
    if let Some(m) = &d.upnp_manufacturer {
        out.push(("UPnP maker", m.clone()));
    }
    if let Some(g) = &d.workgroup {
        out.push(("Workgroup", g.clone()));
    }
    if let Some(s) = &d.sys_descr {
        out.push(("SNMP", s.clone()));
    }
    if let Some(b) = &d.ssh_banner {
        out.push(("SSH", b.clone()));
    }
    for p in &d.web {
        let what: Vec<&str> = [p.title.as_deref(), p.server.as_deref(), p.realm.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        if !what.is_empty() {
            out.push((
                "Web",
                format!("{} (port {})", what.join(" \u{b7} "), p.port),
            ));
        }
    }
    if let Some(us) = d.rtt_us {
        out.push(("Response", rtt_text(us)));
    }
    if let Some(t) = d.ttl {
        out.push(("TTL", t.to_string()));
    }
    if !w.heard.is_empty() {
        out.push(("Heard", w.heard.join(", ")));
    }
    if let Some(h) = &w.dhcp_hostname {
        out.push(("DHCP name", h.clone()));
    }
    if let Some(v) = &w.dhcp_vendor {
        out.push(("DHCP vendor", v.clone()));
    }
    if let DeviceStatus::Changed(c) = &w.status {
        for change in c {
            out.push(("Changed", change.clone()));
        }
    }
    if !w.addresses.is_empty() {
        out.push(("Addresses", w.addresses.join(", ")));
    }
    if !w.other_names.is_empty() {
        out.push(("Other names", w.other_names.join(", ")));
    }
    let kinds: Vec<&str> = w
        .kinds_seen
        .iter()
        .filter_map(|k| DeviceKind::from_key(k))
        .map(DeviceKind::label)
        .collect();
    if kinds.len() > 1 {
        out.push(("Types seen", kinds.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::FolderId;
    use opnterm_core::model::{Host, HostSettings, Protocol, Workspace, WorkspaceKind};
    use opnterm_core::order::OrderKey;

    use crate::view::WorkspaceView;

    fn dev(addr: &str) -> Device {
        Device {
            addr: addr.into(),
            kind: "unknown".into(),
            kind_label: "Unknown".into(),
            ..Default::default()
        }
    }

    fn net(id: i64, subnet: &str, name: Option<&str>) -> Network {
        Network {
            id,
            subnet: subnet.into(),
            name: name.map(str::to_string),
            gateway_mac: None,
            first_seen_ms: 0,
            last_seen_ms: 0,
            devices: 0,
            email: None,
            mine: true,
        }
    }

    #[test]
    fn a_scan_replaces_a_device_by_address() {
        let mut items = Vec::new();
        assert_eq!(upsert(&mut items, dev("10.0.0.5")), Some(0));
        assert_eq!(upsert(&mut items, dev("10.0.0.6")), Some(1));
        let mut newer = dev("10.0.0.5");
        newer.name = Some("nas".into());
        assert_eq!(upsert(&mut items, newer), Some(0));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].dev.title(), "nas");
        assert_eq!(upsert(&mut items, dev("fe80::1")), None);
    }

    #[test]
    fn an_edit_replaces_the_device_with_its_key() {
        let mut a = dev("10.0.0.5");
        a.network = Some(3);
        a.key = Some("mac/aa".into());
        let mut items = vec![
            Item::new(a.clone()).unwrap(),
            Item::new(dev("10.0.0.6")).unwrap(),
        ];
        a.user_name = Some("Printer".into());
        replace(&mut items, a);
        assert_eq!(items[0].dev.title(), "Printer");
        // One without a key is never replaced.
        replace(&mut items, dev("10.0.0.6"));
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn rows_are_grouped_by_network_then_by_slash_24() {
        let mut a = dev("192.168.1.20");
        a.network = Some(7);
        let b = dev("10.0.0.9");
        let c = dev("10.0.0.3");
        let items: Vec<Item> = [a, b, c].into_iter().filter_map(Item::new).collect();
        let nets = [net(7, "192.168.1.0/24", Some("Office"))];
        let g = groups(&items, &[0, 1, 2], &nets);
        assert_eq!(
            g,
            vec![
                Group {
                    label: "10.0.0.0/24".into(),
                    rows: vec![1, 2],
                },
                Group {
                    label: "Office \u{b7} 192.168.1.0/24".into(),
                    rows: vec![0],
                },
            ]
        );
    }

    #[test]
    fn columns_as_in_the_app_kept_as_text() {
        let mut p = columns_from_text(None);
        assert!(!visible_columns(&p).contains(&Column::Mac));
        assert!(!menu_columns(&p).contains(&Column::Rtt));
        assert_eq!(columns_from_text(Some("not json")), p);
        p.toggle(Column::Mac);
        assert!(visible_columns(&p).contains(&Column::Mac));
        // One place a click, also past the column that is not offered.
        let at = |p: &DiscoveryPrefs, c| menu_columns(p).iter().position(|x| *x == c).unwrap();
        let was = at(&p, Column::FirstSeen);
        move_column(&mut p, Column::FirstSeen, -1);
        assert_eq!(at(&p, Column::FirstSeen), was - 1);
        assert_eq!(columns_from_text(Some(&columns_to_text(&p))), p);
    }

    #[test]
    fn badges_for_new_changed_and_gone() {
        let mut d = dev("10.0.0.5");
        assert_eq!(badge(&d), None);
        d.status = DeviceStatus::New;
        assert_eq!(badge(&d).unwrap().1, "New");
        d.status = DeviceStatus::Changed(vec!["Port 22 opened".into(), "New name".into()]);
        assert_eq!(badge(&d).unwrap().2, "Port 22 opened; New name");
        d.status = DeviceStatus::Gone;
        assert_eq!(badge(&d).unwrap().0, "gone");
    }

    fn view(hosts: &[(&str, &str)]) -> VaultView {
        let ws = WorkspaceId::new();
        let mut key = OrderKey::between(None, None);
        let hosts = hosts
            .iter()
            .map(|(name, address)| {
                key = OrderKey::between(Some(&key), None);
                Host {
                    id: HostId::new(),
                    workspace: ws,
                    folder: None::<FolderId>,
                    name: (*name).into(),
                    protocol: Protocol::Ssh,
                    address: (*address).into(),
                    port: None,
                    order_key: key.clone(),
                    settings: HostSettings::default(),
                }
            })
            .collect();
        VaultView {
            workspaces: vec![WorkspaceView {
                workspace: Some(Workspace {
                    id: ws,
                    name: "Home".into(),
                    kind: WorkspaceKind::Local,
                    defaults: HostSettings::default(),
                }),
                hosts,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn saved_hosts_match_by_address_or_host_name() {
        let v = view(&[
            ("web", "10.0.0.5"),
            ("nas", "NAS.local."),
            ("other", "10.0.0.50"),
        ]);
        let mut d = dev("10.0.0.5");
        d.host_names = vec!["nas.local".into()];
        let it = Item::new(d).unwrap();
        let k = known_hosts(&v, &it.dev);
        let names: Vec<&str> = k.iter().map(|k| k.name.as_str()).collect();
        assert_eq!(names, vec!["nas", "web"], "by name");
        assert_eq!(k[0].workspace_name, "Home");
        let none = Item::new(dev("10.0.0.6")).unwrap();
        assert!(known_hosts(&v, &none.dev).is_empty());
    }

    fn info(state: ScanState, done: u32, total: u32) -> ScanInfo {
        ScanInfo {
            id: uuid::Uuid::nil(),
            targets: "10.0.0.0/24".into(),
            state,
            started_ms: 0,
            ended_ms: None,
            done,
            total,
            found: 0,
            scheduled: false,
            email: None,
            mine: true,
            attached: false,
        }
    }

    #[test]
    fn the_status_line_follows_the_scan() {
        let mut typed = dev("10.0.0.5");
        typed.kind = "nas".into();
        let mut fresh = dev("10.0.0.6");
        fresh.status = DeviceStatus::New;
        let mut gone = dev("10.0.0.7");
        gone.status = DeviceStatus::Gone;
        let items: Vec<Item> = [typed, fresh, gone]
            .into_iter()
            .filter_map(Item::new)
            .collect();
        let running = info(ScanState::Running, 120, 254);
        assert_eq!(
            status_line(&running, 120, &[], 0),
            "Looking for devices: 120 of 254 addresses"
        );
        // The checked ranges are ahead of the count.
        assert_eq!(
            status_line(&running, 200, &[], 0),
            "Looking for devices: 200 of 254 addresses"
        );
        let all = info(ScanState::Running, 254, 254);
        assert_eq!(
            status_line(&all, 254, &items, 0),
            "Identifying 1 of 2 devices"
        );
        let mut done = info(ScanState::Finished, 254, 254);
        done.ended_ms = Some(1000);
        assert_eq!(
            status_line(&done, 254, &items, 2000),
            "2 devices, 1 new, 1 gone, scanned just now"
        );
        let stopped = info(ScanState::Stopped, 9, 254);
        assert_eq!(
            status_line(&stopped, 9, &items, 0),
            "Stopped. 2 devices so far"
        );
        assert_eq!(checked_count("10.0.0.1-20, 10.0.0.30"), 21);
        assert_eq!(checked_count(""), 0);
        assert_eq!(progress_percent(&running), 47);
    }

    #[test]
    fn asking_the_router_is_for_networks_the_server_is_not_on() {
        let mut quiet = dev("10.0.0.5");
        quiet.answering = true;
        let items = vec![Item::new(quiet).unwrap()];
        let done = info(ScanState::Finished, 254, 254);
        assert_eq!(missing_macs(&items), 1);
        assert!(can_ask_router(&done, &items));
        assert!(
            away_note(&done, &items)
                .unwrap()
                .contains("1 device has no MAC")
        );
        let mut here = done.clone();
        here.attached = true;
        assert!(!can_ask_router(&here, &items));
        assert_eq!(away_note(&here, &items), None);
        assert!(!can_ask_router(&info(ScanState::Running, 5, 254), &items));
        let silent = ScanResult {
            ping_available: true,
            refusals_ignored: false,
            summary: vec![],
            networks: vec![],
            gone: vec![],
            error: None,
            router_answered: Some(false),
        };
        assert_eq!(result_lines(&silent), vec![ROUTER_SILENT.to_string()]);
    }

    #[test]
    fn progress_and_result_texts() {
        let info = info(ScanState::Running, 127, 254);
        assert_eq!(progress_percent(&info), 50);
        let r = ScanResult {
            ping_available: false,
            refusals_ignored: false,
            summary: vec!["2 new".into()],
            networks: vec![],
            gone: vec![],
            error: None,
            router_answered: None,
        };
        assert_eq!(result_lines(&r).len(), 2);
        let s = ScanStarted {
            id: uuid::Uuid::nil(),
            total: 10,
            left_out: 2,
        };
        assert!(left_out_text(&s).unwrap().starts_with("2 addresses"));
        assert_eq!(thousands(65535), "65,535");
        assert_eq!(thousands(12), "12");
    }

    #[test]
    fn edits_clear_blank_fields() {
        let e = device_edit("  Printer ", "", " ");
        assert_eq!(e.name.as_deref(), Some("Printer"));
        assert_eq!((e.kind, e.notes), (None, None));
        assert!(kind_choices().iter().all(|(k, _)| *k != "unknown"));
        assert_eq!(every_text(60), "Every hour");
        assert_eq!(every_text(45), "Every 45 minutes");
        assert_eq!(
            export_name("csv", "2026-12-04"),
            "opnterm-discovery-2026-12-04.csv"
        );
    }

    #[test]
    fn the_details_show_the_history() {
        let mut d = dev("10.0.0.5");
        d.addresses = vec!["10.0.0.5".into(), "10.0.0.9".into()];
        d.other_names = vec!["old".into()];
        d.kinds_seen = vec!["nas".into(), "unknown".into()];
        let lines = detail_lines(&Item::new(d).unwrap());
        let has = |l: &str, v: &str| lines.iter().any(|(a, b)| *a == l && b == v);
        assert!(has("Addresses", "10.0.0.5, 10.0.0.9"), "{lines:?}");
        assert!(has("Other names", "old"), "{lines:?}");
        assert!(has("Types seen", "NAS, Unknown device"), "{lines:?}");
    }
}
