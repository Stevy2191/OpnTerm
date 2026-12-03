// SPDX-License-Identifier: GPL-3.0-or-later
//! Remembered networks and devices (Discovery part 5): recognising a
//! network, matching devices across scans, New / Changed / Gone, the
//! summary, the user's names, types and notes, and the store round trip.

use std::net::Ipv4Addr;

use opnterm_core::discovery_store::{DiscoveryDb, NetworkRow};
use opnterm_core::store::Store;
use opnterm_state::device_kind::{DeviceKey, DeviceKind, DeviceOverrides, MAX_USER_NOTES};
use opnterm_state::discovery::{DiscoveredDevice, apply_overrides, device_id, mac_counts};
use opnterm_state::inventory::*;

fn v4(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

fn dev(ip: &str, mac: Option<&str>, name: Option<&str>, ports: &[u16]) -> DiscoveredDevice {
    DiscoveredDevice {
        addr: Some(v4(ip)),
        mac: mac.map(str::to_string),
        name: name.map(str::to_string),
        open_ports: ports.to_vec(),
        ..Default::default()
    }
}

fn all(_: Ipv4Addr) -> bool {
    true
}

const PROBED: &[u16] = &[22, 80, 443];

fn row(id: i64, subnet: &str, mac: Option<&str>, wifi: Option<&str>) -> NetworkRow {
    NetworkRow {
        id,
        subnet: subnet.into(),
        gateway_mac: mac.map(str::to_string),
        wifi: wifi.map(str::to_string),
        name: None,
        first_seen: 0,
        last_seen: 0,
        devices: 0,
    }
}

fn seen<'a>(subnet: &'a str, mac: Option<&'a str>, wifi: Option<&'a str>) -> SeenNetwork<'a> {
    SeenNetwork {
        subnet,
        gateway_mac: mac,
        wifi,
    }
}

// --- Networks -------------------------------------------------------------

#[test]
fn a_network_is_known_by_subnet_and_gateway_mac() {
    let rows = [
        row(1, "192.168.1.0/24", Some("a4:83:e7:01:02:03"), Some("Home")),
        row(2, "192.168.1.0/24", Some("02:00:00:00:00:02"), None),
        row(3, "10.0.0.0/24", Some("a4:83:e7:01:02:03"), None),
    ];
    let m = |s| match_network(&rows, &s);
    // Any case; the Wi-Fi name does not matter once the MAC is known.
    assert_eq!(
        m(seen(
            "192.168.1.0/24",
            Some("A4:83:E7:01:02:03"),
            Some("Other")
        )),
        NetworkMatch::Known(1)
    );
    assert_eq!(
        m(seen("192.168.1.0/24", Some("02:00:00:00:00:02"), None)),
        NetworkMatch::Known(2)
    );
    // Same subnet, another gateway: another network (a hotel, a customer).
    assert_eq!(
        m(seen("192.168.1.0/24", Some("02:00:00:00:00:09"), None)),
        NetworkMatch::New
    );
    // Same gateway MAC, other subnet: another network too.
    assert_eq!(
        m(seen("10.0.1.0/24", Some("a4:83:e7:01:02:03"), None)),
        NetworkMatch::New
    );
    assert_eq!(
        match_network(&[], &seen("10.0.0.0/24", None, None)),
        NetworkMatch::New
    );
}

#[test]
fn a_network_first_seen_without_its_gateway_mac() {
    let rows = [row(1, "192.168.1.0/24", None, Some("Home"))];
    // The MAC is learned now: still that network.
    assert_eq!(
        match_network(
            &rows,
            &seen("192.168.1.0/24", Some("a4:83:e7:01:02:03"), Some("Home"))
        ),
        NetworkMatch::Known(1)
    );
    // Unless the Wi-Fi name says it is another.
    assert_eq!(
        match_network(
            &rows,
            &seen("192.168.1.0/24", Some("a4:83:e7:01:02:03"), Some("Cafe"))
        ),
        NetworkMatch::New
    );
}

