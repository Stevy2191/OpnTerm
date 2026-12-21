// SPDX-License-Identifier: GPL-3.0-or-later
//! The Discovery tab's logic: sorting, filtering, column choices, what to
//! scan, actions and export.

use std::net::Ipv4Addr;

use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::model::{Host, HostSettings, Protocol};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_state::device_kind::DeviceKind;
use opnterm_state::discovery::*;
use opnterm_state::page::*;
use opnterm_state::ports;
use serde_json::{Value, json};

fn dev(ip: &str) -> DiscoveredDevice {
    DiscoveredDevice {
        addr: Some(ip.parse().unwrap()),
        answering: true,
        ..DiscoveredDevice::default()
    }
}

fn ips(devices: &[DiscoveredDevice], rows: &[usize]) -> Vec<String> {
    rows.iter().map(|i| devices[*i].ip().to_string()).collect()
}

#[test]
fn ip_sorts_numerically() {
    let devices = vec![
        dev("10.0.0.20"),
        dev("10.0.0.3"),
        dev("10.0.0.100"),
        dev("9.255.255.255"),
    ];
    let rows = view_rows(&devices, "", Column::Ip, false, None);
    assert_eq!(
        ips(&devices, &rows),
        ["9.255.255.255", "10.0.0.3", "10.0.0.20", "10.0.0.100"]
    );
    let rows = view_rows(&devices, "", Column::Ip, true, None);
    assert_eq!(ips(&devices, &rows)[0], "10.0.0.100");
}

#[test]
fn unknown_values_sort_last_both_ways() {
    let mut a = dev("10.0.0.1");
    a.name = Some("zeta".into());
    a.rtt_us = Some(900);
    let mut b = dev("10.0.0.2");
    b.name = Some("Alpha".into());
    b.rtt_us = Some(5_000);
    let c = dev("10.0.0.3");
    let devices = vec![a, b, c];
    // Names compare without case.
    assert_eq!(
        ips(
            &devices,
            &view_rows(&devices, "", Column::Name, false, None)
        ),
        ["10.0.0.2", "10.0.0.1", "10.0.0.3"]
    );
    assert_eq!(
        ips(&devices, &view_rows(&devices, "", Column::Name, true, None)),
        ["10.0.0.1", "10.0.0.2", "10.0.0.3"]
    );
    assert_eq!(
        ips(&devices, &view_rows(&devices, "", Column::Rtt, true, None)),
        ["10.0.0.2", "10.0.0.1", "10.0.0.3"]
    );
}

#[test]
fn sort_by_ports_status_and_ties() {
    let mut a = dev("10.0.0.5");
    a.open_ports = vec![22, 80, 443];
    let mut b = dev("10.0.0.6");
    b.open_ports = vec![22];
    let mut c = dev("10.0.0.7");
    c.answering = false;
    let d = dev("10.0.0.4");
    let devices = vec![a, b, c, d];
    assert_eq!(
        ips(
            &devices,
            &view_rows(&devices, "", Column::Ports, false, None)
        ),
        ["10.0.0.6", "10.0.0.5", "10.0.0.4", "10.0.0.7"]
    );
    // Answering first; ties by IP.
    assert_eq!(
        ips(
            &devices,
            &view_rows(&devices, "", Column::Status, false, None)
        ),
        ["10.0.0.4", "10.0.0.5", "10.0.0.6", "10.0.0.7"]
    );
}

#[test]
fn filter_matches_every_word_anywhere() {
    let mut nas = dev("192.168.1.20");
    nas.name = Some("Office NAS".into());
    nas.vendor = Some("Synology Incorporated".into());
    nas.open_ports = vec![22, 5000];
    nas.mac = Some("00:11:32:aa:bb:cc".into());
    let mut tv = dev("192.168.1.31");
    tv.names = vec![("Bonjour".into(), "Living Room".into())];
    tv.services = vec!["_airplay._tcp".into()];
    let devices = vec![nas, tv];
    let f = |q: &str| ips(&devices, &view_rows(&devices, q, Column::Ip, false, None));
    assert_eq!(f(""), ["192.168.1.20", "192.168.1.31"]);
    assert_eq!(f("synology"), ["192.168.1.20"]);
    assert_eq!(f("ssh nas"), ["192.168.1.20"]);
    assert_eq!(f("5000"), ["192.168.1.20"]);
    assert_eq!(f("00:11:32"), ["192.168.1.20"]);
    assert_eq!(f("airplay"), ["192.168.1.31"]);
    assert_eq!(f("living"), ["192.168.1.31"]);
    assert_eq!(f(".1.3"), ["192.168.1.31"]);
    assert!(f("printer").is_empty());
}

