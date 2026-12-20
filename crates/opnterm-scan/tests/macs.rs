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
/// SNMP, routes, and knows two devices on its subnet. The devices have
/// loopback addresses, so that a test that asks them over the network
/// never leaves this computer.
const GATEWAY: &str = r#"
.1.3.6.1.2.1.1.1.0 = STRING: "Ubiquiti UniFi UDM-SE"
.1.3.6.1.2.1.2.2.1.6.1 = Hex-STRING: 00 00 00 00 00 00
.1.3.6.1.2.1.2.2.1.6.4 = Hex-STRING: 74 83 C2 12 34 56
.1.3.6.1.2.1.4.1.0 = INTEGER: forwarding(1)
.1.3.6.1.2.1.4.20.1.2.10.1.1.1 = INTEGER: 4
.1.3.6.1.2.1.4.20.1.2.127.0.0.1 = INTEGER: 1
.1.3.6.1.2.1.4.35.1.4.4.1.4.127.0.0.2 = Hex-STRING: 24 A4 3C 0D 0E 0F
.1.3.6.1.2.1.4.35.1.4.4.1.4.127.0.0.3 = Hex-STRING: 3C 2A F4 01 02 03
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
    let known: HashSet<Ipv4Addr> = ["10.1.1.1", "127.0.0.2", "127.0.0.3"].map(ip).into();
    let seen = std::sync::atomic::AtomicBool::new(false);
    snmp::macs(
        &[(peer, ip("10.1.1.1"))],
        &[],
        &known,
        "public",
        t,
        &seen,
        &tx,
    )
    .await;
    assert!(seen.load(std::sync::atomic::Ordering::Relaxed));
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
                ip("127.0.0.2"),
                mac("24:a4:3c:0d:0e:0f"),
                MacSource::RouterArp
            ),
            (
                ip("127.0.0.3"),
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

#[test]
fn upnp_serial_number_as_mac() {
    let desc = |tags: &str| {
        format!(
            r#"<?xml version="1.0"?><root><device><friendlyName>Cam</friendlyName>{tags}</device></root>"#
        )
    };
    let serial = |v: &str| format!("<serialNumber>{v}</serialNumber>");
    for written in ["24:A4:3C:01:02:03", "24-a4-3c-01-02-03", "24A43C010203"] {
        let info = ssdp::parse_description(desc(&serial(written)).as_bytes()).unwrap();
        assert_eq!(info.serial_mac, Some(mac("24:a4:3c:01:02:03")), "{written}");
        assert_eq!(info.mac, None);
    }
    for bad in [
        "SN12345",
        "",
        "24A43C0102",
        "ff:ff:ff:ff:ff:ff",
        "01:00:5e:00:00:01",
    ] {
        let info = ssdp::parse_description(desc(&serial(bad)).as_bytes()).unwrap();
        assert_eq!(info.serial_mac, None, "{bad}");
    }
    // Both given: each is read on its own.
    let both = desc(&format!(
        "<macAddress>24:a4:3c:00:00:01</macAddress>{}",
        serial("24a43c000002")
    ));
    let info = ssdp::parse_description(both.as_bytes()).unwrap();
    assert_eq!(info.mac, Some(mac("24:a4:3c:00:00:01")));
    assert_eq!(info.serial_mac, Some(mac("24:a4:3c:00:00:02")));
}

#[test]
fn mdns_txt_macs() {
    use hickory_proto::op::{Message, MessageType, OpCode};
    use hickory_proto::rr::rdata::{A, SRV, TXT};
    use hickory_proto::rr::{Name, RData, Record};
    let name =
        |s: &str| Name::from_labels(s.trim_end_matches('.').split('.').map(str::as_bytes)).unwrap();
    let addr = ip("10.2.2.9");
    let reply = |service: &str, txt: &[&[u8]]| {
        let inst = format!("Thing.{service}.local.");
        let mut m = Message::new(0, MessageType::Response, OpCode::Query);
        m.additionals.push(Record::from_rdata(
            name(&inst),
            10,
            RData::SRV(SRV::new(0, 0, 80, name("thing.local."))),
        ));
        m.additionals.push(Record::from_rdata(
            name(&inst),
            10,
            RData::TXT(TXT::try_new(txt.iter().copied()).unwrap()),
        ));
        m.additionals.push(Record::from_rdata(
            name("thing.local."),
            10,
            RData::A(A(addr)),
        ));
        names::mdns::parse_reply(&m.to_vec().unwrap(), addr)
            .unwrap()
            .macs
    };
    let want = mac("24:a4:3c:01:02:03");
    assert_eq!(
        reply("_device-info._tcp", &[b"model=X", b"id=24:A4:3C:01:02:03"]),
        vec![(want, MacSource::Mdns)]
    );
    assert_eq!(
        reply("_hap._tcp", &[b"c#=1", b"id=24:A4:3C:01:02:03"]),
        vec![(want, MacSource::HomeKit)]
    );
    assert_eq!(
        reply("_http._tcp", &[b"macaddress=24-a4-3c-01-02-03"]),
        vec![(want, MacSource::Mdns)]
    );
    assert_eq!(
        reply("_airplay._tcp", &[b"deviceid=24:A4:3C:01:02:03"]),
        vec![(want, MacSource::Mdns)]
    );
    // Invalid, multicast, zero, or an `id=` of some other service: ignored.
    for (svc, t) in [
        ("_hap._tcp", &b"id=not-a-mac"[..]),
        ("_hap._tcp", b"id=01:00:5e:01:02:03"),
        ("_device-info._tcp", b"id=00:00:00:00:00:00"),
        ("_device-info._tcp", b"id=ff:ff:ff:ff:ff:ff"),
        ("_googlecast._tcp", b"id=24:A4:3C:01:02:03"),
    ] {
        assert!(reply(svc, &[t, b"model=Y"]).is_empty(), "{svc} {t:?}");
    }
}

#[test]
fn the_new_sources_rank_below_upnp_mac_address() {
    let mut d = Device::new(ip("10.1.1.2"));
    for (m, s) in [
        ("24:a4:3c:00:00:09", MacSource::HomeKit),
        ("24:a4:3c:00:00:08", MacSource::Mdns),
        ("24:a4:3c:00:00:07", MacSource::UpnpSerial),
        ("24:a4:3c:00:00:06", MacSource::Upnp),
    ] {
        assert!(names::apply(&mut d, Finding::Mac(mac(m), s)), "{m}");
    }
    assert_eq!(d.mac_source, Some(MacSource::Upnp));
    // Worse sources after a better one change nothing.
    for s in [MacSource::UpnpSerial, MacSource::Mdns, MacSource::HomeKit] {
        assert!(!names::apply(
            &mut d,
            Finding::Mac(mac("24:a4:3c:00:00:0a"), s)
        ));
    }
    // NetBIOS beats every one of them.
    let mut d = Device::new(ip("10.1.1.3"));
    assert!(names::apply(
        &mut d,
        Finding::Mac(mac("24:a4:3c:00:00:07"), MacSource::UpnpSerial)
    ));
    assert!(names::apply(
        &mut d,
        Finding::Mac(mac("00:15:5d:00:00:05"), MacSource::NetBios)
    ));
    assert!(!names::apply(
        &mut d,
        Finding::Mac(mac("24:a4:3c:00:00:08"), MacSource::Mdns)
    ));
    assert_eq!(d.mac, Some(mac("00:15:5d:00:00:05")));
    // The neighbour table's MAC is kept over all of them.
    let mut local = Device::new(ip("192.168.1.5"));
    local.mac = Some(mac("a4:83:e7:01:02:03"));
    assert!(!names::apply(
        &mut local,
        Finding::Mac(mac("24:a4:3c:00:00:08"), MacSource::Mdns)
    ));
    assert_eq!(
        MacSource::HomeKit.label(),
        "from the device (HomeKit ID, may not be the real address)"
    );
}

#[test]
fn forwarding_is_learned_once_and_kept() {
    let mut d = Device::new(ip("10.1.1.1"));
    assert!(!d.forwards && !d.gateway);
    assert!(names::apply(&mut d, Finding::Forwards));
    assert!(d.forwards);
    // Told again, nothing changes; nothing clears it.
    assert!(!names::apply(&mut d, Finding::Forwards));
    assert!(d.forwards);
}

fn found(addr: &str) -> Device {
    let mut d = Device::new(ip(addr));
    d.open_ports = vec![22, 80];
    d.ping = true;
    d.rtt = Some(Duration::from_millis(3));
    d
}

async fn asked(
    devices: Vec<Device>,
    router: SocketAddr,
) -> (Vec<opnterm_scan::ScanEvent>, std::time::Duration) {
    asked_within(devices, router, Duration::from_secs(5)).await
}

async fn asked_within(
    devices: Vec<Device>,
    router: SocketAddr,
    limit: Duration,
) -> (Vec<opnterm_scan::ScanEvent>, std::time::Duration) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let start = std::time::Instant::now();
    let run = tokio::spawn(async move {
        opnterm_scan::ask_snmp_at(
            devices,
            opnterm_scan::Community("public".into()),
            &[router.ip().to_string().parse().unwrap()],
            router.port(),
            limit,
            tx,
        )
        .await;
    });
    let mut events = Vec::new();
    while let Some(e) = rx.recv().await {
        events.push(e);
    }
    run.await.unwrap();
    (events, start.elapsed())
}