#[test]
fn a_network_seen_without_its_gateway_mac() {
    let rows = [
        row(1, "192.168.1.0/24", Some("a4:83:e7:01:02:03"), Some("Home")),
        row(2, "192.168.1.0/24", Some("02:00:00:00:00:02"), Some("Cafe")),
        row(3, "172.17.0.0/16", None, None),
        row(4, "10.0.0.0/24", Some("02:00:00:00:00:04"), None),
    ];
    let m = |s| match_network(&rows, &s);
    // The Wi-Fi name tells which.
    assert_eq!(
        m(seen("192.168.1.0/24", None, Some("Cafe"))),
        NetworkMatch::Known(2)
    );
    // Nothing tells which.
    assert_eq!(m(seen("192.168.1.0/24", None, None)), NetworkMatch::Unsure);
    // A network with no gateway at all (a Docker bridge, a lab switch).
    assert_eq!(m(seen("172.17.0.0/16", None, None)), NetworkMatch::Known(3));
    // One candidate, but it has a gateway MAC that was not seen: it may be
    // another network with the same subnet.
    assert_eq!(m(seen("10.0.0.0/24", None, None)), NetworkMatch::Unsure);
    // A Wi-Fi name no remembered network on this subnet has.
    assert_eq!(
        m(seen("192.168.1.0/24", None, Some("Airport"))),
        NetworkMatch::New
    );
    assert_eq!(m(seen("192.168.9.0/24", None, None)), NetworkMatch::New);
}

#[test]
fn network_labels() {
    let mut r = row(1, "192.168.1.0/24", None, None);
    assert_eq!(network_label(&r), "192.168.1.0/24");
    r.wifi = Some("Home".into());
    assert_eq!(network_label(&r), "Home");
    r.name = Some("Home office".into());
    assert_eq!(network_label(&r), "Home office");
}

// --- Devices --------------------------------------------------------------

#[test]
fn the_same_network_scanned_twice() {
    let mut inv = Inventory::default();
    let scan1 = [
        dev(
            "192.168.1.1",
            Some("a4:83:e7:01:02:03"),
            Some("router"),
            &[80, 443],
        ),
        dev("192.168.1.20", Some("b8:27:eb:12:34:56"), Some("pi"), &[22]),
    ];
    let r = inv.apply_scan(&scan1, all, PROBED, 1_000);
    assert_eq!(r.statuses, [DeviceStatus::New, DeviceStatus::New]);
    assert!(r.summary.first_scan);
    assert_eq!(
        r.summary.text(),
        "First scan of this network: 2 devices remembered"
    );
    assert_eq!(r.write.len(), 2);
    assert!(r.removed.is_empty());

    // The same devices again, and a new one.
    let mut scan2 = scan1.to_vec();
    scan2.push(dev(
        "192.168.1.30",
        Some("00:11:32:aa:bb:cc"),
        Some("nas"),
        &[443],
    ));
    let r = inv.apply_scan(&scan2, all, PROBED, 2_000);
    assert_eq!(
        r.statuses,
        [DeviceStatus::Known, DeviceStatus::Known, DeviceStatus::New]
    );
    assert_eq!(
        r.summary,
        ScanSummary {
            new: 1,
            changed: 0,
            gone: 0,
            first_scan: false
        }
    );
    assert_eq!(r.summary.text(), "1 new");
    let pi = inv.get("mac/b8:27:eb:12:34:56").unwrap();
    assert_eq!((pi.first_seen, pi.last_seen), (1_000, 2_000));
    assert_eq!(pi.ips.len(), 1);

    // Nothing new at all.
    let r = inv.apply_scan(&scan2, all, PROBED, 3_000);
    assert_eq!(r.summary.text(), "No changes since the last scan");
}