#[test]
fn column_prefs_round_trip_and_repair() {
    let mut p = DiscoveryPrefs::default();
    assert!(p.is_shown(Column::Type), "type is shown by default");
    assert_eq!(p.visible()[0], Column::Type);
    assert!(!p.is_shown(Column::Status), "status is hidden by default");
    p.toggle(Column::Mac);
    p.toggle(Column::Type);
    p.toggle(Column::Name); // cannot be hidden
    p.move_column(Column::Vendor, -1);
    p.move_column(Column::Type, -1); // already first
    p.sort_by(Column::Rtt);
    p.sort_by(Column::Rtt);
    p.ports = PortPreset::Custom;
    p.custom_ports = "22, 8000-8010".into();
    p.parallel = 64;
    p.save_targets("Office", "10.1.1.0/24").unwrap();
    p.save_targets("Lab", "10.9.0.1-50").unwrap();
    p.save_targets("Office", "10.1.2.0/24").unwrap();
    // The same caps as reading the settings back.
    assert!(p.save_targets(&"n".repeat(101), "10.0.0.1").is_err());
    assert!(p.save_targets("Big", &"1".repeat(4001)).is_err());
    assert!(p.save_targets(" ", "10.0.0.1").is_err());
    assert!(p.set_custom_ports(&"2".repeat(2001)).is_err());
    assert_eq!(p.saved_targets[0].name, "Office");
    assert_eq!(p.saved_targets.len(), 2);
    assert!(p.is_shown(Column::Mac));
    assert!(!p.is_shown(Column::Type));
    assert!(p.is_shown(Column::Name));
    let i = p.columns.iter().position(|c| *c == Column::Vendor).unwrap();
    assert_eq!(p.columns[i + 1], Column::System);
    assert_eq!((p.sort, p.descending), (Column::Rtt, true));

    p.keep_results = true;
    let back = DiscoveryPrefs::from_json(Some(&p.to_json()));
    assert_eq!(back, p);

    // A damaged or old value: duplicates dropped, missing columns added,
    // Name cannot be hidden, parallel clamped.
    let v: Value = serde_json::json!({
        "columns": ["ip", "ip", "name", "bogus"],
        "hidden": ["name", "rtt"],
        "sort": "nope",
        "parallel": 100000,
        "saved_targets": [{"name": "", "targets": "x"}, {"name": "ok", "targets": "10.0.0.1"}],
    });
    let p = DiscoveryPrefs::from_json(Some(&v));
    assert_eq!(p.columns.len(), Column::ALL.len());
    assert_eq!(&p.columns[..2], &[Column::Ip, Column::Name]);
    assert_eq!(
        p.hidden,
        vec![Column::Rtt, Column::System, Column::Group, Column::Uptime]
    );
    assert_eq!(p.sort, Column::Ip);
    assert_eq!(p.parallel, 1024);
    assert_eq!(p.saved_targets.len(), 1);
    assert_eq!(DiscoveryPrefs::from_json(None), DiscoveryPrefs::default());

    // Saved before the type column had content (no version): it is shown
    // again; hidden on purpose since, it stays hidden.
    let old = serde_json::json!({"hidden": ["type", "mac"]});
    assert_eq!(
        DiscoveryPrefs::from_json(Some(&old)).hidden,
        vec![Column::Mac, Column::System, Column::Group, Column::Uptime]
    );
    let new = serde_json::json!({"v": 3, "hidden": ["type", "mac"]});
    assert_eq!(
        DiscoveryPrefs::from_json(Some(&new)).hidden,
        vec![Column::Type, Column::Mac]
    );
}

#[test]
fn port_lists_name_their_services() {
    assert_eq!(
        port_list_text(&[22, 23, 80, 443, 3389, 8080, 8081]),
        "22 SSH, 23 Telnet, 80 HTTP, 443 HTTPS, 3389 RDP, 8080, 8081"
    );
    assert_eq!(port_list_text(&[]), "");
}

#[test]
fn settings_keep_discovery_prefs() {
    let mut s = opnterm_state::Settings::default();
    s.discovery.hidden.push(Column::Vendor);
    s.discovery.save_targets("Home", "192.168.1.0/24").unwrap();
    let text = opnterm_state::SettingsFile::new(s.clone()).to_json();
    assert_eq!(opnterm_state::SettingsFile::parse(&text).settings, s);
}

