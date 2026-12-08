// SPDX-License-Identifier: GPL-3.0-or-later
//! Watching a network (#30): real inventory reports turned into timeline
//! events and alerts.

use std::net::Ipv4Addr;

use opnterm_discovery::discovery::DiscoveredDevice;
use opnterm_discovery::inventory::Inventory;
use opnterm_discovery::watch::*;

fn v4(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

fn dev(ip: &str, mac: &str, ports: &[u16]) -> DiscoveredDevice {
    DiscoveredDevice {
        addr: Some(v4(ip)),
        mac: Some(mac.to_string()),
        open_ports: ports.to_vec(),
        vendor: Some("Espressif".into()),
        ..Default::default()
    }
}

const PORTS: &[u16] = &[22, 80, 443];

/// A network being watched: the inventory and the watch state.
struct Net {
    inv: Inventory,
    settings: WatchSettings,
    state: WatchState,
    now: i64,
}

impl Net {
    fn new() -> Net {
        Net {
            inv: Inventory::default(),
            settings: WatchSettings {
                on: true,
                ..Default::default()
            },
            state: WatchState::default(),
            now: 1_000,
        }
    }

    /// A sweep that found `devices`; the alerts.
    fn sweep(&mut self, kind: SweepKind, devices: &[DiscoveredDevice]) -> Vec<WatchEvent> {
        self.now += 600_000;
        let probed: &[u16] = if kind == SweepKind::Full { PORTS } else { &[] };
        let report = self.inv.apply_scan(devices, |_| true, probed, self.now);
        self.state.apply(
            &mut self.settings,
            kind,
            devices,
            &report,
            &self.inv,
            true,
            self.now,
        )
    }

    fn key_of(&self, ip: &str) -> String {
        self.inv
            .iter()
            .find(|(_, d)| d.ip() == Some(v4(ip)))
            .map(|(k, _)| k.clone())
            .unwrap()
    }
}

#[test]
fn the_first_scan_is_the_starting_point_then_a_new_device_alerts() {
    let mut n = Net::new();
    let a = dev("192.168.1.10", "a4:83:e7:00:00:01", &[22]);
    assert!(
        n.sweep(SweepKind::Full, std::slice::from_ref(&a))
            .is_empty()
    );
    let b = dev("192.168.1.57", "a4:83:e7:00:00:02", &[]);
    let alerts = n.sweep(SweepKind::Light, &[a.clone(), b]);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].kind, EventKind::New);
    assert_eq!(
        alerts[0].text(),
        "New device: 192.168.1.57 \u{b7} Espressif (unknown)"
    );
    assert_eq!(alerts[0].notification("Home").0, "New device on Home");
    assert_eq!(n.state.open_alerts().count(), 1);
}

#[test]
fn a_known_device_goes_offline_after_two_missed_sweeps_and_comes_back() {
    let mut n = Net::new();
    let nas = DiscoveredDevice {
        name: Some("NAS".into()),
        ..dev("192.168.1.20", "a4:83:e7:00:00:03", &[])
    };
    let other = dev("192.168.1.30", "a4:83:e7:00:00:04", &[]);
    n.sweep(SweepKind::Light, &[nas.clone(), other.clone()]);
    let key = n.key_of("192.168.1.20");
    let mut settings = n.settings.clone();
    n.state.mark_known(&mut settings, &key);
    n.settings = settings;

    // One miss: nothing (a sleeping device).
    assert!(
        n.sweep(SweepKind::Light, std::slice::from_ref(&other))
            .is_empty()
    );
    // Two: offline.
    let alerts = n.sweep(SweepKind::Light, std::slice::from_ref(&other));
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].text(), "NAS went offline");
    // Three: told once only.
    assert!(
        n.sweep(SweepKind::Light, std::slice::from_ref(&other))
            .is_empty()
    );
    // Back: in the timeline, no alert.
    assert!(n.sweep(SweepKind::Light, &[nas, other]).is_empty());
    let last = n.state.events.last().unwrap();
    assert_eq!(last.kind, EventKind::Back);
    assert_eq!(last.text(), "NAS is back online");
}

#[test]
fn an_unknown_device_going_offline_is_only_in_the_timeline() {
    let mut n = Net::new();
    let phone = dev("192.168.1.40", "a4:83:e7:00:00:05", &[]);
    let other = dev("192.168.1.30", "a4:83:e7:00:00:04", &[]);
    n.sweep(SweepKind::Light, &[phone, other.clone()]);
    n.sweep(SweepKind::Light, std::slice::from_ref(&other));
    assert!(
        n.sweep(SweepKind::Light, std::slice::from_ref(&other))
            .is_empty()
    );
    let e = n.state.events.last().unwrap();
    assert_eq!(e.kind, EventKind::Offline);
    assert!(!e.alert);
}