#[test]
fn a_device_that_moved_is_the_same_device() {
    let mut inv = Inventory::default();
    inv.apply_scan(
        &[dev(
            "192.168.1.20",
            Some("B8:27:EB:12:34:56"),
            Some("pi"),
            &[22],
        )],
        all,
        PROBED,
        1_000,
    );
    let r = inv.apply_scan(
        &[dev(
            "192.168.1.42",
            Some("b8:27:eb:12:34:56"),
            Some("pi"),
            &[22],
        )],
        all,
        PROBED,
        2_000,
    );
    assert_eq!(
        r.statuses,
        [DeviceStatus::Changed(vec![Change::Ip(v4("192.168.1.20"))])]
    );
    assert_eq!(r.summary.text(), "1 changed");
    // The old address is not reported as a gone device.
    assert!(r.gone.is_empty());
    let pi = inv.get("mac/b8:27:eb:12:34:56").unwrap();
    assert_eq!(pi.ip(), Some(v4("192.168.1.42")));
    let history: Vec<Ipv4Addr> = pi.ips.iter().map(|s| s.ip).collect();
    assert_eq!(history, [v4("192.168.1.20"), v4("192.168.1.42")]);
    assert_eq!(pi.ips[0].last_seen, 1_000);

    // Back to its first address: it moves to the end, not added twice.
    inv.apply_scan(
        &[dev(
            "192.168.1.20",
            Some("b8:27:eb:12:34:56"),
            Some("pi"),
            &[22],
        )],
        all,
        PROBED,
        3_000,
    );
    let pi = inv.get("mac/b8:27:eb:12:34:56").unwrap();
    let history: Vec<Ipv4Addr> = pi.ips.iter().map(|s| s.ip).collect();
    assert_eq!(history, [v4("192.168.1.42"), v4("192.168.1.20")]);
    assert_eq!((pi.ips[1].first_seen, pi.ips[1].last_seen), (1_000, 3_000));
}

#[test]
fn ip_history_is_capped() {
    let mut inv = Inventory::default();
    for i in 0..(MAX_IP_HISTORY as i64 + 5) {
        let ip = format!("10.0.0.{}", i + 1);
        inv.apply_scan(
            &[dev(&ip, Some("02:00:00:00:00:01"), None, &[])],
            all,
            &[],
            i,
        );
    }
    let d = inv.get("mac/02:00:00:00:00:01").unwrap();
    assert_eq!(d.ips.len(), MAX_IP_HISTORY);
    assert_eq!(d.ip(), Some(v4(&format!("10.0.0.{}", MAX_IP_HISTORY + 5))));
}

#[test]
fn names_types_and_ports_changes() {
    let mut inv = Inventory::default();
    let mut d = dev(
        "10.0.0.5",
        Some("02:00:00:00:00:05"),
        Some("printer"),
        &[80, 443],
    );
    d.guess.kind = DeviceKind::Printer;
    inv.apply_scan(std::slice::from_ref(&d), all, PROBED, 1);

    let mut d2 = dev(
        "10.0.0.5",
        Some("02:00:00:00:00:05"),
        Some("office-printer"),
        &[22, 80],
    );
    d2.guess.kind = DeviceKind::LinuxServer;
    let r = inv.apply_scan(&[d2], all, PROBED, 2);
    assert_eq!(
        r.statuses,
        [DeviceStatus::Changed(vec![
            Change::Name("printer".into()),
            Change::PortsOpened(vec![22]),
            Change::PortsClosed(vec![443]),
        ])]
    );
    let rec = inv.get("mac/02:00:00:00:00:05").unwrap();
    assert_eq!(rec.names, ["printer", "office-printer"]);
    // Stored as DeviceKind keys.
    assert_eq!(rec.kinds, ["printer", "linux_server"]);
    assert_eq!(rec.ports, [22, 80]);
    assert_eq!(rec.name.as_deref(), Some("office-printer"));

    // A scan that found no name keeps the last one and is no change.
    let r = inv.apply_scan(
        &[dev("10.0.0.5", Some("02:00:00:00:00:05"), None, &[22, 80])],
        all,
        PROBED,
        3,
    );
    assert_eq!(r.statuses, [DeviceStatus::Known]);
    assert_eq!(
        inv.get("mac/02:00:00:00:00:05").unwrap().name.as_deref(),
        Some("office-printer")
    );
}