fn v4(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

#[test]
fn targets_lists_ranges_and_subnets() {
    assert_eq!(parse_targets("10.0.0.7").unwrap(), vec![v4("10.0.0.7")]);
    // A /24 without its network and broadcast addresses.
    let t = parse_targets("192.168.1.0/24").unwrap();
    assert_eq!(t.len(), 254);
    assert_eq!(t[0], v4("192.168.1.1"));
    assert_eq!(t[253], v4("192.168.1.254"));
    // /32 and /31 keep every address.
    assert_eq!(
        parse_targets("127.0.0.1/32").unwrap(),
        vec![v4("127.0.0.1")]
    );
    assert_eq!(parse_targets("10.0.0.4/31").unwrap().len(), 2);
    // Ranges, full or by last number.
    assert_eq!(parse_targets("10.1.1.1-10.1.1.254").unwrap().len(), 254);
    assert_eq!(
        parse_targets("10.1.1.10-12").unwrap(),
        vec![v4("10.1.1.10"), v4("10.1.1.11"), v4("10.1.1.12")]
    );
    // A list, mixed separators, overlaps once, sorted.
    let t = parse_targets("10.0.0.9, 10.0.0.1-3;\n10.0.0.2 10.0.0.0/30").unwrap();
    assert_eq!(
        t,
        vec![
            v4("10.0.0.1"),
            v4("10.0.0.2"),
            v4("10.0.0.3"),
            v4("10.0.0.9")
        ]
    );
    // Two /24s fit.
    assert_eq!(
        parse_targets("10.0.1.0/24, 10.0.2.0/24").unwrap().len(),
        508
    );
}

#[test]
fn targets_errors_and_caps() {
    assert!(parse_targets("").is_err());
    assert!(parse_targets("  ,  ").is_err());
    assert!(
        parse_targets("10.0.0.300")
            .unwrap_err()
            .contains("10.0.0.300")
    );
    assert!(parse_targets("10.0.0.0/33").is_err());
    assert!(
        parse_targets("10.0.0.9-3")
            .unwrap_err()
            .contains("ends before")
    );
    assert!(parse_targets("nas.local").is_err());
    // A /22 is the most; a /21 or five /24s are too many.
    assert_eq!(parse_targets("10.0.0.0/22").unwrap().len(), 1022);
    assert!(
        parse_targets("10.0.0.0/21")
            .unwrap_err()
            .contains("at most 1,024")
    );
    let five = "10.0.1.0/24 10.0.2.0/24 10.0.3.0/24 10.0.4.0/24 10.0.5.0/24";
    assert!(parse_targets(five).is_err());
    // A huge entry is refused without expanding it.
    assert!(
        parse_targets("0.0.0.0/0")
            .unwrap_err()
            .contains("4,294,967,294")
    );
    // Overlaps count once: a /22 given twice, and inside a wider range.
    assert_eq!(
        parse_targets("10.0.0.0/22 10.0.0.0/22").unwrap().len(),
        1022
    );
    assert_eq!(
        parse_targets("10.0.0.1-10.0.3.254, 10.0.1.0/24")
            .unwrap()
            .len(),
        1022
    );
    // The union is what is counted: 1,025 addresses in adjacent pieces.
    assert!(
        parse_targets("10.0.0.0-10.0.3.255, 10.0.4.0")
            .unwrap_err()
            .contains("1,025")
    );
}

#[test]
fn port_lists() {
    assert_eq!(parse_ports("443, 22 80").unwrap(), vec![22, 80, 443]);
    assert_eq!(
        parse_ports("8000-8003,8001").unwrap(),
        vec![8000, 8001, 8002, 8003]
    );
    assert!(parse_ports("").is_err());
    assert!(parse_ports("0").is_err());
    assert!(parse_ports("70000").is_err());
    assert!(parse_ports("90-80").is_err());
    assert!(parse_ports("ssh").is_err());
    assert_eq!(parse_ports("1-1024").unwrap().len(), 1024);
    assert!(parse_ports("1-1025").is_err());
    assert!(parse_ports("1-65535").is_err());
}

#[test]
fn browser_and_wake_availability() {
    let mut d = dev("10.0.0.5");
    assert!(browser_urls(&d).is_empty());
    assert!(!can_wake(&d));
    d.open_ports = vec![22, 80, 443, 8080, 8443];
    assert_eq!(
        browser_urls(&d),
        [
            "https://10.0.0.5/",
            "http://10.0.0.5/",
            "https://10.0.0.5:8443/",
            "http://10.0.0.5:8080/"
        ]
    );
    d.open_ports = vec![8080];
    assert_eq!(browser_urls(&d), ["http://10.0.0.5:8080/"]);
    d.mac = Some("a4:83:e7:01:02:03".into());
    assert!(can_wake(&d));
}

#[test]
fn suggested_protocols() {
    assert_eq!(suggested_protocol(&[]), Protocol::Ssh);
    assert_eq!(suggested_protocol(&[23, 80]), Protocol::Telnet);
    assert_eq!(suggested_protocol(&[22, 23]), Protocol::Ssh);
    assert_eq!(suggested_protocol(&[445, 3389]), Protocol::Rdp);
    assert_eq!(suggested_protocol(&[5900]), Protocol::Vnc);
    assert_eq!(ConnectKind::Files.protocol(), Protocol::Ssh);
}

fn host(ws: WorkspaceId, name: &str, address: &str, protocol: Protocol) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder: None,
        name: name.into(),
        protocol,
        address: address.into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

#[test]
fn connect_uses_a_matching_saved_host() {
    let ws = WorkspaceId::new();
    let by_ip = host(ws, "nas", "192.168.1.20", Protocol::Ssh);
    let by_name = host(ws, "nas-telnet", "nas.local.", Protocol::Telnet);
    let other = host(ws, "other", "192.168.1.21", Protocol::Ssh);
    let snap = WorkspaceSnapshot {
        hosts: vec![other.clone(), by_ip.clone(), by_name.clone()],
        ..WorkspaceSnapshot::default()
    };
    let mut d = dev("192.168.1.20");
    d.host_names = vec!["nas.local".into()];
    assert_eq!(connect_host(&d, ConnectKind::Ssh, &snap), Some(by_ip.id));
    assert_eq!(connect_host(&d, ConnectKind::Files, &snap), Some(by_ip.id));
    // Host names are not matched (by_name has `nas.local`): Connect adds
    // a host first.
    assert_eq!(connect_host(&d, ConnectKind::Telnet, &snap), None);
    // No RDP host: Connect adds one first.
    assert_eq!(connect_host(&d, ConnectKind::Rdp, &snap), None);
}

#[test]
fn add_as_host() {
    let ws = WorkspaceId::new();
    let snap = WorkspaceSnapshot::default();
    let mut d = dev("10.0.0.9");
    d.name = Some("printer".into());
    let h = host_from_device(&d, "  ", Protocol::Telnet, None, ws, None, &snap).unwrap();
    assert_eq!(
        (h.name.as_str(), h.address.as_str(), h.protocol),
        ("printer", "10.0.0.9", Protocol::Telnet)
    );
    assert_eq!((h.workspace, h.port), (ws, None));
    let h = host_from_device(&d, "Front desk", Protocol::Ssh, Some(2222), ws, None, &snap).unwrap();
    assert_eq!((h.name.as_str(), h.port), ("Front desk", Some(2222)));
    // The protocol's own port is not stored.
    let h = host_from_device(&d, "", Protocol::Ssh, Some(22), ws, None, &snap).unwrap();
    assert_eq!(h.port, None);
    // No name at all: the address.
    let h = host_from_device(&dev("10.0.0.8"), "", Protocol::Ssh, None, ws, None, &snap).unwrap();
    assert_eq!(h.name, "10.0.0.8");
}

#[test]
fn merge_keeps_details_not_reported_again() {
    let mut d = dev("10.0.0.5");
    d.first_seen = 1_000;
    d.last_seen = 1_000;
    d.ping = true;
    d.rtt_us = Some(1500);
    let mut full = dev("10.0.0.5");
    full.name = Some("nas".into());
    full.mac = Some("00:11:32:aa:bb:cc".into());
    full.ping = true;
    full.rtt_us = Some(1500);
    full.open_ports = vec![22];
    d.merge(full, 2_000);
    assert_eq!(d.name.as_deref(), Some("nas"));
    assert_eq!((d.first_seen, d.last_seen), (1_000, 2_000));
    // A later report without names (a rescan's sweep) keeps them.
    let mut partial = dev("10.0.0.5");
    partial.open_ports = vec![22, 80];
    d.merge(partial, 3_000);
    assert_eq!(d.name.as_deref(), Some("nas"));
    assert_eq!(d.mac.as_deref(), Some("00:11:32:aa:bb:cc"));
    assert_eq!(d.open_ports, vec![22, 80]);
    assert!(!d.ping);
    assert_eq!(d.last_seen, 3_000);
}

#[test]
fn csv_cells_are_quoted_and_guarded() {
    assert_eq!(csv_cell("plain"), "plain");
    assert_eq!(csv_cell("a,b"), "\"a,b\"");
    assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
    assert_eq!(csv_cell("two\nlines"), "\"two\nlines\"");
    assert_eq!(csv_cell("=1+2"), "'=1+2");
    assert_eq!(csv_cell("+44 20"), "'+44 20");
    assert_eq!(csv_cell("-cmd"), "'-cmd");
    assert_eq!(csv_cell("@SUM(A1)"), "'@SUM(A1)");
    assert_eq!(csv_cell("\tx"), "'\tx");
    // Guarded and quoted.
    assert_eq!(
        csv_cell("=HYPERLINK(\"x\",1)"),
        "\"'=HYPERLINK(\"\"x\"\",1)\""
    );
    assert_eq!(csv_cell(""), "");
}

#[test]
fn export_csv_and_json_of_the_filtered_rows() {
    let mut a = dev("10.0.0.2");
    a.name = Some("=evil, \"box\"".into());
    a.open_ports = vec![22, 443];
    a.rtt_us = Some(1234);
    a.mac = Some("00:11:22:33:44:55".into());
    a.first_seen = 1_764_770_607_000;
    a.last_seen = 1_764_770_607_000;
    let mut b = dev("10.0.0.1");
    b.name = Some("hidden by filter".into());
    let devices = vec![a, b];
    let rows = view_rows(&devices, "evil", Column::Ip, false, None);
    let cols = [
        Column::Status,
        Column::Name,
        Column::Ip,
        Column::Ports,
        Column::Rtt,
    ];
    let csv = export_csv(&devices, &rows, &cols);
    assert_eq!(
        csv,
        "Status,Name,IP address,What it offers,Response (ms)\r\n\
         Answering,\"'=evil, \"\"box\"\"\",10.0.0.2,22 443,1.2\r\n"
    );
    let json: Value = serde_json::from_str(&export_json(&devices, &rows)).unwrap();
    let list = json.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["ip"], "10.0.0.2");
    assert_eq!(list[0]["name"], "=evil, \"box\"");
    assert_eq!(list[0]["open_ports"], serde_json::json!([22, 443]));
    assert_eq!(list[0]["mac"], "00:11:22:33:44:55");
    assert_eq!(list[0]["response_ms"], 1.234);
    assert!(list[0]["first_seen"].as_str().unwrap().ends_with('Z'));
    assert!(export_file_name("csv", 0).starts_with("opnterm-discovery-"));
}

