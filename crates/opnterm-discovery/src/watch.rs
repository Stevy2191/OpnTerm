// SPDX-License-Identifier: GPL-3.0-or-later
//! Watching a remembered network (#30): what to run and when, and what a
//! finished sweep means for the user. Kept apart from the app so it can be
//! tested; the desktop app runs the sweeps and keeps this state on the
//! computer (never synced).
//!
//! - **Settings** ([`WatchSettings`]): on or off, the light sweep interval
//!   (ping, ARP and names, no ports), the full scan interval (with ports),
//!   "trusted devices only", notifications, and the devices marked known.
//! - **After a sweep** ([`WatchState::apply`]): the inventory's report
//!   ([`ScanReport`]) becomes events for the timeline, some of them alerts:
//!   - a **new device** alerts (not on the network's first scan, which is
//!     the starting point);
//!   - with **trusted devices only**, every device not marked known alerts,
//!     once while it stays;
//!   - a **known device that went offline** alerts after two missed sweeps
//!     in a row, so a phone that sleeps through one does not;
//!   - **ports opened** on a device alert (full scans only: light sweeps
//!     try no ports);
//!   - a new address, a new name, ports closed and "back online" go in the
//!     timeline only.
//! - **Marking a device known** stops its new and unknown device alerts;
//!   known devices are the ones whose going offline is worth telling.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::discovery::DiscoveredDevice;
use crate::inventory::{Change, DeviceStatus, Inventory, ScanReport};

/// The light sweep intervals offered, in minutes.
pub const SWEEP_MINUTES: [u32; 5] = [5, 10, 15, 30, 60];
/// The default light sweep interval.
pub const DEFAULT_SWEEP_MINUTES: u32 = 10;
/// The full scan intervals offered, in hours (0: never).
pub const FULL_HOURS: [u32; 5] = [0, 1, 6, 12, 24];
/// The default full scan interval.
pub const DEFAULT_FULL_HOURS: u32 = 6;
/// Missed sweeps in a row before a known device counts as offline.
pub const MISSES_FOR_OFFLINE: u32 = 2;
/// Events kept per network; the oldest go first.
pub const MAX_EVENTS: usize = 300;
/// Devices marked known per network, at most.
pub const MAX_KNOWN: usize = 4096;
/// The most addresses a watched network may have (a /20); larger ones are
/// too slow to sweep every few minutes.
pub const MAX_WATCH_ADDRESSES: usize = 4096;

/// How a network is watched. Stored on this computer only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchSettings {
    pub on: bool,
    pub sweep_minutes: u32,
    /// 0: never.
    pub full_hours: u32,
    pub trusted_only: bool,
    /// System notifications for this network's alerts (they show in the
    /// Dashboard either way).
    pub notify: bool,
    /// Device keys (the inventory's) marked known.
    pub known: BTreeSet<String>,
}

impl Default for WatchSettings {
    fn default() -> Self {
        WatchSettings {
            on: false,
            sweep_minutes: DEFAULT_SWEEP_MINUTES,
            full_hours: DEFAULT_FULL_HOURS,
            trusted_only: false,
            notify: true,
            known: BTreeSet::new(),
        }
    }
}

impl WatchSettings {
    /// Values from a file brought into range.
    pub fn clean(mut self) -> Self {
        if !SWEEP_MINUTES.contains(&self.sweep_minutes) {
            self.sweep_minutes = DEFAULT_SWEEP_MINUTES;
        }
        if !FULL_HOURS.contains(&self.full_hours) {
            self.full_hours = DEFAULT_FULL_HOURS;
        }
        while self.known.len() > MAX_KNOWN {
            let Some(k) = self.known.iter().next_back().cloned() else {
                break;
            };
            self.known.remove(&k);
        }
        self
    }

    pub fn sweep_ms(&self) -> i64 {
        i64::from(self.sweep_minutes) * 60_000
    }

    /// `None`: no full scans.
    pub fn full_ms(&self) -> Option<i64> {
        (self.full_hours > 0).then(|| i64::from(self.full_hours) * 3_600_000)
    }
}

/// What a sweep runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepKind {
    /// Ping, ARP and names.
    Light,
    /// With the port list.
    Full,
}

/// What happened to a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    New,
    /// Trusted devices only: a device not marked known is here.
    Unknown,
    Offline,
    Back,
    PortsOpened {
        ports: Vec<u16>,
    },
    PortsClosed {
        ports: Vec<u16>,
    },
    Address {
        from: Ipv4Addr,
    },
    Name {
        from: String,
    },
}

