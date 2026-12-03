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
    assert_eq!(rows[1].existing.as_deref(), Some("nas"));
    assert!(rows[2].existing.is_none() && rows[2].selected);
    assert_eq!(rows[2].protocol, Protocol::Telnet);
    assert_eq!(rows[2].host_name(), "10.0.0.10");
    assert_eq!(rows[0].host_name(), "core-sw-01.lan");
    assert_eq!(found_text(&rows), "Found 3 devices (2 already saved).");
    assert_eq!(add_label(&rows), "Add 1 host");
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