#[test]
fn texts() {
    assert_eq!(rtt_text(420), "0.4 ms");
    assert_eq!(rtt_text(12_400), "12 ms");
    let mut d = dev("10.0.0.1");
    d.open_ports = vec![22, 443, 8081];
    assert_eq!(ports_text(&d), "SSH, HTTPS, 8081");
}

#[test]
fn notes_are_filtered_and_exported() {
    let mut d = dev("10.0.0.5");
    d.user_notes = Some("Spare toner in the hall cupboard".into());
    assert!(matches(&d, "toner"));
    assert!(!matches(&dev("10.0.0.6"), "toner"));
    let json: Value = serde_json::from_str(&export_json(&[d], &[0])).unwrap();
    assert_eq!(
        json[0]["user_notes"].as_str(),
        Some("Spare toner in the hall cupboard")
    );
}

#[test]
fn useful_ports_match_the_scanner_and_have_words() {
    let ours: Vec<u16> = ports::USEFUL.iter().map(|(p, _)| *p).collect();
    assert_eq!(ours, opnterm_scan::USEFUL_PORTS); // both ascending
    assert!(opnterm_scan::FIND_PORTS.iter().all(|p| ours.contains(p)));
}

#[test]
fn offers_are_plain_and_not_repeated() {
    assert_eq!(ports::offers_text(&[22, 80, 443]), "SSH, Web page");
    assert_eq!(
        ports::offers_text(&[139, 445, 3389]),
        "File sharing, Remote Desktop"
    );
    assert_eq!(ports::offers_text(&[80, 8081]), "Web page, port 8081");
    assert_eq!(ports::offers_text(&[]), "");
    assert_eq!(ports::port_words(62078), Some("iPhone or iPad"));
    assert_eq!(ports::port_words(8081), None);
}