#[tokio::test]
async fn the_router_fills_in_missing_macs() {
    let router = agent(GATEWAY).await;
    let before = vec![found("127.0.0.2"), found("127.0.0.3")];
    let (events, _) = asked(before.clone(), router).await;
    let n = events.len();
    assert!(matches!(
        events[n - 2],
        opnterm_scan::ScanEvent::Asked {
            router_answered: true
        }
    ));
    let opnterm_scan::ScanEvent::Finished { devices, .. } = &events[n - 1] else {
        panic!("Finished comes last: {events:?}");
    };
    assert_eq!(devices.len(), 2);
    for (d, want) in devices
        .iter()
        .zip(["24:a4:3c:0d:0e:0f", "3c:2a:f4:01:02:03"])
    {
        assert_eq!(d.mac, Some(mac(want)));
        assert_eq!(d.mac_source, Some(MacSource::RouterArp));
    }
    for (d, b) in devices.iter().zip(&before) {
        assert_eq!(
            (&d.open_ports, d.ping, d.rtt),
            (&b.open_ports, b.ping, b.rtt)
        );
    }
}

#[tokio::test]
async fn a_silent_router_is_reported() {
    // Bound, never answered.
    let sock = tokio::net::UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let router = sock.local_addr().unwrap();
    let before = vec![found("127.0.0.2"), found("127.0.0.3")];
    let (events, took) = asked(before.clone(), router).await;
    let n = events.len();
    assert!(matches!(
        events[n - 2],
        opnterm_scan::ScanEvent::Asked {
            router_answered: false
        }
    ));
    let opnterm_scan::ScanEvent::Finished { devices, .. } = &events[n - 1] else {
        panic!("Finished comes last: {events:?}");
    };
    assert_eq!(devices, &before);
    assert!(took < Duration::from_secs(6), "{took:?}");
    drop(sock);
}

