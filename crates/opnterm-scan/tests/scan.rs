// SPDX-License-Identifier: GPL-3.0-or-later
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use opnterm_scan::*;

fn ip(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

#[test]
fn parse_targets() {
    let t = Targets::parse(" 192.168.1.77/24 ").unwrap();
    assert_eq!(
        t,
        Targets::Network(Network::new(ip("192.168.1.0"), 24).unwrap())
    );
    assert_eq!(t.to_string(), "192.168.1.0/24");
    assert_eq!(t.count(), 254);
    assert_eq!(t.first(), ip("192.168.1.1"));
    let a = t.addresses().unwrap();
    assert_eq!((a[0], a[253]), (ip("192.168.1.1"), ip("192.168.1.254")));

    assert_eq!(Targets::parse("10.0.9.10-50").unwrap().count(), 41);
    assert_eq!(Targets::parse("10.0.9.250-10.0.10.5").unwrap().count(), 12);
    assert_eq!(
        Targets::parse("10.0.9.7").unwrap().addresses().unwrap(),
        vec![ip("10.0.9.7")]
    );
    // /31 and /32 use every address.
    assert_eq!(Targets::parse("10.0.0.0/31").unwrap().count(), 2);
    assert_eq!(Targets::parse("10.0.0.5/32").unwrap().count(), 1);

    for bad in [
        "",
        "hello",
        "10.0.0.0/33",
        "10.0.0/24",
        "10.0.0.1-300",
        "10.0.0.9-10.0.0.1",
    ] {
        assert!(Targets::parse(bad).is_err(), "{bad}");
    }
    assert!(
        Targets::parse("10.0.0.9-10.0.0.1")
            .unwrap_err()
            .contains("ends before")
    );
}

#[test]
fn size_limit() {
    assert_eq!(
        Targets::parse("10.0.0.0/22")
            .unwrap()
            .addresses()
            .unwrap()
            .len(),
        1022
    );
    let e = Targets::parse("10.0.0.0/16")
        .unwrap()
        .addresses()
        .unwrap_err();
    assert_eq!(
        e,
        "That is 65,534 addresses. Scan at most 1,024 (a /22) at a time."
    );
}

#[test]
fn masks_and_networks() {
    assert_eq!(prefix_of(ip("255.255.255.0")), Some(24));
    assert_eq!(prefix_of(ip("255.255.252.0")), Some(22));
    assert_eq!(prefix_of(ip("255.255.255.255")), Some(32));
    assert_eq!(prefix_of(ip("0.0.0.0")), Some(0));
    assert_eq!(prefix_of(ip("255.0.255.0")), None);
    let n = Network::new(ip("10.1.2.3"), 16).unwrap();
    assert!(n.contains(ip("10.1.200.1")));
    assert!(!n.contains(ip("10.2.0.1")));
    assert_eq!(n.size(), 65536);
    assert_eq!(mask(0), 0);
    assert!(Network::new(ip("10.0.0.0"), 33).is_none());
}

#[test]
fn reach_descriptions() {
    let ifaces = vec![Interface {
        name: "en0".into(),
        addr: ip("192.168.1.20"),
        network: Network::new(ip("192.168.1.0"), 24).unwrap(),
    }];
    assert_eq!(ifaces[0].label(), "en0 \u{b7} 192.168.1.0/24");
    let r = reach(ip("192.168.1.9"), &ifaces);
    assert_eq!(
        r,
        Reach::Direct {
            interface: "en0".into()
        }
    );
    let here = if cfg!(target_os = "macos") {
        "on this Mac"
    } else {
        "on this computer"
    };
    assert!(r.describe("192.168.1.0/24").contains(here));
    // Loopback is reached from 127.0.0.1, which is none of `ifaces`.
    match reach(ip("127.0.0.1"), &ifaces) {
        Reach::Routed {
            interface: None,
            source,
        } => assert!(source.is_loopback()),
        other => panic!("{other:?}"),
    }
    let u = Reach::Unreachable("no route to that network".into());
    assert!(!u.reachable());
    assert_eq!(
        u.describe("10.9.0.0/24"),
        "10.9.0.0/24 cannot be reached: no route to that network."
    );
}

#[tokio::test]
async fn ports_open_refused() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let open = listener.local_addr().unwrap();
    let t = Duration::from_millis(500);
    assert_eq!(probe_port(open, t).await, PortState::Open);
    // A port nobody listens on: refused right away.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    assert_eq!(probe_port(closed, t).await, PortState::Refused);
    // TEST-NET-1 has no devices: silent on a normal network, or refused by a
    // firewall on the way (as in some CI sandboxes), never open.
    let none = SocketAddr::from((ip("192.0.2.1"), 22));
    assert_ne!(
        probe_port(none, Duration::from_millis(200)).await,
        PortState::Open
    );
}