#[test]
fn old_port_choices_load() {
    for old in ["opnterm", "ssh", "common100", "all"] {
        assert_eq!(PortPreset::from_key(old), PortPreset::Useful);
    }
    let p = DiscoveryPrefs::from_json(Some(&json!({"ports":"custom","custom_ports":"22, 8081"})));
    assert_eq!(
        (p.ports, p.custom_ports.as_str()),
        (PortPreset::Custom, "22, 8081")
    );
}

#[test]
fn port_presets_are_the_same_everywhere() {
    use PortPreset::*;
    let labels: Vec<_> = PortPreset::ALL.iter().map(|p| p.label()).collect();
    assert_eq!(labels, ["Everything useful", "My own ports"]);
    assert_eq!(Useful.key(), "useful");
    assert_eq!(Custom.key(), "custom");
    assert_eq!(Useful.ports().unwrap(), opnterm_scan::USEFUL_PORTS);
    assert_eq!(Custom.ports(), None);
    // The text the web page sends parses back to the same preset.
    let t = Useful.text().unwrap();
    assert_eq!(PortPreset::of_text(&t), Useful, "{t}");
    assert_eq!(parse_scan_ports(&t).unwrap(), Useful.ports().unwrap());
    assert_eq!(PortPreset::of_text(""), Useful);
    assert_eq!(PortPreset::of_text("22, 80"), Custom);
    assert_eq!(PortPreset::of_text("1-65535"), Custom);
    assert_eq!(PortPreset::of_text("nonsense"), Custom);
    // Custom stays capped; the All ports range is read only by a scan.
    assert!(parse_ports("1-65535").is_err());
    assert!(parse_ports("1-1024").is_ok());
    assert!(parse_scan_ports("1-65535").is_ok());
    assert!(parse_scan_ports("0-10").is_err());
}

