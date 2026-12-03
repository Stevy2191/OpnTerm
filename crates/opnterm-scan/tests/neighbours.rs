// SPDX-License-Identifier: GPL-3.0-or-later
//! MAC addresses: the neighbour table parsers (recorded Linux and macOS
//! output, a synthetic routing sysctl dump), manufacturer lookup and adding
//! the table to scan results.

use std::net::{IpAddr, Ipv4Addr};

use opnterm_scan::neigh::*;
use opnterm_scan::oui::{self, Table};
use opnterm_scan::*;

fn mac(s: &str) -> MacAddr {
    s.parse().unwrap()
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn v4(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

/// (address, MAC, interface) of each entry, for compact assertions.
fn summary(n: &[Neighbour]) -> Vec<(IpAddr, String, Option<&str>)> {
    n.iter()
        .map(|n| (n.addr, n.mac.to_string(), n.interface.as_deref()))
        .collect()
}

#[test]
fn mac_parse_and_bits() {
    assert_eq!(mac("a4:83:e7:1:2:3").to_string(), "a4:83:e7:01:02:03");
    assert_eq!(mac("A4-83-E7-01-02-03"), mac("a4:83:e7:01:02:03"));
    for bad in [
        "",
        "a4:83:e7:01:02",
        "a4:83:e7:01:02:03:04",
        "a4:83:e7:01:02:xyz",
        "a4::e7:1:2:3",
    ] {
        assert!(bad.parse::<MacAddr>().is_err(), "{bad}");
    }
    assert!(mac("00:00:00:00:00:00").is_zero());
    assert!(!mac("00:00:00:00:00:00").is_unicast());
    assert!(mac("ff:ff:ff:ff:ff:ff").is_multicast());
    assert!(mac("01:00:5e:00:00:fb").is_multicast());
    assert!(mac("b8:27:eb:12:34:56").is_unicast());
    // Locally administered (randomised) addresses: 0x02 in the first byte.
    for private in [
        "da:a1:19:00:11:22",
        "02:00:00:00:00:01",
        "f6:12:34:56:78:9a",
    ] {
        assert!(mac(private).is_private(), "{private}");
        assert_eq!(vendor_of(mac(private)), Some(Vendor::Private));
    }
    // The registry wins: some old blocks have the local bit set.
    assert!(mac("02:07:01:00:00:01").is_private());
    assert_eq!(
        vendor_of(mac("02:07:01:00:00:01")),
        Some(Vendor::Known("RACAL-DATACOM".into()))
    );
    assert!(!mac("a4:83:e7:01:02:03").is_private());
    assert_eq!(Vendor::Private.to_string(), "Private address");
}

#[test]
fn linux_proc_net_arp() {
    let n = parse_proc_net_arp(include_str!("fixtures/proc_net_arp.txt"));
    // Incomplete (flags 0x0) and all-zero entries are skipped.
    assert_eq!(
        summary(&n),
        vec![
            (ip("192.168.1.1"), "a4:83:e7:01:02:03".into(), Some("eth0")),
            (ip("192.168.1.20"), "b8:27:eb:12:34:56".into(), Some("eth0")),
            (
                ip("192.168.1.77"),
                "da:a1:19:00:11:22".into(),
                Some("wlan0")
            ),
            (ip("192.168.1.99"), "00:1b:54:aa:bb:cc".into(), Some("eth0")),
        ]
    );
    assert!(parse_proc_net_arp("").is_empty());
    assert!(parse_proc_net_arp("garbage\nmore garbage here").is_empty());
}

#[test]
fn linux_ip_4_neigh_states() {
    let n = parse_ip_neigh(include_str!("fixtures/ip_4_neigh.txt"));
    let states: Vec<_> = n.iter().map(|n| (n.addr.to_string(), n.state)).collect();
    assert_eq!(
        states,
        vec![
            ("192.168.1.1".into(), NeighState::Reachable),
            ("192.168.1.20".into(), NeighState::Stale),
            ("192.168.1.21".into(), NeighState::Checking),
            ("192.168.1.22".into(), NeighState::Checking),
            ("192.168.1.99".into(), NeighState::Permanent),
        ]
    );
    // /proc/net/arp keeps the complete flag on stale entries: no state.
    let p = parse_proc_net_arp(include_str!("fixtures/proc_net_arp.txt"));
    assert_eq!(p[0].state, NeighState::Unknown);
    assert_eq!(p[3].state, NeighState::Permanent); // flags 0x6
}

#[test]
fn linux_ip_neigh() {
    let n = parse_ip_neigh(include_str!("fixtures/ip_6_neigh.txt"));
    // FAILED, INCOMPLETE and multicast entries are skipped; STALE and
    // DELAY ones still have a MAC.
    assert_eq!(
        summary(&n),
        vec![
            (ip("fe80::1"), "a4:83:e7:01:02:03".into(), Some("eth0")),
            (
                ip("fe80::ba27:ebff:fe12:3456"),
                "b8:27:eb:12:34:56".into(),
                Some("eth0")
            ),
            (
                ip("2001:db8::20"),
                "00:1b:54:aa:bb:cc".into(),
                Some("wlan0")
            ),
        ]
    );
}

#[test]
fn macos_arp_an() {
    let n = parse_arp_an(include_str!("fixtures/arp_an.txt"));
    // Incomplete, broadcast and multicast entries are skipped; macOS drops
    // leading zeros in each byte.
    assert_eq!(
        summary(&n),
        vec![
            (ip("192.168.1.1"), "a4:83:e7:01:02:03".into(), Some("en0")),
            (ip("192.168.1.20"), "b8:27:eb:12:34:56".into(), Some("en0")),
            (ip("192.168.1.77"), "da:a1:19:00:11:22".into(), Some("en0")),
            (ip("192.168.1.254"), "00:1b:54:aa:bb:cc".into(), Some("en0")),
        ]
    );
}

#[test]
fn macos_ndp_an() {
    let n = parse_ndp_an(include_str!("fixtures/ndp_an.txt"));
    assert_eq!(
        summary(&n),
        vec![
            (ip("fe80::1"), "a4:83:e7:01:02:03".into(), Some("en0")),
            (
                ip("fe80::ba27:ebff:fe12:3456"),
                "b8:27:eb:12:34:56".into(),
                Some("en0")
            ),
            (
                ip("fe80::aede:48ff:fe00:1122"),
                "ac:de:48:00:11:22".into(),
                Some("en5")
            ),
        ]
    );
}

/// One routing message as the macOS sysctl returns it: `rt_msghdr` (92
/// bytes), then the destination and a `sockaddr_dl` gateway, each padded
/// to 4 bytes, then a netmask sockaddr.
fn route_msg(version: u8, index: u16, dst: &[u8], dl: &[u8]) -> Vec<u8> {
    route_msg_expiring(version, index, 1000, dst, dl)
}

fn route_msg_expiring(version: u8, index: u16, expire: i32, dst: &[u8], dl: &[u8]) -> Vec<u8> {
    let mut m = vec![0u8; RT_MSGHDR_LEN];
    m[RTM_EXPIRE_OFFSET..RTM_EXPIRE_OFFSET + 4].copy_from_slice(&expire.to_ne_bytes());
    m[2] = version;
    m[3] = 4; // RTM_GET
    m[4..6].copy_from_slice(&index.to_ne_bytes());
    m[8..12].copy_from_slice(&0x400i32.to_ne_bytes()); // RTF_LLINFO
    m[12..16].copy_from_slice(&0x7i32.to_ne_bytes()); // DST | GATEWAY | NETMASK
    for sa in [dst, dl, &[8u8, AF_INET, 0, 0, 255, 255, 255, 255][..]] {
        m.extend_from_slice(sa);
        while !m.len().is_multiple_of(4) {
            m.push(0);
        }
    }
    let len = m.len() as u16;
    m[0..2].copy_from_slice(&len.to_ne_bytes());
    m
}

fn sockaddr_in(a: [u8; 4]) -> Vec<u8> {
    let mut sa = vec![16, AF_INET, 0, 0];
    sa.extend_from_slice(&a);
    sa.resize(16, 0);
    sa
}

fn sockaddr_in6(a: [u8; 16]) -> Vec<u8> {
    let mut sa = vec![28, AF_INET6, 0, 0, 0, 0, 0, 0];
    sa.extend_from_slice(&a);
    sa.resize(28, 0);
    sa
}

/// A `sockaddr_dl` with an interface name and a link-layer address; its
/// length is left odd when short, as the kernel may.
fn sockaddr_dl(index: u16, name: &str, lladdr: &[u8]) -> Vec<u8> {
    let mut sa = vec![0, AF_LINK];
    sa.extend_from_slice(&index.to_ne_bytes());
    sa.extend_from_slice(&[6, name.len() as u8, lladdr.len() as u8, 0]);
    sa.extend_from_slice(name.as_bytes());
    sa.extend_from_slice(lladdr);
    sa.resize(sa.len().max(20), 0);
    sa[0] = sa.len() as u8;
    sa
}

#[test]
fn macos_route_dump() {
    let pi = [0xb8, 0x27, 0xeb, 0x12, 0x34, 0x56];
    let apple = [0xa4, 0x83, 0xe7, 0x01, 0x02, 0x03];
    let mut buf = Vec::new();
    // A complete entry naming its interface.
    buf.extend(route_msg(
        RTM_VERSION,
        4,
        &sockaddr_in([192, 168, 1, 20]),
        &sockaddr_dl(4, "en0", &pi),
    ));
    // Incomplete: no link-layer address yet.
    buf.extend(route_msg(
        RTM_VERSION,
        4,
        &sockaddr_in([192, 168, 1, 23]),
        &sockaddr_dl(4, "", &[]),
    ));
    // No name in the message: named by index.
    buf.extend(route_msg(
        RTM_VERSION,
        4,
        &sockaddr_in([192, 168, 1, 1]),
        &sockaddr_dl(4, "", &apple),
    ));
    // Another message version is skipped.
    buf.extend(route_msg(
        RTM_VERSION + 1,
        4,
        &sockaddr_in([192, 168, 1, 30]),
        &sockaddr_dl(4, "en0", &pi),
    ));
    // Broadcast.
    buf.extend(route_msg(
        RTM_VERSION,
        4,
        &sockaddr_in([192, 168, 1, 255]),
        &sockaddr_dl(4, "en0", &[0xff; 6]),
    ));
    // IPv6 link-local with the kernel's embedded scope (fe80:4::1).
    let mut ll = [0u8; 16];
    ll[0] = 0xfe;
    ll[1] = 0x80;
    ll[3] = 4;
    ll[15] = 1;
    buf.extend(route_msg(
        RTM_VERSION,
        4,
        &sockaddr_in6(ll),
        &sockaddr_dl(4, "en0", &apple),
    ));
    // A truncated message at the end is ignored.
    buf.extend_from_slice(&[200, 0, RTM_VERSION, 4, 0, 0]);

    let name_of = |i: u16| (i == 4).then(|| "en0".to_string());
    let n = parse_route_dump(&buf, name_of);
    assert_eq!(
        summary(&n),
        vec![
            (ip("192.168.1.20"), "b8:27:eb:12:34:56".into(), Some("en0")),
            (ip("192.168.1.1"), "a4:83:e7:01:02:03".into(), Some("en0")),
            (ip("fe80::1"), "a4:83:e7:01:02:03".into(), Some("en0")),
        ]
    );
    assert!(n.iter().all(|n| n.state == NeighState::Expires(1000)));
    assert!(parse_route_dump(&[], name_of).is_empty());
    assert!(parse_route_dump(&[0u8; 200], name_of).is_empty());
}

#[test]
fn oui_longest_prefix_wins() {
    let t = Table::parse(
        "70B3D5\tIEEE Registration Authority\n\
         70B3D5001\t  SOREDI   touch systems GmbH \n\
         C88ED1\tIEEE Registration Authority\n\
         C88ED11\tGerman Pipe GmbH\n\
         B827EB\tRaspberry Pi Foundation\n\
         not a line\n\
         12345\tWrong length\n",
    );
    assert_eq!(t.len(), 5);
    // MA-S (36 bits) over the MA-L block it sits in; names cleaned.
    assert_eq!(
        t.lookup(mac("70:b3:d5:00:1a:bc")),
        Some("SOREDI touch systems GmbH")
    );
    assert_eq!(
        t.lookup(mac("70:b3:d5:00:2a:bc")),
        Some("IEEE Registration Authority")
    );
    // MA-M (28 bits).
    assert_eq!(t.lookup(mac("c8:8e:d1:1f:ff:ff")), Some("German Pipe GmbH"));
    assert_eq!(
        t.lookup(mac("c8:8e:d1:2f:ff:ff")),
        Some("IEEE Registration Authority")
    );
    // MA-L (24 bits).
    assert_eq!(
        t.lookup(mac("b8:27:eb:12:34:56")),
        Some("Raspberry Pi Foundation")
    );
    assert_eq!(t.lookup(mac("00:11:22:33:44:55")), None);
}

#[test]
fn oui_built_in_registry() {
    // The real registry is built in, with all three block sizes.
    assert!(oui::table().len() > 30_000, "{}", oui::table().len());
    assert_eq!(
        oui::lookup(mac("b8:27:eb:12:34:56")),
        Some("Raspberry Pi Foundation")
    );
    assert_eq!(
        oui::lookup(mac("70:b3:d5:00:1a:bc")),
        Some("SOREDI touch systems GmbH")
    );
    assert_eq!(
        oui::lookup(mac("c8:8e:d1:1f:ff:ff")),
        Some("German Pipe GmbH")
    );
    assert_eq!(
        vendor_of(mac("b8:27:eb:12:34:56")),
        Some(Vendor::Known("Raspberry Pi Foundation".into()))
    );
}

fn device(addr: &str, ping: bool, ports: &[u16]) -> Device {
    Device {
        addr: v4(addr),
        name: None,
        ping,
        open_ports: ports.to_vec(),
        mac: None,
        vendor: None,
        arp_only: false,
    }
}

fn neighbour(addr: &str, m: &str, state: NeighState) -> Neighbour {
    Neighbour {
        addr: ip(addr),
        mac: mac(m),
        interface: Some("en0".into()),
        state,
    }
}

fn home() -> Vec<Interface> {
    vec![Interface {
        name: "en0".into(),
        addr: v4("192.168.1.10"),
        network: Network::new(v4("192.168.1.0"), 24).unwrap(),
    }]
}

/// (address, MAC, vendor, ping, ARP only) of each device.
type Row = (String, Option<String>, Option<String>, bool, bool);

fn rows(devices: &[Device]) -> Vec<Row> {
    devices
        .iter()
        .map(|d| {
            (
                d.addr.to_string(),
                d.mac.map(|m| m.to_string()),
                d.vendor.as_ref().map(Vendor::to_string),
                d.ping,
                d.arp_only,
            )
        })
        .collect()
}

fn s(x: &str) -> Option<String> {
    Some(x.to_string())
}

#[test]
fn neighbours_join_scan_results() {
    use NeighState::*;
    let table = vec![
        neighbour("192.168.1.20", "b8:27:eb:12:34:56", Stale),
        // Answered ARP only, confirmed during the scan.
        neighbour("192.168.1.5", "da:a1:19:00:11:22", Reachable),
        // Stale: maybe gone; it answered nothing else, so it is not listed.
        neighbour("192.168.1.6", "b8:27:eb:00:00:06", Stale),
        neighbour("192.168.1.7", "b8:27:eb:00:00:07", Unknown),
        neighbour("192.168.1.8", "b8:27:eb:00:00:08", Checking),
        // Static entries count.
        neighbour("192.168.1.9", "00:1b:54:aa:bb:cc", Permanent),
        // On the subnet but outside the chosen targets.
        neighbour("192.168.1.200", "b8:27:eb:00:00:01", Reachable),
        // A routed address: the table never has a MAC for those, but even
        // if it did it would be the router's.
        neighbour("10.9.0.7", "a4:83:e7:01:02:03", Reachable),
    ];
    let targets: Vec<Ipv4Addr> = (1..=50)
        .map(|i| Ipv4Addr::new(192, 168, 1, i))
        .chain((1..=10).map(|i| Ipv4Addr::new(10, 9, 0, i)))
        .collect();
    let mut devices = vec![
        device("10.9.0.7", true, &[22]),
        device("192.168.1.20", false, &[22]),
        device("192.168.1.30", true, &[]),
    ];
    attach_neighbours(&mut devices, None, &table, &targets, &home());
    assert_eq!(
        rows(&devices),
        vec![
            // The routed device keeps no MAC.
            ("10.9.0.7".into(), None, None, true, false),
            // The ARP-only device appears, with its private address.
            (
                "192.168.1.5".into(),
                s("da:a1:19:00:11:22"),
                s("Private address"),
                false,
                true
            ),
            (
                "192.168.1.9".into(),
                s("00:1b:54:aa:bb:cc"),
                s("Cisco Systems, Inc"),
                false,
                true
            ),
            // A device that answered a port gets its MAC even when stale.
            (
                "192.168.1.20".into(),
                s("b8:27:eb:12:34:56"),
                s("Raspberry Pi Foundation"),
                false,
                false
            ),
            // Answered ping but is not in the table.
            ("192.168.1.30".into(), None, None, true, false),
        ]
    );

    // Scanning only the routed subnet adds nothing from the table.
    let mut routed = Vec::new();
    let targets: Vec<Ipv4Addr> = (1..=10).map(|i| Ipv4Addr::new(10, 9, 0, i)).collect();
    attach_neighbours(&mut routed, None, &table, &targets, &home());
    assert!(routed.is_empty());
}

#[test]
fn macos_confirmed_by_change_during_scan() {
    use NeighState::*;
    let before = vec![
        // Renewed during the scan: its expiry moved forward.
        neighbour("192.168.1.2", "b8:27:eb:00:00:02", Expires(5000)),
        // Untouched: a leftover from a device that may be gone.
        neighbour("192.168.1.3", "b8:27:eb:00:00:03", Expires(5000)),
        // Another device took the address.
        neighbour("192.168.1.4", "b8:27:eb:00:00:04", Expires(5000)),
        // Static, untouched.
        neighbour("192.168.1.6", "b8:27:eb:00:00:06", Expires(0)),
    ];
    let after = vec![
        neighbour("192.168.1.2", "b8:27:eb:00:00:02", Expires(6200)),
        neighbour("192.168.1.3", "b8:27:eb:00:00:03", Expires(5000)),
        neighbour("192.168.1.4", "b8:27:eb:00:00:44", Expires(6200)),
        // Missing (or incomplete) before, complete now.
        neighbour("192.168.1.5", "b8:27:eb:00:00:05", Expires(6200)),
        neighbour("192.168.1.6", "b8:27:eb:00:00:06", Expires(0)),
    ];
    let targets: Vec<Ipv4Addr> = (1..=20).map(|i| Ipv4Addr::new(192, 168, 1, i)).collect();
    let mut devices = vec![device("192.168.1.3", true, &[])];
    attach_neighbours(&mut devices, Some(&before), &after, &targets, &home());
    let found: Vec<(String, bool, bool)> = devices
        .iter()
        .map(|d| (d.addr.to_string(), d.mac.is_some(), d.arp_only))
        .collect();
    assert_eq!(
        found,
        vec![
            ("192.168.1.2".into(), true, true),
            // Answered ping: keeps its MAC though the entry is old.
            ("192.168.1.3".into(), true, false),
            ("192.168.1.4".into(), true, true),
            ("192.168.1.5".into(), true, true),
        ]
    );
    // arp -an gives no expiry: only new entries count.
    let unknown = |a: &str, m: &str| neighbour(a, m, Unknown);
    let c = confirmed(
        Some(&[unknown("192.168.1.2", "b8:27:eb:00:00:02")]),
        &[
            unknown("192.168.1.2", "b8:27:eb:00:00:02"),
            unknown("192.168.1.5", "b8:27:eb:00:00:05"),
        ],
    );
    assert_eq!(c, [ip("192.168.1.5")].into_iter().collect());
}

#[test]
fn proxy_arp_adds_no_devices() {
    // A router answering ARP for every address: one MAC for 50 targets.
    let router = "00:1b:54:aa:bb:cc";
    let targets: Vec<Ipv4Addr> = (1..=50).map(|i| Ipv4Addr::new(192, 168, 1, i)).collect();
    let table: Vec<Neighbour> = targets
        .iter()
        .map(|a| neighbour(&a.to_string(), router, NeighState::Reachable))
        .collect();
    let mut devices = vec![device("192.168.1.1", true, &[80])];
    attach_neighbours(&mut devices, None, &table, &targets, &home());
    assert_eq!(devices.len(), 1);
    // The device that answered keeps the MAC.
    assert_eq!(devices[0].mac, Some(mac(router)));
    assert!(!devices[0].arp_only);

    // Four addresses for one MAC are still devices (a host with aliases).
    let table: Vec<Neighbour> = targets[..4]
        .iter()
        .map(|a| neighbour(&a.to_string(), router, NeighState::Reachable))
        .collect();
    let mut devices = Vec::new();
    attach_neighbours(&mut devices, None, &table, &targets, &home());
    assert_eq!(devices.len(), 4);
}

#[tokio::test]
async fn linux_waits_for_entries_being_confirmed() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    let targets: std::collections::HashSet<Ipv4Addr> =
        (1..=20).map(|i| Ipv4Addr::new(192, 168, 1, i)).collect();
    let known = [v4("192.168.1.2")].into_iter().collect();

    // DELAY now, REACHABLE on the second read.
    let reads = Arc::new(AtomicUsize::new(0));
    let r = reads.clone();
    let read = move || {
        let state = match r.fetch_add(1, Ordering::SeqCst) {
            0 => NeighState::Checking,
            _ => NeighState::Reachable,
        };
        vec![neighbour("192.168.1.5", "b8:27:eb:00:00:05", state)]
    };
    let first = read();
    assert!(pending_confirmation(&first, &targets, &known));
    let t = settle(first, read, &targets, &known, Duration::from_secs(6)).await;
    assert_eq!(t[0].state, NeighState::Reachable);
    assert_eq!(reads.load(Ordering::SeqCst), 2);

    // Still being confirmed when the wait runs out: not listed.
    let start = Instant::now();
    let stuck = || {
        vec![neighbour(
            "192.168.1.6",
            "b8:27:eb:00:00:06",
            NeighState::Checking,
        )]
    };
    let t = settle(
        stuck(),
        stuck,
        &targets,
        &known,
        Duration::from_millis(1200),
    )
    .await;
    assert!(start.elapsed() < Duration::from_secs(3));
    let mut devices = Vec::new();
    attach_neighbours(
        &mut devices,
        None,
        &t,
        &Vec::from_iter(targets.iter().copied()),
        &home(),
    );
    assert!(devices.is_empty());

    // Entries of devices that already answered are not waited for.
    let answered = || {
        vec![neighbour(
            "192.168.1.2",
            "b8:27:eb:00:00:02",
            NeighState::Checking,
        )]
    };
    let start = Instant::now();
    settle(
        answered(),
        answered,
        &targets,
        &known,
        Duration::from_secs(6),
    )
    .await;
    assert!(start.elapsed() < Duration::from_millis(100));
}