/// One line of a network's timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchEvent {
    /// Unix ms.
    pub at: i64,
    /// The device's key in the inventory.
    pub key: String,
    /// How it was shown then: the user's name, its name or its address.
    pub title: String,
    pub ip: Option<Ipv4Addr>,
    pub vendor: Option<String>,
    #[serde(flatten)]
    pub kind: EventKind,
    /// It alerts (Dashboard and notification).
    #[serde(default)]
    pub alert: bool,
    /// The user dismissed it (or marked the device known).
    #[serde(default)]
    pub dismissed: bool,
}

impl WatchEvent {
    /// An alert the user has not dealt with.
    pub fn open(&self) -> bool {
        self.alert && !self.dismissed
    }

    /// The line in the timeline and Dashboard: "New device: 192.168.1.57 ·
    /// Espressif (unknown)", "NAS went offline".
    pub fn text(&self) -> String {
        let who = self.who();
        match &self.kind {
            EventKind::New => format!("New device: {who}"),
            EventKind::Unknown => format!("Unknown device: {who}"),
            EventKind::Offline => format!("{} went offline", self.title),
            EventKind::Back => format!("{} is back online", self.title),
            EventKind::PortsOpened { ports } => {
                format!("{} opened {}", self.title, port_list(ports))
            }
            EventKind::PortsClosed { ports } => {
                format!("{} closed {}", self.title, port_list(ports))
            }
            EventKind::Address { from } => match self.ip {
                Some(ip) => format!("{} moved from {from} to {ip}", self.title),
                None => format!("{} moved from {from}", self.title),
            },
            EventKind::Name { from } => format!("{from} is now called {}", self.title),
        }
    }

    /// A system notification's title and body for network `network`.
    pub fn notification(&self, network: &str) -> (String, String) {
        let title = match &self.kind {
            EventKind::New => format!("New device on {network}"),
            EventKind::Unknown => format!("Unknown device on {network}"),
            EventKind::Offline => format!("Device offline on {network}"),
            EventKind::PortsOpened { .. } => format!("Ports opened on {network}"),
            _ => network.to_string(),
        };
        let body = match &self.kind {
            EventKind::New | EventKind::Unknown => self.who(),
            _ => self.text(),
        };
        (title, body)
    }

    /// "192.168.1.57 · Espressif (unknown)", or "NAS · 192.168.1.10 ·
    /// Synology" for a device with a name. "(unknown)": not marked known.
    fn who(&self) -> String {
        let ip = self.ip.map(|i| i.to_string());
        let mut parts: Vec<String> = Vec::new();
        if ip.as_deref() != Some(self.title.as_str()) {
            parts.push(self.title.clone());
        }
        parts.extend(ip);
        if let Some(v) = &self.vendor {
            parts.push(v.clone());
        }
        let mut out = parts.join(" \u{b7} ");
        if self.alert && matches!(self.kind, EventKind::New | EventKind::Unknown) {
            out.push_str(" (unknown)");
        }
        out
    }
}

/// "port 22" or "ports 22, 80 and 443".
fn port_list(ports: &[u16]) -> String {
    let p: Vec<String> = ports.iter().map(u16::to_string).collect();
    match p.as_slice() {
        [] => "no ports".into(),
        [one] => format!("port {one}"),
        [rest @ .., last] => format!("ports {} and {last}", rest.join(", ")),
    }
}

/// A watched network's running state: what the sweeps saw. Stored on this
/// computer only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchState {
    /// Unix ms of the last light sweep and full scan.
    pub last_sweep: i64,
    pub last_full: i64,
    /// Sweeps in a row each device was missing from.
    pub misses: BTreeMap<String, u32>,
    /// Devices told about as offline, until they are back.
    pub offline: BTreeSet<String>,
    /// Trusted devices only: unknown devices already told about, while
    /// they stay.
    pub told_unknown: BTreeSet<String>,
    /// Oldest first.
    pub events: Vec<WatchEvent>,
}

impl WatchState {
    /// What to run at `now`, if anything is due.
    pub fn due(&self, s: &WatchSettings, now: i64) -> Option<SweepKind> {
        if !s.on {
            return None;
        }
        if let Some(full) = s.full_ms()
            && now - self.last_full >= full
        {
            return Some(SweepKind::Full);
        }
        (now - self.last_sweep >= s.sweep_ms()).then_some(SweepKind::Light)
    }

    /// The user's open alerts, newest first.
    pub fn open_alerts(&self) -> impl Iterator<Item = &WatchEvent> {
        self.events.iter().rev().filter(|e| e.open())
    }

    /// Dismisses the alert at `at` for `key`.
    pub fn dismiss(&mut self, key: &str, at: i64) {
        for e in &mut self.events {
            if e.key == key && e.at == at {
                e.dismissed = true;
            }
        }
    }