#[test]
fn all_ports_is_limited_to_sixteen_addresses() {
    // Typing 1-65535 as own ports is every port.
    let all = parse_scan_ports("1-65535").unwrap();
    assert!(is_all_ports(&all));
    assert!(!is_all_ports(&PortPreset::Useful.ports().unwrap()));
    assert!(!is_all_ports(&(1..=1024).collect::<Vec<u16>>()));
    assert!(all_ports_limit(16, &all).is_ok());
    assert_eq!(
        all_ports_limit(17, &all).unwrap_err(),
        "All ports scans at most 16 addresses at a time; this range has 17."
    );
    // The limit is for All ports only.
    assert!(all_ports_limit(1024, &[22, 80]).is_ok());
}

#[test]
fn all_ports_estimate() {
    // 65535 probes at 128 at a time, 0.8 s each: 409.6 s, about 7 minutes.
    assert_eq!(all_ports_minutes(1, 128), 7);
    assert_eq!(all_ports_minutes(4, 128), 28);
    assert_eq!(all_ports_minutes(4, 512), 7);
    assert_eq!(all_ports_minutes(16, 1024), 14);
    // Never less than a minute, and a zero parallel does not divide by it.
    assert_eq!(all_ports_minutes(1, 1024), 1);
    assert!(all_ports_minutes(1, 0) > 1);
    assert_eq!(
        all_ports_confirm_text(4, 512),
        "All ports on 4 addresses: about 7 minutes. Some firewalls treat a full scan as an attack. Scan?"
    );
    assert!(all_ports_confirm_text(1, 1024).starts_with("All ports on 1 address: about 1 minute."));
}

#[test]
fn the_port_choice_is_stored_and_old_keys_fall_back() {
    let mut p = DiscoveryPrefs::default();
    assert_eq!(p.ports, PortPreset::Useful);
    p.ports = PortPreset::Custom;
    let json = p.to_json();
    assert_eq!(json["ports"], "custom");
    assert_eq!(DiscoveryPrefs::from_json(Some(&json)), p);
    // A key this version does not know loads as the default, and the rest
    // of the settings still load.
    let mut v = json.clone();
    v["ports"] = "something-newer".into();
    v["parallel"] = 64.into();
    let back = DiscoveryPrefs::from_json(Some(&v));
    assert_eq!(back.ports, PortPreset::Useful);
    assert_eq!(back.parallel, 64);
    assert_eq!(PortPreset::Useful.key(), "useful");
    assert_eq!(PortPreset::Custom.key(), "custom");
}

fn smb_dev(os: &str) -> DiscoveredDevice {
    let mut d = dev("10.0.0.9");
    d.open_ports = vec![445];
    d.smb_os = Some(os.into());
    d.refresh_guess();
    d
}

#[test]
fn a_windows_pc_is_recognised() {
    let d = smb_dev("Windows 11 (22631)");
    assert_eq!(d.kind(), DeviceKind::WindowsPc);
    assert_eq!(d.guess.os_text().as_deref(), Some("Windows"));
}

#[test]
fn a_mac_sharing_files_stays_a_mac() {
    let mut d = smb_dev("Windows 10 (19045)");
    d.device_model = Some("MacBookPro18,3".into());
    d.refresh_guess();
    assert_eq!(d.kind(), DeviceKind::Mac);
    let os = d.guess.os_text().unwrap_or_default();
    assert!(!os.contains("Windows"), "{os}");
}

#[test]
fn samba_is_not_windows() {
    let d = smb_dev("Samba");
    assert_ne!(d.kind(), DeviceKind::WindowsPc);
    assert!(!d.guess.os_text().unwrap_or_default().contains("Windows"));
}

#[test]
fn merge_keeps_windows_details() {
    let mut d = dev("10.0.0.9");
    d.smb_os = Some("Windows 11 (22631)".into());
    d.domain = Some("EXAMPLE".into());
    d.smb1 = Some(true);
    d.clock_skew_ms = Some(40);
    d.uptime_s = Some(7);
    d.merge(dev("10.0.0.9"), 5);
    assert_eq!(d.smb_os.as_deref(), Some("Windows 11 (22631)"));
    assert_eq!(d.domain.as_deref(), Some("EXAMPLE"));
    assert_eq!(d.smb1, Some(true));
    assert_eq!(d.clock_skew_ms, Some(40));
    assert_eq!(d.uptime_s, Some(7));
    // A newer value replaces.
    let mut n = dev("10.0.0.9");
    n.uptime_s = Some(99);
    d.merge(n, 6);
    assert_eq!(d.uptime_s, Some(99));
}