/// How a fake agent treats one request.
enum Reply {
    Now,
    After(Duration),
    /// A whole-request error (`noSuchName`), as some small agents give.
    Error,
    Silent,
}

/// An agent that decides, request by request, how to answer: for a
/// device that is slow or odd. It listens on 127.0.0.1 only.
async fn odd_agent(
    walk: &str,
    how: impl Fn(&opnterm_scan::snmp::message::Pdu) -> Reply + Send + 'static,
) -> SocketAddr {
    use opnterm_scan::snmp::ber::GET_RESPONSE;
    use opnterm_scan::snmp::message::{Pdu, parse_v2c, v2c};
    let sock = tokio::net::UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = sock.local_addr().unwrap();
    let mut agent = Agent::new(parse_walk_text(walk), Some("public".into()), None);
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65_535];
        loop {
            let Ok((n, from)) = sock.recv_from(&mut buf).await else {
                continue;
            };
            let Some((community, pdu)) = parse_v2c(&buf[..n]) else {
                continue;
            };
            let answer = match how(&pdu) {
                Reply::Silent => continue,
                Reply::Now => agent.answer(&buf[..n]),
                Reply::After(d) => {
                    tokio::time::sleep(d).await;
                    agent.answer(&buf[..n])
                }
                Reply::Error => Some(v2c(
                    &community,
                    &Pdu {
                        tag: GET_RESPONSE,
                        request_id: pdu.request_id,
                        a: 2,
                        b: 1,
                        binds: pdu.binds.clone(),
                    },
                )),
            };
            if let Some(a) = answer {
                let _ = sock.send_to(&a, from).await;
            }
        }
    });
    addr
}

fn asks_for(pdu: &opnterm_scan::snmp::message::Pdu, oid: &[u32]) -> bool {
    pdu.binds.iter().any(|(o, _)| o == oid)
}