#[test]
fn ports_not_tried_are_not_closed() {
    let mut inv = Inventory::default();
    inv.apply_scan(
        &[dev(
            "10.0.0.5",
            Some("02:00:00:00:00:05"),
            None,
            &[22, 8080],
        )],
        all,
        &[22, 8080],
        1,
    );
    // A quick scan of port 22 only: 8080 is still taken as open.
    let r = inv.apply_scan(
        &[dev("10.0.0.5", Some("02:00:00:00:00:05"), None, &[22])],
        all,
        &[22],
        2,
    );
    assert_eq!(r.statuses, [DeviceStatus::Known]);
    assert_eq!(inv.get("mac/02:00:00:00:00:05").unwrap().ports, [22, 8080]);
    // The ports tried are not known: nothing is taken as closed.
    let r = inv.apply_scan(
        &[dev("10.0.0.5", Some("02:00:00:00:00:05"), None, &[])],
        all,
        &[],
        3,
    );
    assert_eq!(r.statuses, [DeviceStatus::Known]);
    assert_eq!(inv.get("mac/02:00:00:00:00:05").unwrap().ports, [22, 8080]);
}

#[test]
fn gone_only_where_the_scan_looked() {
    let mut inv = Inventory::default();
    inv.apply_scan(
        &[
            dev("192.168.1.10", Some("02:00:00:00:00:10"), Some("tv"), &[]),
            dev("192.168.1.200", Some("02:00:00:00:00:c8"), None, &[]),
        ],
        all,
        PROBED,
        1_000,
    );
    // A scan of 192.168.1.0/25 that found nothing.
    let low = |ip: Ipv4Addr| ip.octets()[3] < 128;
    let r = inv.apply_scan(&[], low, PROBED, 2_000);
    assert_eq!(r.gone.len(), 1);
    let g = &r.gone[0];
    assert_eq!(g.title, "tv");
    assert_eq!(g.ip, Some(v4("192.168.1.10")));
    assert_eq!(g.mac.as_deref(), Some("02:00:00:00:00:10"));
    assert_eq!(g.last_seen, 1_000);
    assert_eq!(r.summary.text(), "1 gone");
    // Gone devices are remembered, not written or removed.
    assert!(r.write.is_empty() && r.removed.is_empty());
    assert_eq!(inv.len(), 2);
}

#[test]
fn summary_texts() {
    let s = |new, changed, gone| ScanSummary {
        new,
        changed,
        gone,
        first_scan: false,
    };
    assert_eq!(s(3, 0, 1).text(), "3 new, 1 gone");
    assert_eq!(s(1, 2, 3).text(), "1 new, 2 changed, 3 gone");
    let first = ScanSummary {
        first_scan: true,
        ..s(0, 0, 0)
    };
    assert_eq!(first.text(), "No devices found");
    assert_eq!(
        ScanSummary { new: 1, ..first }.text(),
        "First scan of this network: 1 device remembered"
    );
}

#[test]
fn change_texts() {
    assert_eq!(
        change_text(&Change::Ip(v4("10.0.0.1"))),
        "New address (was 10.0.0.1)"
    );
    assert_eq!(change_text(&Change::Name("pi".into())), "New name (was pi)");
    assert_eq!(
        change_text(&Change::PortsOpened(vec![22])),
        "Port 22 opened"
    );
    assert_eq!(
        change_text(&Change::PortsClosed(vec![80, 443])),
        "Ports 80, 443 closed"
    );
}

// --- Keys: shared MACs and MACs learned later -------------------------------

