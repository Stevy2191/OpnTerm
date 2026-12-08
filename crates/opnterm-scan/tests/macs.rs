// SPDX-License-Identifier: GPL-3.0-or-later
//! MAC addresses across routers (#54): which source wins, the NetBIOS unit
//! ID, UPnP's `<macAddress>`, both ARP tables, and the device's own SNMP
//! and a router's ARP table read from a test agent.
use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use opnterm_scan::names::{self, Finding, netbios, snmp, ssdp};
use opnterm_scan::snmp::agent::Agent;
use opnterm_scan::snmp::parse_walk_text;
use opnterm_scan::{Device, MacAddr, MacSource, Vendor};

fn ip(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

fn mac(s: &str) -> MacAddr {
    s.parse().unwrap()
}

#[test]
fn a_better_source_replaces_a_worse_one() {
    let mut d = Device::new(ip("10.1.1.1"));
    // UPnP first, then the router's table, then the device itself.
    assert!(names::apply(
        &mut d,
        Finding::Mac(mac("24:a4:3c:00:00:01"), MacSource::Upnp)
    ));
    assert!(names::apply(
        &mut d,
        Finding::Mac(mac("74:83:c2:00:00:02"), MacSource::RouterArp)
    ));
    assert!(names::apply(
        &mut d,
        Finding::Mac(mac("74:83:c2:00:00:03"), MacSource::DeviceSnmp)
    ));
    // Worse ones after it change nothing.
    assert!(!names::apply(
        &mut d,
        Finding::Mac(mac("74:83:c2:00:00:04"), MacSource::RouterArp)
    ));
    assert!(!names::apply(
        &mut d,
        Finding::Mac(mac("00:15:5d:00:00:05"), MacSource::NetBios)
    ));
    assert_eq!(d.mac, Some(mac("74:83:c2:00:00:03")));
    assert_eq!(d.mac_source, Some(MacSource::DeviceSnmp));
    assert!(matches!(&d.vendor, Some(Vendor::Known(v)) if v.contains("Ubiquiti")));
    assert_eq!(d.mac_source.unwrap().label(), "from the device (SNMP)");

    // The neighbour table beats them all, with or without its source set.
    let mut local = Device::new(ip("192.168.1.5"));
    local.mac = Some(mac("a4:83:e7:01:02:03"));
    assert!(!names::apply(
        &mut local,
        Finding::Mac(mac("74:83:c2:00:00:03"), MacSource::DeviceSnmp)
    ));
    assert_eq!(local.mac, Some(mac("a4:83:e7:01:02:03")));

    // Never a group or empty address.
    let mut d = Device::new(ip("10.1.1.9"));
    assert!(!names::apply(
        &mut d,
        Finding::Mac(mac("01:00:5e:00:00:fb"), MacSource::RouterArp)
    ));
    assert!(!names::apply(
        &mut d,
        Finding::Mac(mac("00:00:00:00:00:00"), MacSource::RouterArp)
    ));
    assert_eq!(d.mac, None);
}

/// A node status reply with one name, then `stats` (the statistics,
/// which start with the unit ID).
fn node_status(stats: &[u8]) -> Vec<u8> {
    let mut p = vec![0x12, 0x34, 0x84, 0x00, 0, 0, 0, 1, 0, 0, 0, 0];
    p.push(32);
    p.extend(std::iter::repeat_n(b'A', 32));
    p.push(0);
    p.extend_from_slice(&[0x00, 0x21, 0x00, 0x01, 0, 0, 0, 0]);
    p.extend_from_slice(&((1 + 18 + stats.len()) as u16).to_be_bytes());
    p.push(1);
    let mut e = [b' '; 15];
    e[..6].copy_from_slice(b"PC-042");
    p.extend_from_slice(&e);
    p.extend_from_slice(&[0x00, 0x04, 0x00]);
    p.extend_from_slice(stats);
    p
}

#[test]
fn netbios_unit_id_is_the_mac() {
    let mut stats = vec![0x00, 0x15, 0x5d, 1, 2, 3];
    stats.extend([0u8; 40]);
    let st = netbios::parse_status(&node_status(&stats), Some(0x1234)).unwrap();
    assert_eq!(st.name.as_deref(), Some("PC-042"));
    assert_eq!(st.mac, Some(mac("00:15:5d:01:02:03")));
    // Samba's zeros are no MAC.
    let st = netbios::parse_status(&node_status(&[0u8; 46]), None).unwrap();
    assert_eq!(st.mac, None);
    // Cut before the unit ID ends: the name, no MAC.
    let st = netbios::parse_status(&node_status(&stats[..4]), None).unwrap();
    assert_eq!(st.name.as_deref(), Some("PC-042"));
    assert_eq!(st.mac, None);
}

#[test]
fn upnp_mac_address() {
    let desc = |m: &str| {
        format!(
            r#"<?xml version="1.0"?><root><device><friendlyName>Cam</friendlyName>
            <macAddress>{m}</macAddress></device></root>"#
        )
    };
    for written in ["24:A4:3C:01:02:03", "24-a4-3c-01-02-03", "24A43C010203"] {
        let info = ssdp::parse_description(desc(written).as_bytes()).unwrap();
        assert_eq!(info.mac, Some(mac("24:a4:3c:01:02:03")), "{written}");
    }
    for bad in [
        "",
        "00:00:00:00:00:00",
        "ff:ff:ff:ff:ff:ff",
        "not a mac",
        "24A43C0102",
    ] {
        let info = ssdp::parse_description(desc(bad).as_bytes()).unwrap();
        assert_eq!(info.mac, None, "{bad}");
    }
}

#[test]
fn both_arp_tables_are_read() {
    let w = parse_walk_text(
        r#"
.1.3.6.1.2.1.4.35.1.4.5.1.4.10.1.1.2 = Hex-STRING: 74 83 C2 0A 0B 0C
.1.3.6.1.2.1.4.35.1.4.5.1.10.1.1.3 = Hex-STRING: 24 A4 3C 0D 0E 0F
.1.3.6.1.2.1.4.35.1.4.5.2.16.254.128.0.0.0.0.0.0.0.0.0.0.0.0.0.1 = Hex-STRING: 74 83 C2 00 00 01
.1.3.6.1.2.1.4.35.1.4.5.1.4.10.1.1.4 = Hex-STRING: 00 00 00 00 00 00
.1.3.6.1.2.1.4.22.1.2.7.10.1.2.9 = Hex-STRING: 00 15 5D 01 02 03
.1.3.6.1.2.1.4.22.1.2.7.10.1.2.300 = Hex-STRING: 00 15 5D 01 02 04
"#,
    );
    let rows = snmp::arp_rows(&w);
    assert!(
        rows.contains(&(ip("10.1.1.2"), mac("74:83:c2:0a:0b:0c"))),
        "{rows:?}"
    );
    // Without the address's length, as some agents send it.
    assert!(rows.contains(&(ip("10.1.1.3"), mac("24:a4:3c:0d:0e:0f"))));
    assert!(rows.contains(&(ip("10.1.2.9"), mac("00:15:5d:01:02:03"))));
    // IPv6, an empty MAC and an arc over 255 are skipped.
    assert_eq!(rows.len(), 3, "{rows:?}");
}

#[test]
fn proxy_arp_and_unknown_addresses_are_dropped() {
    let next_hop = mac("74:83:c2:ff:ff:ff");
    let mut rows: Vec<(Ipv4Addr, MacAddr)> = (10..20)
        .map(|i| (Ipv4Addr::new(10, 1, 1, i), next_hop))
        .collect();
    rows.push((ip("10.1.1.2"), mac("24:a4:3c:0d:0e:0f")));
    rows.push((ip("10.9.9.9"), mac("24:a4:3c:01:01:01")));
    let known: HashSet<Ipv4Addr> = (1..30).map(|i| Ipv4Addr::new(10, 1, 1, i)).collect();
    let t = snmp::trusted(rows, &known);
    assert_eq!(t, vec![(ip("10.1.1.2"), mac("24:a4:3c:0d:0e:0f"))]);
}

async fn agent(walk: &str) -> SocketAddr {
    let sock = tokio::net::UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = sock.local_addr().unwrap();
    tokio::spawn(Agent::new(parse_walk_text(walk), Some("public".into()), None).serve(sock));
    addr
}

/// The gateway from the issue: a UniFi router at 10.1.1.1 that answers
/// SNMP, routes, and knows two devices on its subnet.
const GATEWAY: &str = r#"
.1.3.6.1.2.1.1.1.0 = STRING: "Ubiquiti UniFi UDM-SE"
.1.3.6.1.2.1.2.2.1.6.1 = Hex-STRING: 00 00 00 00 00 00
.1.3.6.1.2.1.2.2.1.6.4 = Hex-STRING: 74 83 C2 12 34 56
.1.3.6.1.2.1.4.1.0 = INTEGER: forwarding(1)
.1.3.6.1.2.1.4.20.1.2.10.1.1.1 = INTEGER: 4
.1.3.6.1.2.1.4.20.1.2.127.0.0.1 = INTEGER: 1
.1.3.6.1.2.1.4.35.1.4.4.1.4.10.1.1.2 = Hex-STRING: 24 A4 3C 0D 0E 0F
.1.3.6.1.2.1.4.35.1.4.4.1.4.10.1.1.3 = Hex-STRING: 3C 2A F4 01 02 03
.1.3.6.1.2.1.4.35.1.4.4.1.4.10.1.10.7 = Hex-STRING: 3C 2A F4 09 09 09
"#;

#[tokio::test]
async fn the_gateways_own_mac_and_its_arp_table() {
    let peer = agent(GATEWAY).await;
    let security = || opnterm_scan::snmp::Security::V2c {
        community: zeroize::Zeroizing::new("public".into()),
    };
    let t = Duration::from_millis(500);
    let own = snmp::own_mac(peer, ip("10.1.1.1"), security(), t).await;
    assert_eq!(own.mac, Some(mac("74:83:c2:12:34:56")));
    assert!(own.forwards);

    let (tx, mut rx) = tokio::sync::mpsc::channel(32);
    let known: HashSet<Ipv4Addr> = ["10.1.1.1", "10.1.1.2", "10.1.1.3"].map(ip).into();
    snmp::macs(&[(peer, ip("10.1.1.1"))], &[], &known, "public", t, &tx).await;
    drop(tx);
    let mut got = Vec::new();
    while let Some((addr, f)) = rx.recv().await {
        if let Finding::Mac(m, s) = f {
            got.push((addr, m, s));
        }
    }
    got.sort();
    assert_eq!(
        got,
        vec![
            (
                ip("10.1.1.1"),
                mac("74:83:c2:12:34:56"),
                MacSource::DeviceSnmp
            ),
            (
                ip("10.1.1.2"),
                mac("24:a4:3c:0d:0e:0f"),
                MacSource::RouterArp
            ),
            (
                ip("10.1.1.3"),
                mac("3c:2a:f4:01:02:03"),
                MacSource::RouterArp
            ),
        ]
    );
}

#[tokio::test]
async fn older_tables_and_a_device_that_does_not_route() {
    // ipAddressIfIndex and ipNetToMedia only; not a router.
    let peer = agent(
        r#"
.1.3.6.1.2.1.2.2.1.6.2 = Hex-STRING: 3C 2A F4 AA BB CC
.1.3.6.1.2.1.4.1.0 = INTEGER: notForwarding(2)
.1.3.6.1.2.1.4.34.1.3.1.4.10.1.1.20 = INTEGER: 2
.1.3.6.1.2.1.4.22.1.2.2.10.1.1.21 = Hex-STRING: 24 A4 3C 00 00 21
"#,
    )
    .await;
    let security = || opnterm_scan::snmp::Security::V2c {
        community: zeroize::Zeroizing::new("public".into()),
    };
    let t = Duration::from_millis(500);
    let own = snmp::own_mac(peer, ip("10.1.1.20"), security(), t).await;
    assert_eq!(own.mac, Some(mac("3c:2a:f4:aa:bb:cc")));
    assert!(!own.forwards);
    // Read as a router anyway (a gateway the scan was told of).
    let rows = snmp::router_arp(peer, security(), t).await;
    assert_eq!(rows, vec![(ip("10.1.1.21"), mac("24:a4:3c:00:00:21"))]);
    // A wrong community: nothing, quickly.
    let wrong = opnterm_scan::snmp::Security::V2c {
        community: zeroize::Zeroizing::new("private".into()),
    };
    let start = std::time::Instant::now();
    assert_eq!(
        snmp::own_mac(peer, ip("10.1.1.20"), wrong, Duration::from_millis(200))
            .await
            .mac,
        None
    );
    assert!(start.elapsed() < Duration::from_secs(3));
}