#[test]
fn an_unreliable_sweep_counts_no_misses() {
    let mut n = Net::new();
    let a = dev("192.168.1.10", "a4:83:e7:00:00:01", &[]);
    n.sweep(SweepKind::Light, std::slice::from_ref(&a));
    for _ in 0..3 {
        n.now += 600_000;
        let report = n.inv.apply_scan(&[], |_| true, &[], n.now);
        n.state.apply(
            &mut n.settings,
            SweepKind::Light,
            &[],
            &report,
            &n.inv,
            false,
            n.now,
        );
    }
    assert!(n.state.misses.is_empty());
    assert!(n.state.events.is_empty());
}

#[test]
fn ports_opened_alert_on_a_full_scan_and_light_sweeps_keep_ports() {
    let mut n = Net::new();
    let a = dev("192.168.1.10", "a4:83:e7:00:00:01", &[22]);
    n.sweep(SweepKind::Full, std::slice::from_ref(&a));
    // A light sweep tries no ports: nothing closed.
    let light = dev("192.168.1.10", "a4:83:e7:00:00:01", &[]);
    assert!(n.sweep(SweepKind::Light, &[light]).is_empty());
    let opened = dev("192.168.1.10", "a4:83:e7:00:00:01", &[22, 80, 443]);
    let alerts = n.sweep(SweepKind::Full, &[opened]);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].text(), "192.168.1.10 opened ports 80 and 443");
}

#[test]
fn trusted_only_alerts_for_every_unknown_device_once() {
    let mut n = Net::new();
    let a = dev("192.168.1.10", "a4:83:e7:00:00:01", &[]);
    let b = dev("192.168.1.11", "a4:83:e7:00:00:02", &[]);
    n.sweep(SweepKind::Light, &[a.clone(), b.clone()]);
    n.settings.trusted_only = true;
    let ka = n.key_of("192.168.1.10");
    let mut s = n.settings.clone();
    n.state.mark_known(&mut s, &ka);
    n.settings = s;
    let alerts = n.sweep(SweepKind::Light, &[a.clone(), b.clone()]);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].kind, EventKind::Unknown);
    assert_eq!(alerts[0].ip, Some(v4("192.168.1.11")));
    // Told once while it stays.
    assert!(n.sweep(SweepKind::Light, &[a, b]).is_empty());
    // Marking it known dismisses the alert.
    let kb = n.key_of("192.168.1.11");
    let mut s = n.settings.clone();
    n.state.mark_known(&mut s, &kb);
    n.settings = s;
    assert_eq!(n.state.open_alerts().count(), 0);
}

#[test]
fn what_runs_when() {
    let s = WatchSettings {
        on: true,
        ..Default::default()
    };
    let mut st = WatchState::default();
    assert_eq!(st.due(&s, 100_000_000), Some(SweepKind::Full));
    st.last_full = 100_000_000;
    st.last_sweep = 100_000_000;
    assert_eq!(st.due(&s, 100_000_000 + 60_000), None);
    assert_eq!(st.due(&s, 100_000_000 + 600_000), Some(SweepKind::Light));
    assert_eq!(
        st.due(&s, 100_000_000 + 6 * 3_600_000),
        Some(SweepKind::Full)
    );
    let off = WatchSettings::default();
    assert_eq!(st.due(&off, i64::MAX / 2), None);
    let never_full = WatchSettings {
        on: true,
        full_hours: 0,
        ..Default::default()
    };
    assert_eq!(
        st.due(&never_full, 100_000_000 + 600_000),
        Some(SweepKind::Light)
    );
}

#[test]
fn the_timeline_is_capped_and_dismiss_works() {
    let mut st = WatchState::default();
    for i in 0..(MAX_EVENTS + 10) {
        st.events.push(WatchEvent {
            at: i as i64,
            key: format!("k{i}"),
            title: "x".into(),
            ip: None,
            vendor: None,
            kind: EventKind::New,
            alert: true,
            dismissed: false,
        });
    }
    let mut n = Net::new();
    n.state = st;
    let a = dev("192.168.1.10", "a4:83:e7:00:00:01", &[]);
    n.sweep(SweepKind::Light, std::slice::from_ref(&a));
    n.sweep(
        SweepKind::Light,
        &[a, dev("192.168.1.11", "a4:83:e7:00:00:02", &[])],
    );
    assert_eq!(n.state.events.len(), MAX_EVENTS);
    let last = n.state.events.last().unwrap().clone();
    n.state.dismiss(&last.key, last.at);
    assert!(!n.state.events.last().unwrap().open());
}

#[test]
fn events_round_trip_as_json() {
    let e = WatchEvent {
        at: 5,
        key: "mac:a4:83:e7:00:00:01".into(),
        title: "NAS".into(),
        ip: Some(v4("192.168.1.20")),
        vendor: None,
        kind: EventKind::PortsOpened { ports: vec![22] },
        alert: true,
        dismissed: false,
    };
    let text = serde_json::to_string(&e).unwrap();
    assert_eq!(serde_json::from_str::<WatchEvent>(&text).unwrap(), e);
    let s: WatchState = serde_json::from_str(r#"{"events":[{"at":1,"key":"k","title":"t","ip":null,"vendor":null,"kind":"from_the_future"}]}"#).unwrap_or_default();
    // An unknown kind from a newer version: the whole state reads as empty
    // rather than failing (the file is only a cache of sweeps).
    assert!(s.events.is_empty());
}