#[test]
fn a_shared_mac_is_not_one_device() {
    // A range extender answers for two devices behind it with its own MAC.
    let mut inv = Inventory::default();
    let scan = [
        dev("10.0.0.7", Some("02:00:00:00:00:77"), Some("laptop"), &[]),
        dev("10.0.0.8", Some("02:00:00:00:00:77"), Some("phone"), &[]),
    ];
    let r = inv.apply_scan(&scan, all, PROBED, 1);
    assert_eq!(r.statuses, [DeviceStatus::New, DeviceStatus::New]);
    assert!(inv.get("macip/02:00:00:00:00:77/10.0.0.7").is_some());
    assert!(inv.get("macip/02:00:00:00:00:77/10.0.0.8").is_some());
    let r = inv.apply_scan(&scan, all, PROBED, 2);
    assert_eq!(r.statuses, [DeviceStatus::Known, DeviceStatus::Known]);
}

#[test]
fn a_mac_learned_later_takes_over_the_record() {
    let mut inv = Inventory::default();
    // First scan: the neighbour table missed it.
    inv.apply_scan(
        &[dev("10.0.0.9", None, Some("cam"), &[554])],
        all,
        PROBED,
        1,
    );
    assert!(inv.get("ip/10.0.0.9").is_some());
    let r = inv.apply_scan(
        &[dev(
            "10.0.0.9",
            Some("02:00:00:00:00:99"),
            Some("cam"),
            &[554],
        )],
        all,
        PROBED,
        2,
    );
    assert_eq!(r.statuses, [DeviceStatus::Known]);
    assert_eq!(r.removed, ["ip/10.0.0.9"]);
    assert_eq!(r.write, ["mac/02:00:00:00:00:99"]);
    let rec = inv.get("mac/02:00:00:00:00:99").unwrap();
    assert_eq!(rec.first_seen, 1);
    assert!(inv.get("ip/10.0.0.9").is_none());

    // Then a scan that misses the MAC again keeps the MAC record.
    let r = inv.apply_scan(
        &[dev("10.0.0.9", None, Some("cam"), &[554])],
        all,
        PROBED,
        3,
    );
    assert_eq!(r.statuses, [DeviceStatus::Known]);
    assert_eq!(r.write, ["mac/02:00:00:00:00:99"]);
    assert!(r.removed.is_empty());
    assert_eq!(inv.len(), 1);
}

#[test]
fn another_device_at_an_old_address_is_new() {
    let mut inv = Inventory::default();
    inv.apply_scan(
        &[dev("10.0.0.9", Some("02:00:00:00:00:99"), Some("cam"), &[])],
        all,
        PROBED,
        1,
    );
    // A different MAC took the address: a new device, and the camera is
    // gone (the scan covered its address).
    let r = inv.apply_scan(
        &[dev(
            "10.0.0.9",
            Some("02:00:00:00:00:aa"),
            Some("phone"),
            &[],
        )],
        all,
        PROBED,
        2,
    );
    assert_eq!(r.statuses, [DeviceStatus::New]);
    assert_eq!(r.gone.len(), 1);
    assert_eq!(r.gone[0].key, "mac/02:00:00:00:00:99");
}

#[test]
fn a_mac_that_becomes_shared_keeps_its_record() {
    let mut inv = Inventory::default();
    inv.apply_scan(
        &[dev(
            "10.0.0.7",
            Some("02:00:00:00:00:77"),
            Some("laptop"),
            &[],
        )],
        all,
        PROBED,
        1,
    );
    // A second address shows the same MAC now.
    let r = inv.apply_scan(
        &[
            dev("10.0.0.7", Some("02:00:00:00:00:77"), Some("laptop"), &[]),
            dev("10.0.0.8", Some("02:00:00:00:00:77"), Some("phone"), &[]),
        ],
        all,
        PROBED,
        2,
    );
    assert_eq!(r.statuses, [DeviceStatus::Known, DeviceStatus::New]);
    assert_eq!(r.removed, ["mac/02:00:00:00:00:77"]);
    let laptop = inv.get("macip/02:00:00:00:00:77/10.0.0.7").unwrap();
    assert_eq!(laptop.first_seen, 1);
}