#[test]
fn a_pc_that_leaves_its_domain_loses_it() {
    let mut d = dev("10.0.0.9");
    d.smb_os = Some("Windows 11 (22631)".into());
    d.domain = Some("EXAMPLE".into());
    // A newer report that read the version but no domain: it has none now.
    let mut n = dev("10.0.0.9");
    n.smb_os = Some("Windows 11 (22631)".into());
    d.merge(n, 6);
    assert_eq!(d.domain, None);
    // A report that did not ask (no Windows details at all) keeps it.
    let mut d = dev("10.0.0.9");
    d.smb_os = Some("Windows 11 (22631)".into());
    d.domain = Some("EXAMPLE".into());
    d.merge(dev("10.0.0.9"), 7);
    assert_eq!(d.domain.as_deref(), Some("EXAMPLE"));
}

// --- What both pages share ------------------------------------------------

fn kinded(ip: &str, kind: DeviceKind) -> DiscoveredDevice {
    let mut d = dev(ip);
    d.user_kind = Some(kind);
    d
}

#[test]
fn page_texts() {
    assert_eq!(uptime_text(41 * 86400 + 6 * 3600), "41 d 6 h");
    assert_eq!(uptime_text(5 * 3600 + 120), "5 h 2 min");
    assert_eq!(uptime_text(125), "2 min");
    assert_eq!(clock_text(240_000, "this Mac"), "4 min ahead of this Mac");
    assert_eq!(
        clock_text(-7_200_000, "the server"),
        "2 h behind the server"
    );
    assert_eq!(
        clock_text(-3 * 86_400_000, "the server"),
        "3 d behind the server"
    );
    assert_eq!(clock_text(30_000, "this Mac"), "30 s ahead of this Mac");
    assert_eq!(clock_text(-900, "this Mac"), "Same as this Mac");
    assert_eq!(clock_text(1999, "this Mac"), "Same as this Mac");
    assert_eq!(
        away_text("This Mac", 0),
        "This Mac is not on this network. It is reached through your router."
    );
    assert_eq!(
        away_text("This Mac", 6),
        "This Mac is not on this network, so 6 devices have no MAC address. Your router may know them."
    );
}

#[test]
fn system_prefers_what_file_sharing_says() {
    let mut d = dev("10.0.0.5");
    assert_eq!(system_text(&d), None);
    d.guess.os = Some("Windows".into());
    assert_eq!(system_text(&d).as_deref(), Some("Windows"));
    d.smb_os = Some("Windows 11 (22631)".into());
    assert_eq!(system_text(&d).as_deref(), Some("Windows 11 (22631)"));
}

#[test]
fn groups() {
    let mut d = dev("10.0.0.5");
    assert_eq!(group_text(&d), None);
    d.workgroup = Some("WORKGROUP".into());
    assert_eq!(group_text(&d).as_deref(), Some("WORKGROUP"));
    d.domain = Some("OFFICE".into());
    assert_eq!(group_text(&d).as_deref(), Some("OFFICE (domain)"));
}

#[test]
fn chips_count_types_and_identifying() {
    let mut devices = vec![
        kinded("10.0.0.1", DeviceKind::Router),
        kinded("10.0.0.2", DeviceKind::Printer),
        kinded("10.0.0.3", DeviceKind::Printer),
        dev("10.0.0.4"),
    ];
    let (chips, identifying) = chips(&devices, true);
    assert_eq!(identifying, 1);
    assert_eq!(chips[0].kind, DeviceKind::Printer);
    assert_eq!(chips[0].count, 2);
    assert!(chips.iter().all(|c| c.kind != DeviceKind::Unknown));
    assert_eq!(type_text(&devices[3], true), "Identifying...");
    assert_eq!(type_text(&devices[3], false), "Unknown device");
    assert_eq!(type_text(&devices[0], true), "Router");
    let (chips, identifying) = self::chips(&devices, false);
    assert_eq!(identifying, 0);
    assert!(
        chips
            .iter()
            .any(|c| c.kind == DeviceKind::Unknown && c.count == 1)
    );
    devices.clear();
    assert_eq!(self::chips(&devices, true), (vec![], 0));
}

#[test]
fn blocks_by_256() {
    let t = parse_targets("10.0.0.0/22").unwrap();
    let b = blocks(&t);
    assert_eq!(b.len(), 4);
    assert_eq!(b[0].label, "10.0.0.x");
    assert_eq!(b[3].label, "10.0.3.x");
    assert!(
        b.iter()
            .all(|b| b.cells.iter().all(|(_, on)| *on) || b.cells.len() >= 254)
    );

    let t = parse_targets("10.0.0.1-40").unwrap();
    let b = blocks(&t);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].cells.len(), 254);
    assert_eq!(b[0].cells.iter().filter(|(_, on)| *on).count(), 40);
    assert_eq!(
        b[0].cells[0].0,
        "10.0.0.1".parse::<std::net::Ipv4Addr>().unwrap()
    );

    let t = parse_targets("10.0.0.0, 10.0.0.255, 10.0.0.7").unwrap();
    let b = blocks(&t);
    assert_eq!(b[0].cells.len(), 256);
    assert_eq!(b[0].cells[0], ("10.0.0.0".parse().unwrap(), true));
    assert_eq!(b[0].cells[255], ("10.0.0.255".parse().unwrap(), true));
    assert!(!b[0].cells[1].1 && b[0].cells[7].1);
}

