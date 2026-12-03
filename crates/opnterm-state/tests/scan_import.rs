// SPDX-License-Identifier: GPL-3.0-or-later
mod common;
use common::*;
use opnterm_core::model::Protocol;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_state::*;

fn dev(addr: &str, name: Option<&str>, ports: &[u16], ping: bool) -> FoundDevice {
    FoundDevice {
        addr: addr.parse().unwrap(),
        name: name.map(str::to_string),
        names: name
            .map(|n| vec![("DNS".to_string(), n.to_string())])
            .unwrap_or_default(),
        model: None,
        host_names: name.map(|n| vec![n.to_string()]).unwrap_or_default(),
        ping,
        open_ports: ports.to_vec(),
        mac: None,
        vendor: None,
        arp_only: false,
    }
}

#[test]
fn protocol_and_text() {
    assert_eq!(suggested_protocol(&[22, 23]), Protocol::Ssh);
    assert_eq!(suggested_protocol(&[23, 80]), Protocol::Telnet);
    assert_eq!(suggested_protocol(&[443]), Protocol::Ssh);
    assert_eq!(
        answered_text(&dev("10.0.0.1", None, &[22, 443], true)),
        "SSH, HTTPS, ping"
    );
    assert_eq!(answered_text(&dev("10.0.0.1", None, &[], true)), "Ping");
    assert_eq!(
        answered_text(&dev("10.0.0.1", None, &[], false)),
        "Answered"
    );
    let arp = FoundDevice {
        mac: Some("b8:27:eb:12:34:56".into()),
        vendor: Some("Raspberry Pi Foundation".into()),
        arp_only: true,
        ..dev("10.0.0.1", None, &[], false)
    };
    assert_eq!(answered_text(&arp), "ARP only");
    assert_eq!(
        answered_text(&dev("10.0.0.1", None, &[8080], false)),
        "Port 8080"
    );
}

#[test]
fn rows_mark_saved_hosts() {
    let w = ws();
    let mut snap = WorkspaceSnapshot::default();
    let mut saved = host(&w, None, "core-sw-01", 1);
    saved.address = "10.0.0.2".into();
    let mut by_name = host(&w, None, "nas", 2);
    by_name.address = "NAS.lan".into();
    snap.hosts = vec![saved, by_name];
    let rows = scan_rows(
        vec![
            dev("10.0.0.10", None, &[23], false),
            dev("10.0.0.2", Some("core-sw-01.lan"), &[22], true),
            dev("10.0.0.9", Some("nas.lan"), &[443], false),
        ],
        &snap,
    );
    // Sorted by address, numerically.
    let addrs: Vec<String> = rows.iter().map(|r| r.device.addr.to_string()).collect();
    assert_eq!(addrs, ["10.0.0.2", "10.0.0.9", "10.0.0.10"]);
    assert_eq!(rows[0].existing.as_deref(), Some("core-sw-01"));
    assert!(!rows[0].selected);
    // Matched by name only: a hint, and the row stays ticked.
    assert_eq!(rows[1].existing, None);
    assert_eq!(rows[1].maybe_saved.as_deref(), Some("nas"));
    assert_eq!(
        maybe_saved_text(&rows[1]).as_deref(),
        Some("may be saved as nas")
    );
    assert!(rows[1].selected);
    assert!(rows[2].existing.is_none() && rows[2].selected);
    assert_eq!(rows[2].protocol, Protocol::Telnet);
    assert_eq!(rows[2].host_name(), "10.0.0.10");
    assert_eq!(rows[0].host_name(), "core-sw-01.lan");
    assert_eq!(found_text(&rows), "Found 3 devices (1 already saved).");
    assert_eq!(add_label(&rows), "Add 2 hosts");
    assert_eq!(found_text(&[]), "No devices answered.");
}

#[test]
fn hosts_go_after_existing_ones() {
    let w = ws();
    let f = folder(&w, None, "Network", 1);
    let mut snap = WorkspaceSnapshot::default();
    let existing = host(&w, Some(f.id), "edge-fw", 5);
    snap.hosts = vec![existing.clone()];
    snap.folders = vec![f.clone()];
    let mut rows = scan_rows(
        vec![
            dev("10.0.0.3", Some("sw3"), &[22], true),
            dev("10.0.0.4", None, &[23], true),
            dev("10.0.0.5", None, &[], true),
        ],
        &snap,
    );
    rows[2].selected = false;
    let hosts = hosts_from_rows(&rows, w.id, Some(f.id), &snap);
    assert_eq!(hosts.len(), 2);
    assert_eq!(hosts[0].name, "sw3");
    assert_eq!(hosts[1].protocol, Protocol::Telnet);
    assert!(
        hosts
            .iter()
            .all(|h| h.folder == Some(f.id) && h.workspace == w.id)
    );
    assert!(existing.order_key < hosts[0].order_key);
    assert!(hosts[0].order_key < hosts[1].order_key);
    assert_eq!(
        added_text(2, "Network"),
        "Added 2 hosts to \u{201c}Network\u{201d}."
    );
    assert_eq!(
        added_text(1, "Home"),
        "Added 1 host to \u{201c}Home\u{201d}."
    );
}