#[test]
fn device_keys_round_trip_through_the_store_form() {
    let keys = [
        DeviceKey::Mac("a4:83:e7:01:02:03".into()),
        DeviceKey::MacIp("a4:83:e7:01:02:03".into(), v4("10.0.0.1")),
        DeviceKey::Ip(v4("10.0.0.1")),
    ];
    for k in keys {
        assert_eq!(DeviceKey::from_store(&k.to_store()), Some(k));
    }
    for bad in [
        "",
        "mac/",
        "mac/zz:00:00:00:00:00",
        "ip/300.0.0.1",
        "macip/a4:83:e7:01:02:03",
        "x/1",
    ] {
        assert_eq!(DeviceKey::from_store(bad), None, "{bad}");
    }
    // Rows with keys this version does not know are left out.
    let inv = Inventory::from_rows(vec![
        ("mac/a4:83:e7:01:02:03".into(), RememberedDevice::default()),
        ("future/kind".into(), RememberedDevice::default()),
    ]);
    assert_eq!(inv.len(), 1);
}

// --- The user's name, type and notes ---------------------------------------

#[test]
fn overrides_are_kept_with_the_inventory() {
    let mut inv = Inventory::default();
    let mut devices = vec![
        dev("10.0.0.5", Some("02:00:00:00:00:05"), Some("printer"), &[]),
        dev("10.0.0.6", None, None, &[]),
    ];
    inv.apply_scan(&devices, all, PROBED, 1);

    // The user edits them in the Discovery table.
    let mut o = inv.overrides();
    assert!(o.is_empty());
    let counts = mac_counts(&devices);
    o.set_name(device_id(&devices[0], &counts), Some("Office printer"));
    o.set_kind(device_id(&devices[0], &counts), Some(DeviceKind::Printer));
    o.set_notes(
        device_id(&devices[1], &counts),
        Some("  Toner in the cupboard  \n\n"),
    );
    let mut write = inv.take_overrides(&devices, &o);
    write.sort();
    assert_eq!(write, ["ip/10.0.0.6", "mac/02:00:00:00:00:05"]);
    // Nothing changed: nothing to write.
    assert!(inv.take_overrides(&devices, &o).is_empty());

    let rec = inv.get("mac/02:00:00:00:00:05").unwrap();
    assert_eq!(rec.user_name.as_deref(), Some("Office printer"));
    assert_eq!(rec.user_kind.as_deref(), Some(DeviceKind::Printer.key()));
    assert_eq!(
        inv.get("ip/10.0.0.6").unwrap().notes.as_deref(),
        Some("  Toner in the cupboard")
    );

    // Next session: they come back from the inventory.
    let mut o = inv.overrides();
    apply_overrides(&mut devices, &mut o);
    assert_eq!(devices[0].display_name(), Some("Office printer"));
    assert_eq!(devices[0].kind(), DeviceKind::Printer);
    assert_eq!(
        devices[1].user_notes.as_deref(),
        Some("  Toner in the cupboard")
    );

    // Clearing them is saved too.
    o.set_name(device_id(&devices[0], &counts), None);
    o.set_kind(device_id(&devices[0], &counts), None);
    assert_eq!(inv.take_overrides(&devices, &o), ["mac/02:00:00:00:00:05"]);
    assert!(inv.get("mac/02:00:00:00:00:05").unwrap().user().is_empty());
}

#[test]
fn an_override_follows_a_device_whose_mac_was_learned() {
    let mut inv = Inventory::default();
    let before = [dev("10.0.0.9", None, None, &[])];
    inv.apply_scan(&before, all, PROBED, 1);
    let mut o = inv.overrides();
    o.set_name(device_id(&before[0], &mac_counts(&before)), Some("Camera"));
    inv.take_overrides(&before, &o);

    let mut after = vec![dev("10.0.0.9", Some("02:00:00:00:00:99"), None, &[])];
    inv.apply_scan(&after, all, PROBED, 2);
    let mut o = inv.overrides();
    apply_overrides(&mut after, &mut o);
    assert_eq!(after[0].display_name(), Some("Camera"));
}