    /// Marks a device known: its open alerts are dismissed.
    pub fn mark_known(&mut self, s: &mut WatchSettings, key: &str) {
        if s.known.len() < MAX_KNOWN {
            s.known.insert(key.to_string());
        }
        self.told_unknown.remove(key);
        for e in &mut self.events {
            if e.key == key && matches!(e.kind, EventKind::New | EventKind::Unknown) {
                e.dismissed = true;
            }
        }
    }

    /// Records a finished sweep of `kind`: `devices` were found (in the
    /// report's order) and `report` is what the inventory made of them
    /// (`inventory` after the scan). `reliable` is false when the sweep
    /// could not see devices that answer only ping (no ping here): then
    /// nothing counts as missing. Returns the new alerts, to notify.
    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        &mut self,
        s: &mut WatchSettings,
        kind: SweepKind,
        devices: &[DiscoveredDevice],
        report: &ScanReport,
        inventory: &Inventory,
        reliable: bool,
        now: i64,
    ) -> Vec<WatchEvent> {
        self.last_sweep = now;
        if kind == SweepKind::Full {
            self.last_full = now;
        }
        // Records that moved to a better key keep what was said of them.
        for (from, to) in &report.moved {
            if s.known.remove(from) {
                s.known.insert(to.clone());
            }
            if let Some(m) = self.misses.remove(from) {
                self.misses.insert(to.clone(), m);
            }
            for set in [&mut self.offline, &mut self.told_unknown] {
                if set.remove(from) {
                    set.insert(to.clone());
                }
            }
        }
        let first = report.summary.first_scan;
        let mut out: Vec<WatchEvent> = Vec::new();
        let event = |key: &str, kind: EventKind, alert: bool| {
            let rec = inventory.get(key);
            WatchEvent {
                at: now,
                key: key.to_string(),
                title: rec.map(|r| r.title()).unwrap_or_else(|| key.to_string()),
                ip: rec.and_then(|r| r.ip()),
                vendor: rec.and_then(|r| r.vendor.clone()),
                kind,
                alert,
                dismissed: false,
            }
        };
        for ((_, status), key) in devices.iter().zip(&report.statuses).zip(&report.write) {
            self.misses.remove(key);
            if self.offline.remove(key) {
                out.push(event(key, EventKind::Back, false));
            }
            let known = s.known.contains(key);
            match status {
                DeviceStatus::New if !first => {
                    out.push(event(key, EventKind::New, !known));
                    if s.trusted_only && !known {
                        self.told_unknown.insert(key.clone());
                    }
                }
                DeviceStatus::New => {}
                DeviceStatus::Changed(changes) => {
                    for c in changes {
                        let (k, alert) = match c {
                            Change::PortsOpened(p) => {
                                (EventKind::PortsOpened { ports: p.clone() }, true)
                            }
                            Change::PortsClosed(p) => {
                                (EventKind::PortsClosed { ports: p.clone() }, false)
                            }
                            Change::Ip(from) => (EventKind::Address { from: *from }, false),
                            Change::Name(from) => (EventKind::Name { from: from.clone() }, false),
                        };
                        out.push(event(key, k, alert));
                    }
                }
                DeviceStatus::Known => {}
            }
            if s.trusted_only
                && !known
                && !self.told_unknown.contains(key)
                && !matches!(status, DeviceStatus::New)
            {
                self.told_unknown.insert(key.clone());
                out.push(event(key, EventKind::Unknown, true));
            }
        }
        if reliable {
            for g in &report.gone {
                let m = self.misses.entry(g.key.clone()).or_insert(0);
                *m = m.saturating_add(1);
                self.told_unknown.remove(&g.key);
                if *m == MISSES_FOR_OFFLINE && !self.offline.contains(&g.key) {
                    self.offline.insert(g.key.clone());
                    out.push(event(&g.key, EventKind::Offline, s.known.contains(&g.key)));
                }
            }
        }
        // Devices no longer remembered need no counting.
        self.misses.retain(|k, _| inventory.get(k).is_some());
        self.offline.retain(|k| inventory.get(k).is_some());
        self.events.extend(out.iter().cloned());
        if self.events.len() > MAX_EVENTS {
            let extra = self.events.len() - MAX_EVENTS;
            self.events.drain(..extra);
        }
        out.retain(|e| e.alert);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_lists_read_well() {
        assert_eq!(port_list(&[22]), "port 22");
        assert_eq!(port_list(&[22, 80, 443]), "ports 22, 80 and 443");
    }

    #[test]
    fn settings_are_cleaned() {
        let s = WatchSettings {
            sweep_minutes: 7,
            full_hours: 3,
            ..Default::default()
        }
        .clean();
        assert_eq!(s.sweep_minutes, DEFAULT_SWEEP_MINUTES);
        assert_eq!(s.full_hours, DEFAULT_FULL_HOURS);
    }
}