#[test]
fn best_names_and_late_updates() {
    let w = ws();
    let mut snap = WorkspaceSnapshot::default();
    let mut tv = host(&w, None, "Living room TV", 1);
    tv.address = "LivingRoom-TV.local".into();
    snap.hosts = vec![tv];
    let mut rows = scan_rows(
        vec![
            dev("10.0.0.7", None, &[], true),
            dev("10.0.0.8", None, &[22], true),
        ],
        &snap,
    );
    assert!(rows.iter().all(|r| r.selected && r.existing.is_none()));
    assert_eq!(names_text(&rows[0].device), None);

    // Names arrive after the sweep: the best becomes the host name.
    let phone = FoundDevice {
        name: Some("Sean\u{2019}s iPhone".into()),
        names: vec![
            ("Bonjour".into(), "Sean\u{2019}s iPhone".into()),
            ("DNS".into(), "seans-iphone.lan".into()),
        ],
        ..dev("10.0.0.8", None, &[22], true)
    };
    rows[1].protocol = Protocol::Telnet;
    update_row(&mut rows[1], phone, &snap);
    assert_eq!(rows[1].host_name(), "Sean\u{2019}s iPhone");
    assert_eq!(
        names_text(&rows[1].device).as_deref(),
        Some("names: Bonjour \u{2192} Sean\u{2019}s iPhone, DNS \u{2192} seans-iphone.lan")
    );
    // The user's choices stay.
    assert!(rows[1].selected);
    assert_eq!(rows[1].protocol, Protocol::Telnet);

    // A name that matches a saved host's address unticks the row.
    // Only host names are matched, and only as a hint: an instance name
    // equal to a saved address is not.
    let tv = FoundDevice {
        name: Some("LivingRoom-TV".into()),
        names: vec![("Bonjour".into(), "LivingRoom-TV".into())],
        ..dev("10.0.0.7", None, &[], true)
    };
    update_row(&mut rows[0], tv.clone(), &snap);
    assert_eq!(rows[0].maybe_saved, None);
    let tv = FoundDevice {
        host_names: vec!["LivingRoom-TV.local.".into()],
        ..tv
    };
    update_row(&mut rows[0], tv, &snap);
    assert_eq!(rows[0].existing, None);
    assert_eq!(rows[0].maybe_saved.as_deref(), Some("Living room TV"));
    assert!(rows[0].selected);
    rows[0].selected = false;
    let hosts = hosts_from_rows(&rows, w.id, None, &snap);
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].name, "Sean\u{2019}s iPhone");
    assert_eq!(hosts[0].address, "10.0.0.8");
}

#[test]
fn name_matches_are_hints_and_never_beat_addresses() {
    let w = ws();
    let mut snap = WorkspaceSnapshot::default();
    let mut pi = host(&w, None, "Kitchen Pi", 1);
    pi.address = "raspberrypi.local".into();
    let mut nas = host(&w, None, "NAS", 2);
    nas.address = "10.0.0.20".into();
    snap.hosts = vec![pi, nas];
    let pi = |addr: &str| FoundDevice {
        host_names: vec!["raspberrypi.local.".into()],
        ..dev(addr, Some("raspberrypi"), &[22], true)
    };
    // Two Pis share the name: neither is hidden, both get the hint.
    let rows = scan_rows(vec![pi("10.0.0.11"), pi("10.0.0.12")], &snap);
    for r in &rows {
        assert!(r.selected && r.existing.is_none());
        assert_eq!(r.maybe_saved.as_deref(), Some("Kitchen Pi"));
    }
    // A device at a saved address whose name matches another saved host:
    // the address wins.
    let rows = scan_rows(vec![pi("10.0.0.20")], &snap);
    assert_eq!(rows[0].existing.as_deref(), Some("NAS"));
    assert_eq!(rows[0].maybe_saved, None);
    assert!(!rows[0].selected);
}