#[test]
fn an_override_for_a_device_not_remembered_is_not_stored() {
    let mut inv = Inventory::default();
    let devices = [dev("10.0.0.5", Some("02:00:00:00:00:05"), None, &[])];
    let mut o = DeviceOverrides::default();
    o.set_name(device_id(&devices[0], &mac_counts(&devices)), Some("x"));
    assert!(inv.take_overrides(&devices, &o).is_empty());
    assert!(inv.is_empty());
}

#[test]
fn notes_and_names_are_cleaned() {
    assert_eq!(clean_user_notes("   \n \t\n"), None);
    assert_eq!(
        clean_user_notes("\nline 1  \r\n\tline 2\u{202e}\u{0}\n\n").as_deref(),
        Some("line 1\n\tline 2")
    );
    let long = "x".repeat(MAX_USER_NOTES + 50);
    assert_eq!(
        clean_user_notes(&long).unwrap().chars().count(),
        MAX_USER_NOTES
    );
    assert_eq!(
        clean_user_name("  Home \u{200b} office ").as_deref(),
        Some("Home office")
    );
    assert_eq!(clean_user_name(" \u{202e} "), None);
}

#[test]
fn forget_one_device() {
    let mut inv = Inventory::default();
    inv.apply_scan(
        &[dev("10.0.0.5", Some("02:00:00:00:00:05"), None, &[])],
        all,
        PROBED,
        1,
    );
    assert!(inv.forget("mac/02:00:00:00:00:05"));
    assert!(!inv.forget("mac/02:00:00:00:00:05"));
    assert!(inv.is_empty());
}

// --- With the store ----------------------------------------------------------

#[test]
fn scans_are_remembered_in_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db.sqlite")).unwrap();
    let db = DiscoveryDb::open(&store.discovery_path().unwrap()).unwrap();

    // The first scan of a network.
    let home = seen("192.168.1.0/24", Some("a4:83:e7:01:02:03"), Some("Home"));
    assert_eq!(
        match_network(&db.networks().unwrap(), &home),
        NetworkMatch::New
    );
    let net = db
        .add_network(home.subnet, home.gateway_mac, home.wifi, 1_000)
        .unwrap();
    let mut inv = Inventory::from_rows(db.devices(net).unwrap());
    let scan = [
        dev(
            "192.168.1.1",
            Some("a4:83:e7:01:02:03"),
            Some("router"),
            &[80],
        ),
        dev("192.168.1.20", Some("b8:27:eb:12:34:56"), Some("pi"), &[22]),
    ];
    let r = inv.apply_scan(&scan, all, PROBED, 1_000);
    save(&db, net, &inv, &r, 1_000);

    // A second scan, later, on the same network: recognised, and the
    // device that moved is the same device.
    assert_eq!(
        match_network(&db.networks().unwrap(), &home),
        NetworkMatch::Known(net)
    );
    let mut inv = Inventory::from_rows(db.devices(net).unwrap());
    assert_eq!(inv.len(), 2);
    let scan = [
        dev(
            "192.168.1.1",
            Some("a4:83:e7:01:02:03"),
            Some("router"),
            &[80],
        ),
        dev("192.168.1.21", Some("b8:27:eb:12:34:56"), Some("pi"), &[22]),
        dev("192.168.1.30", Some("00:11:32:aa:bb:cc"), None, &[443]),
    ];
    let r = inv.apply_scan(&scan, all, PROBED, 2_000);
    assert_eq!(r.summary.text(), "1 new, 1 changed");
    save(&db, net, &inv, &r, 2_000);

    let stored = Inventory::from_rows(db.devices(net).unwrap());
    assert_eq!(stored, inv);
    let n = db.network(net).unwrap().unwrap();
    assert_eq!((n.last_seen, n.devices), (2_000, 3));

    // A different network (another gateway) gets its own inventory.
    let cafe = seen("192.168.1.0/24", Some("02:00:00:00:00:cf"), None);
    assert_eq!(
        match_network(&db.networks().unwrap(), &cafe),
        NetworkMatch::New
    );
    let other = db
        .add_network(cafe.subnet, cafe.gateway_mac, None, 3_000)
        .unwrap();
    assert!(db.devices::<RememberedDevice>(other).unwrap().is_empty());
}