#[test]
fn squares() {
    let mut d = dev("10.0.0.5");
    assert_eq!(square(false, true, Some(&d)), Square::Left);
    assert_eq!(square(true, false, None), Square::Waiting);
    assert_eq!(square(true, true, None), Square::Nothing);
    d.arp_only = true;
    assert_eq!(square(true, true, Some(&d)), Square::Quiet);
    d.arp_only = false;
    assert_eq!(square(true, true, Some(&d)), Square::Answered);
    d.answering = false;
    assert_eq!(square(true, true, Some(&d)), Square::Nothing);
}

#[test]
fn ranges_round_trip() {
    let a = parse_targets("10.0.0.1-20, 10.0.0.30, 10.0.1.250-10.0.2.5, 192.168.1.9").unwrap();
    let text = ranges_text(&a);
    assert_eq!(
        text,
        "10.0.0.1-20, 10.0.0.30, 10.0.1.250-10.0.2.5, 192.168.1.9"
    );
    assert_eq!(parse_targets(&text).unwrap(), a);
    assert_eq!(ranges_text(&[]), "");
}

#[test]
fn new_columns_sort_and_export() {
    let mut a = dev("10.0.0.1");
    a.uptime_s = Some(90);
    let mut b = dev("10.0.0.2");
    b.uptime_s = Some(7200);
    let c = dev("10.0.0.3");
    let devices = vec![a, b, c];
    assert_eq!(
        ips(
            &devices,
            &view_rows(&devices, "", Column::Uptime, false, None)
        ),
        ["10.0.0.1", "10.0.0.2", "10.0.0.3"]
    );
    assert_eq!(
        ips(
            &devices,
            &view_rows(&devices, "", Column::Uptime, true, None)
        ),
        ["10.0.0.2", "10.0.0.1", "10.0.0.3"]
    );
    assert_eq!(cell_text(&devices[1], Column::Uptime), "2 h 0 min");
    assert_eq!(Column::Vendor.label(), "Maker");
    assert_eq!(Column::Ports.label(), "What it offers");
}

#[test]
fn uptime_column_waits_for_an_uptime() {
    let mut d = dev("10.0.0.1");
    let all = Column::ALL.to_vec();
    assert!(!shown_columns(&all, std::slice::from_ref(&d)).contains(&Column::Uptime));
    d.uptime_s = Some(5);
    assert!(shown_columns(&all, std::slice::from_ref(&d)).contains(&Column::Uptime));
}

#[test]
fn old_default_columns_become_the_new_default() {
    let old = json!({
        "v": 2,
        "columns": ["status", "type", "name", "ip", "mac", "vendor", "ports", "rtt", "first_seen", "last_seen"],
        "hidden": [],
        "sort": "rtt",
    });
    let p = DiscoveryPrefs::from_json(Some(&old));
    let d = DiscoveryPrefs::default();
    assert_eq!(p.columns, d.columns);
    assert_eq!(p.hidden, d.hidden);
    assert_eq!(p.sort, Column::Rtt);
    assert_eq!(
        d.visible(),
        [
            Column::Type,
            Column::Name,
            Column::System,
            Column::Vendor,
            Column::Ip,
            Column::Group,
            Column::Uptime,
            Column::Ports
        ]
    );
    assert_eq!(d.to_json()["v"], 3);
}

#[test]
fn chosen_columns_are_kept() {
    let old = json!({
        "v": 2,
        "columns": ["name", "ip", "status", "type", "mac", "vendor", "ports", "rtt", "first_seen", "last_seen"],
        "hidden": ["mac", "rtt"],
    });
    let p = DiscoveryPrefs::from_json(Some(&old));
    assert_eq!(
        &p.columns[..4],
        &[Column::Name, Column::Ip, Column::Status, Column::Type]
    );
    assert_eq!(p.columns.len(), Column::ALL.len());
    assert_eq!(
        p.hidden,
        vec![
            Column::Mac,
            Column::Rtt,
            Column::System,
            Column::Group,
            Column::Uptime
        ]
    );
    assert_eq!(
        p.visible(),
        [
            Column::Name,
            Column::Ip,
            Column::Status,
            Column::Type,
            Column::Vendor,
            Column::Ports,
            Column::FirstSeen,
            Column::LastSeen
        ]
    );
    // Saved again, it is the same.
    assert_eq!(DiscoveryPrefs::from_json(Some(&p.to_json())), p);
}