#[test]
fn firewall_refusals() {
    assert!(!refusals_unreliable(3, 3));
    assert!(!refusals_unreliable(10, 254));
    assert!(!refusals_unreliable(228, 254));
    assert!(refusals_unreliable(254, 254));
    assert!(refusals_unreliable(240, 254));
}

#[tokio::test]
async fn scan_finds_a_local_listener() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let opts = ScanOptions {
        ports: vec![closed, port],
        connect_timeout: Duration::from_millis(300),
        ping_wait: Duration::from_millis(200),
        resolve_names: false,
        ..ScanOptions::default()
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    scan(vec![ip("127.0.0.1")], opts, tx).await;
    let mut events = Vec::new();
    while let Some(e) = rx.recv().await {
        events.push(e);
    }
    assert_eq!(events[0], ScanEvent::Progress { done: 0, total: 1 });
    assert!(events.contains(&ScanEvent::Progress { done: 1, total: 1 }));
    let Some(ScanEvent::Finished {
        devices,
        refusals_ignored,
        ..
    }) = events.last()
    else {
        panic!("{events:?}");
    };
    assert!(!refusals_ignored);
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].addr, ip("127.0.0.1"));
    // Only the open port is listed; the closed one just refused.
    assert_eq!(devices[0].open_ports, vec![port]);
    // It was reported as it answered, before the end.
    assert!(
        events.iter().any(|e| matches!(e,
            ScanEvent::Answered(d) if d.addr == ip("127.0.0.1") && d.open_ports == vec![port])),
        "{events:?}"
    );
}

#[tokio::test]
async fn refusals_are_not_streamed() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let opts = ScanOptions {
        ports: vec![closed],
        connect_timeout: Duration::from_millis(300),
        ping_wait: Duration::from_millis(200),
        resolve_names: false,
        ..ScanOptions::default()
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    scan(vec![ip("127.0.0.1")], opts, tx).await;
    let mut events = Vec::new();
    while let Some(e) = rx.recv().await {
        events.push(e);
    }
    // Only refused (and no ping here or a ping reply): reported at the
    // end, never as it came in, unless ping answered.
    let pinged = matches!(events.last(), Some(ScanEvent::Finished { devices, .. })
        if devices.iter().any(|d| d.ping));
    if !pinged {
        assert!(
            !events.iter().any(|e| matches!(e, ScanEvent::Answered(_))),
            "{events:?}"
        );
    }
    let Some(ScanEvent::Finished { devices, .. }) = events.last() else {
        panic!("{events:?}");
    };
    assert_eq!(devices.len(), 1);
}

#[test]
fn common_ports_preset() {
    assert_eq!(opnterm_scan::COMMON_PORTS.len(), 100);
    assert!(opnterm_scan::COMMON_PORTS.windows(2).all(|w| w[0] < w[1]));
    for p in opnterm_scan::DEFAULT_PORTS {
        assert!(opnterm_scan::COMMON_PORTS.contains(p), "{p}");
    }
}

/// An All ports scan: every port of an address, with the probes held to
/// the parallel limit (not one task per port), each open port reported as
/// it is found, and the scan ending with only the open ports kept.
#[tokio::test]
async fn all_ports_scan_streams_open_ports() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let opts = ScanOptions {
        ports: (1..=u16::MAX).collect(),
        connect_timeout: Duration::from_millis(300),
        ping_wait: Duration::from_millis(200),
        resolve_names: false,
        concurrency: 256,
        ..ScanOptions::default()
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let task = tokio::spawn(scan(vec![ip("127.0.0.1")], opts, tx));
    let mut streamed_before_end = false;
    let mut found = None;
    while let Some(e) = rx.recv().await {
        match e {
            ScanEvent::Answered(d) if d.open_ports.contains(&port) => streamed_before_end = true,
            ScanEvent::Finished { devices, .. } => found = Some(devices),
            _ => {}
        }
    }
    task.await.unwrap();
    assert!(
        streamed_before_end,
        "the open port was not reported while scanning"
    );
    let devices = found.expect("the scan finished");
    assert!(devices[0].open_ports.contains(&port));
    assert!(
        devices[0].open_ports.len() < 100,
        "only open ports are kept"
    );
}