fn save(db: &DiscoveryDb, net: i64, inv: &Inventory, r: &ScanReport, now: i64) {
    let devices: Vec<(String, &RememberedDevice)> = r
        .write
        .iter()
        .map(|k| (k.clone(), inv.get(k).unwrap()))
        .collect();
    db.save_scan(net, None, None, now, &devices, &r.removed)
        .unwrap();
}

#[test]
fn remember_scan_saves_and_recognises_the_network() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db.sqlite")).unwrap();
    let db = DiscoveryDb::open(&store.discovery_path().unwrap()).unwrap();
    let home = seen("192.168.1.0/24", Some("A4:83:E7:01:02:03"), Some("Home"));
    let scan = [dev(
        "192.168.1.20",
        Some("b8:27:eb:12:34:56"),
        Some("pi"),
        &[22],
    )];

    let first = remember_scan(&db, &home, &scan, all, PROBED, 1_000)
        .unwrap()
        .unwrap();
    assert!(first.report.summary.first_scan);
    // The gateway MAC is stored in lower case.
    assert_eq!(
        first.network.gateway_mac.as_deref(),
        Some("a4:83:e7:01:02:03")
    );
    assert_eq!((first.network.devices, first.network.last_seen), (1, 1_000));

    let moved = [dev(
        "192.168.1.21",
        Some("b8:27:eb:12:34:56"),
        Some("pi"),
        &[22],
    )];
    let second = remember_scan(&db, &home, &moved, all, PROBED, 2_000)
        .unwrap()
        .unwrap();
    assert_eq!(second.network.id, first.network.id);
    assert_eq!(second.report.summary.text(), "1 changed");
    assert_eq!(second.report.write, ["mac/b8:27:eb:12:34:56"]);
    assert_eq!(
        Inventory::from_rows(db.devices(second.network.id).unwrap()),
        second.inventory
    );

    // The user names the device; it is saved.
    let mut inv = second.inventory.clone();
    let mut o = inv.overrides();
    o.set_notes(
        device_id(&moved[0], &mac_counts(&moved)),
        Some("In the hall"),
    );
    let keys = inv.take_overrides(&moved, &o);
    save_devices(&db, second.network.id, &rows_of(&inv, &keys)).unwrap();
    let stored = Inventory::from_rows(db.devices(second.network.id).unwrap());
    assert_eq!(
        stored
            .get("mac/b8:27:eb:12:34:56")
            .unwrap()
            .notes
            .as_deref(),
        Some("In the hall")
    );

    // Another network on the same subnet that nothing tells apart from
    // this one: nothing is saved.
    db.add_network("192.168.1.0/24", Some("02:00:00:00:00:02"), None, 3_000)
        .unwrap();
    let unsure = seen("192.168.1.0/24", None, None);
    assert_eq!(
        remember_scan(&db, &unsure, &moved, all, PROBED, 4_000).unwrap(),
        None
    );
    assert_eq!(db.networks().unwrap().len(), 2);
}

#[test]
fn a_gone_device_as_a_table_row() {
    let mut inv = Inventory::default();
    inv.apply_scan(
        &[dev(
            "10.0.0.5",
            Some("02:00:00:00:00:05"),
            Some("printer"),
            &[80, 631],
        )],
        all,
        PROBED,
        1_000,
    );
    let rec = inv.get("mac/02:00:00:00:00:05").unwrap();
    let row = gone_row(rec, v4("10.0.0.5"));
    assert_eq!(row.ip(), v4("10.0.0.5"));
    assert_eq!(row.name.as_deref(), Some("printer"));
    assert_eq!(row.mac.as_deref(), Some("02:00:00:00:00:05"));
    assert_eq!(row.open_ports, [80, 631]);
    assert_eq!((row.first_seen, row.last_seen), (1_000, 1_000));
    assert!(!row.answering);
    assert!(!seen_text(1_000).is_empty());
}