/// A gateway whose own MAC lookup is slow (it never answers) and whose
/// ARP table is slow too: the ask ends before the table is read in full,
/// but the router did answer, and the table is read first, not after the
/// per-device step.
#[tokio::test]
async fn a_router_that_answered_is_reported_even_when_the_ask_is_cut() {
    use opnterm_scan::names::snmp::SYS_NAME;
    let router = odd_agent(
        r#"
.1.3.6.1.2.1.1.5.0 = STRING: "gw"
.1.3.6.1.2.1.4.35.1.4.4.1.4.127.0.0.1 = Hex-STRING: 24 A4 3C 0D 0E 0F
"#,
        |pdu| {
            if pdu.tag == opnterm_scan::snmp::ber::GET_REQUEST {
                if asks_for(pdu, SYS_NAME) {
                    Reply::Now
                } else {
                    // The device's own MAC: never.
                    Reply::Silent
                }
            } else {
                Reply::After(Duration::from_millis(600))
            }
        },
    )
    .await;
    // The device is the router itself, asked on 127.0.0.1.
    let (events, took) = asked_within(
        vec![found("127.0.0.1")],
        router,
        Duration::from_millis(1100),
    )
    .await;
    let n = events.len();
    assert!(
        matches!(
            events[n - 2],
            opnterm_scan::ScanEvent::Asked {
                router_answered: true
            }
        ),
        "{events:?}"
    );
    assert!(took < Duration::from_millis(2500), "{took:?}");
    let opnterm_scan::ScanEvent::Finished { devices, .. } = &events[n - 1] else {
        panic!("Finished comes last: {events:?}");
    };
    // Its table was read: the MAC came from the router.
    assert_eq!(devices[0].mac, Some(mac("24:a4:3c:0d:0e:0f")));
    assert_eq!(devices[0].mac_source, Some(MacSource::RouterArp));
}

/// An agent that fails the whole request for a missing uptime still gives
/// its name and description.
#[tokio::test]
async fn an_agent_that_rejects_the_uptimes_still_gives_its_name() {
    use opnterm_scan::names::snmp::HR_SYSTEM_UPTIME;
    let device = odd_agent(
        r#"
.1.3.6.1.2.1.1.1.0 = STRING: "Tiny Switch 1.0"
.1.3.6.1.2.1.1.5.0 = STRING: "closet-sw"
"#,
        |pdu| {
            if asks_for(pdu, HR_SYSTEM_UPTIME) {
                Reply::Error
            } else if asks_for(pdu, opnterm_scan::names::snmp::SYS_NAME) {
                Reply::Now
            } else {
                Reply::Silent
            }
        },
    )
    .await;
    let (events, _) = asked(vec![found("127.0.0.1")], device).await;
    let n = events.len();
    let opnterm_scan::ScanEvent::Finished { devices, .. } = &events[n - 1] else {
        panic!("Finished comes last: {events:?}");
    };
    assert_eq!(devices[0].sys_descr.as_deref(), Some("Tiny Switch 1.0"));
    assert!(
        devices[0].names.iter().any(|(_, name)| name == "closet-sw"),
        "{:?}",
        devices[0].names
    );
}

/// A device that refuses the uptimes is asked again at once, inside the
/// first window: it adds no time before the router's table is read, so the
/// table still arrives within `ask_snmp`'s 5 s.
#[tokio::test]
async fn a_picky_device_does_not_hold_up_the_router_table() {
    use opnterm_scan::names::snmp::{HR_SYSTEM_UPTIME, SYS_NAME};
    // The picky device is the router too; 127.0.0.2 never answers, so the
    // first window runs its full length.
    let router = odd_agent(
        r#"
.1.3.6.1.2.1.1.1.0 = STRING: "Tiny Router 1.0"
.1.3.6.1.2.1.1.5.0 = STRING: "picky-gw"
.1.3.6.1.2.1.4.35.1.4.4.1.4.127.0.0.2 = Hex-STRING: 24 A4 3C 0D 0E 0F
"#,
        |pdu| {
            if pdu.tag != opnterm_scan::snmp::ber::GET_REQUEST {
                Reply::Now
            } else if asks_for(pdu, HR_SYSTEM_UPTIME) {
                Reply::Error
            } else if asks_for(pdu, SYS_NAME) {
                Reply::Now
            } else {
                Reply::Silent
            }
        },
    )
    .await;
    let (events, took) = asked(vec![found("127.0.0.1"), found("127.0.0.2")], router).await;
    assert!(took < Duration::from_secs(5), "{took:?}");
    let n = events.len();
    let opnterm_scan::ScanEvent::Finished { devices, .. } = &events[n - 1] else {
        panic!("Finished comes last: {events:?}");
    };
    assert!(
        devices[0].names.iter().any(|(_, name)| name == "picky-gw"),
        "{:?}",
        devices[0].names
    );
    assert_eq!(devices[1].mac, Some(mac("24:a4:3c:0d:0e:0f")), "{events:?}");
    assert_eq!(devices[1].mac_source, Some(MacSource::RouterArp));
}
