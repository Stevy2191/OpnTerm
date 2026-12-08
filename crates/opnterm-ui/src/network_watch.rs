// SPDX-License-Identifier: GPL-3.0-or-later
//! Watching remembered networks (#30): while OpnTerm is open and this
//! computer is on a watched network (recognised by its subnet and its
//! router's MAC), a light sweep runs every few minutes (ping, ARP and
//! names) and a full scan with ports less often. What changed goes in the
//! network's timeline; alerts show in the Dashboard's "Needs attention"
//! and, through the app, as system notifications ([`WatchAlerts`]).
//!
//! It never sweeps a network that is not watched or that this computer is
//! not on, skips a run while a scan from the Discovery tab is going
//! ([`ManualScans`]), and stops by itself on another network. The settings
//! and the timeline are in `network-watch.json`
//! ([`opnterm_state::watch_file`]), on this computer only.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, Entity, EventEmitter, Global, Task};
use opnterm_core::discovery_store::{DiscoveryDb, NetworkRow};
use opnterm_discovery::discovery::{DiscoveredDevice, from_scan};
use opnterm_discovery::inventory::{SeenNetwork, network_label};
use opnterm_discovery::watch::{
    MAX_WATCH_ADDRESSES, SweepKind, WatchEvent, WatchSettings, WatchState,
};
use opnterm_scan::{DEFAULT_PORTS, Network, ScanEvent, ScanOptions, Targets, netinfo};
use opnterm_state::AppData;
use opnterm_state::watch_file::{Attached, WatchFile, watch_path};

use crate::offload::offload;
use crate::scan::{ScanHandle, ScannerHandle};

/// How often it checks whether a sweep is due.
const CHECK_EVERY: Duration = Duration::from_secs(60);
/// The first check after start (the network settles first).
const FIRST_CHECK: Duration = Duration::from_secs(20);
/// Ports a light sweep tries when ping is not available here, so devices
/// are still seen (SSH, web, SMB, Apple devices' lockdown port).
const NO_PING_PORTS: &[u16] = &[22, 80, 443, 445, 62078];

/// Alerts from a sweep, for the app to notify.
#[derive(Clone, Debug)]
pub struct WatchAlerts {
    /// The network's name, as shown.
    pub network: String,
    pub alerts: Vec<WatchEvent>,
    /// The network's "System notifications" setting.
    pub notify: bool,
}

/// Scans started from the Discovery tab, running now: the watch waits.
#[derive(Clone, Default)]
pub struct ManualScans(pub Rc<Cell<usize>>);

impl Global for ManualScans {}

impl ManualScans {
    /// Counts a manual scan until the guard is dropped.
    pub fn enter(cx: &mut App) -> ManualScanGuard {
        let c = cx.default_global::<ManualScans>().0.clone();
        c.set(c.get() + 1);
        ManualScanGuard(c)
    }

    fn running(cx: &App) -> bool {
        cx.try_global::<ManualScans>()
            .is_some_and(|m| m.0.get() > 0)
    }
}

/// Holds a manual scan's place in [`ManualScans`].
pub struct ManualScanGuard(Rc<Cell<usize>>);

impl Drop for ManualScanGuard {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

/// The installed watch, for the Dashboard and the Discovery tab.
#[derive(Clone)]
pub struct WatchHandle(pub Entity<NetworkWatch>);

impl Global for WatchHandle {}

/// An open alert, for the Dashboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenAlert {
    pub network: i64,
    pub network_name: String,
    pub event: WatchEvent,
}

struct Sweep {
    _handle: ScanHandle,
    network: NetworkRow,
    subnet: Network,
    kind: SweepKind,
    targets: HashSet<Ipv4Addr>,
    probed: Vec<u16>,
}

pub struct NetworkWatch {
    db_path: Option<PathBuf>,
    file_path: Option<PathBuf>,
    file: WatchFile,
    /// Network names by id, from the last read of the store.
    names: HashMap<i64, String>,
    /// The watched network this computer is on, at the last check.
    here: Option<i64>,
    checking: bool,
    sweep: Option<Sweep>,
    /// Ping was not available at the last sweep: light sweeps try a few
    /// ports instead.
    no_ping: bool,
    saving: Option<Task<()>>,
    save_again: bool,
    _ticker: Task<()>,
}

impl EventEmitter<WatchAlerts> for NetworkWatch {}

impl NetworkWatch {
    pub fn new(data: &Entity<AppData>, data_dir: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let db_path = data.read(cx).store().discovery_path();
        let file_path = data_dir.map(|d| watch_path(&d));
        let file = file_path
            .as_deref()
            .map(WatchFile::load)
            .unwrap_or_default();
        let ticker = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                if this.update(cx, |w, cx| w.check(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(CHECK_EVERY).await;
            }
        });
        NetworkWatch {
            db_path,
            file_path,
            file,
            names: HashMap::new(),
            here: None,
            checking: false,
            sweep: None,
            no_ping: false,
            saving: None,
            save_again: false,
            _ticker: ticker,
        }
    }

    // --- For the Discovery tab and the Dashboard ---------------------

    /// A network's watch settings.
    pub fn settings(&self, row: &NetworkRow) -> WatchSettings {
        self.file
            .get(row)
            .map(|e| e.settings.clone())
            .unwrap_or_default()
    }

    /// A network's timeline, newest first.
    pub fn timeline(&self, row: &NetworkRow) -> Vec<WatchEvent> {
        self.file
            .get(row)
            .map(|e| e.state.events.iter().rev().cloned().collect())
            .unwrap_or_default()
    }

    /// Changes a network's watch settings (the known devices stay as
    /// they are: [`Self::set_known`] changes those).
    pub fn set_settings(&mut self, row: &NetworkRow, s: WatchSettings, cx: &mut Context<Self>) {
        self.names.insert(row.id, network_label(row));
        let e = self.file.entry(row);
        let known = std::mem::take(&mut e.settings.known);
        e.settings = WatchSettings { known, ..s }.clean();
        if !e.settings.on {
            // Watching again later starts afresh.
            e.state = WatchState {
                events: std::mem::take(&mut e.state.events),
                ..WatchState::default()
            };
            if self.sweep.as_ref().is_some_and(|w| w.network.id == row.id) {
                self.sweep = None;
            }
        }
        self.save(cx);
        cx.notify();
        // A new watch sweeps soon rather than in a minute.
        self.check(cx);
    }

    /// Whether a device of the network is marked known.
    pub fn is_known(&self, network: i64, key: &str) -> bool {
        self.file
            .entries
            .iter()
            .any(|e| e.network == network && e.settings.known.contains(key))
    }

    /// Marks a device of `row` known, or not.
    pub fn set_known(&mut self, row: &NetworkRow, key: &str, known: bool, cx: &mut Context<Self>) {
        let e = self.file.entry(row);
        if known {
            e.state.mark_known(&mut e.settings, key);
        } else {
            e.settings.known.remove(key);
        }
        self.save(cx);
        cx.notify();
    }

    /// Marks known the device of an alert (from the Dashboard).
    pub fn mark_known(&mut self, network: i64, key: &str, cx: &mut Context<Self>) {
        if let Some(e) = self.file.entries.iter_mut().find(|e| e.network == network) {
            e.state.mark_known(&mut e.settings, key);
            self.save(cx);
            cx.notify();
        }
    }

    /// Dismisses an alert (from the Dashboard).
    pub fn dismiss(&mut self, network: i64, key: &str, at: i64, cx: &mut Context<Self>) {
        if let Some(e) = self.file.entries.iter_mut().find(|e| e.network == network) {
            e.state.dismiss(key, at);
            self.save(cx);
            cx.notify();
        }
    }

    /// Every open alert, newest first.
    pub fn open_alerts(&self) -> Vec<OpenAlert> {
        let mut out: Vec<OpenAlert> = self
            .file
            .entries
            .iter()
            .flat_map(|e| {
                let name = self
                    .names
                    .get(&e.network)
                    .cloned()
                    .unwrap_or_else(|| e.subnet.clone());
                e.state.open_alerts().map(move |ev| OpenAlert {
                    network: e.network,
                    network_name: name.clone(),
                    event: ev.clone(),
                })
            })
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.event.at));
        out
    }

    /// For the Discovery tab: "Watching: last sweep at 10:40", or why the
    /// network is not being swept now.
    pub fn status(&self, row: &NetworkRow) -> Option<String> {
        let e = self.file.get(row).filter(|e| e.settings.on)?;
        if self.sweep.as_ref().is_some_and(|s| s.network.id == row.id) {
            return Some("Watching: sweeping now\u{2026}".into());
        }
        if self.here != Some(row.id) {
            return Some("Watching while this computer is on this network".into());
        }
        if e.state.last_sweep == 0 {
            return Some("Watching: the first sweep runs shortly".into());
        }
        let at = chrono::DateTime::from_timestamp_millis(e.state.last_sweep)
            .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        Some(format!("Watching: last sweep at {at}"))
    }

    // --- Running ------------------------------------------------------

    /// Starts a sweep when one is due on the watched network this
    /// computer is on.
    fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking || self.sweep.is_some() || !self.file.any_on() {
            return;
        }
        if ManualScans::running(cx) {
            return;
        }
        let Some(db_path) = self.db_path.clone() else {
            return;
        };
        self.checking = true;
        let rx = offload(cx, move || {
            let db = DiscoveryDb::open(&db_path).map_err(|e| e.to_string())?;
            let rows = db.networks().map_err(|e| e.to_string())?;
            // Runs system tools: the routes, the neighbour table, Wi-Fi.
            let attached: Vec<(Attached, Network)> = netinfo::attached()
                .into_iter()
                .map(|id| {
                    (
                        Attached {
                            subnet: id.subnet.to_string(),
                            gateway_mac: id.gateway_mac.map(|m| m.to_string()),
                            wifi: id.wifi.clone(),
                        },
                        id.subnet,
                    )
                })
                .collect();
            Ok::<_, String>((rows, attached))
        });
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err("stopped".into()));
            let _ = this.update(cx, |w, cx| {
                w.checking = false;
                if let Ok((rows, attached)) = r {
                    w.checked(rows, attached, cx);
                }
            });
        })
        .detach();
    }

    fn checked(
        &mut self,
        rows: Vec<NetworkRow>,
        attached: Vec<(Attached, Network)>,
        cx: &mut Context<Self>,
    ) {
        self.names = rows.iter().map(|r| (r.id, network_label(r))).collect();
        if self.file.prune(&rows) {
            self.save(cx);
        }
        let plain: Vec<Attached> = attached.iter().map(|(a, _)| a.clone()).collect();
        let here = opnterm_state::watch_file::watched_here(&rows, &self.file, &plain);
        let before = self.here;
        self.here = here.as_ref().map(|(r, _)| r.id);
        if before != self.here {
            cx.notify();
        }
        let Some((row, id)) = here else {
            return;
        };
        let Some(subnet) = attached.iter().find(|(a, _)| *a == id).map(|(_, n)| *n) else {
            return;
        };
        let Some(e) = self.file.get(row) else {
            return;
        };
        let now = now_ms();
        let Some(kind) = e.state.due(&e.settings, now) else {
            return;
        };
        if ManualScans::running(cx) {
            return;
        }
        self.start(row.clone(), subnet, kind, cx);
    }

    fn start(
        &mut self,
        network: NetworkRow,
        subnet: Network,
        kind: SweepKind,
        cx: &mut Context<Self>,
    ) {
        let Some(scanner) = cx.try_global::<ScannerHandle>().cloned() else {
            return;
        };
        let Ok(addrs) = Targets::parse(&subnet.to_string()).and_then(|t| t.addresses()) else {
            return;
        };
        if addrs.is_empty() || addrs.len() > MAX_WATCH_ADDRESSES {
            return;
        }
        let ports: Vec<u16> = match kind {
            SweepKind::Full => DEFAULT_PORTS.to_vec(),
            SweepKind::Light if self.no_ping => NO_PING_PORTS.to_vec(),
            SweepKind::Light => Vec::new(),
        };
        let probed = if kind == SweepKind::Full {
            ports.clone()
        } else {
            Vec::new()
        };
        let opts = ScanOptions {
            ports,
            // Gentler than a scan the user is watching.
            concurrency: 64,
            ..ScanOptions::default()
        };
        let targets: HashSet<Ipv4Addr> = addrs.iter().copied().collect();
        let id = network.id;
        let this = cx.weak_entity();
        let handle = scanner.0.start(
            addrs,
            opts,
            cx,
            Box::new(move |ev, cx| {
                if let ScanEvent::Finished {
                    devices,
                    ping_available,
                    ..
                } = ev
                {
                    let _ = this.update(cx, |w: &mut NetworkWatch, cx| {
                        w.finished(id, devices, ping_available, cx)
                    });
                }
            }),
        );
        self.sweep = Some(Sweep {
            _handle: handle,
            network,
            subnet,
            kind,
            targets,
            probed,
        });
        cx.notify();
    }

    fn finished(
        &mut self,
        network: i64,
        devices: Vec<opnterm_scan::Device>,
        ping_available: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(sweep) = self.sweep.take().filter(|s| s.network.id == network) else {
            return;
        };
        cx.notify();
        self.no_ping = !ping_available;
        let (Some(db_path), now) = (self.db_path.clone(), now_ms()) else {
            return;
        };
        let found: Vec<DiscoveredDevice> = devices
            .into_iter()
            .map(|d| {
                let mut d = from_scan(d, now, &sweep.probed);
                d.refresh_guess();
                d
            })
            .collect();
        let Sweep {
            network: row,
            subnet,
            kind,
            targets,
            probed,
            ..
        } = sweep;
        let sweep_found = found.clone();
        let rx = offload(cx, move || {
            // Still on that network (with the same router)?
            let id = netinfo::current(subnet).ok_or("left the network")?;
            let subnet_text = id.subnet.to_string();
            let mac = id.gateway_mac.map(|m| m.to_string());
            let seen = SeenNetwork {
                subnet: &subnet_text,
                gateway_mac: mac.as_deref(),
                wifi: id.wifi.as_deref(),
            };
            let db = DiscoveryDb::open(&db_path).map_err(|e| e.to_string())?;
            opnterm_state::inventory::remember_scan(
                &db,
                &seen,
                &found,
                |ip| targets.contains(&ip),
                &probed,
                now,
            )
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "could not tell the network apart".to_string())
        });
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err("stopped".into()));
            let _ = this.update(cx, |w, cx| {
                let Ok(rem) = r else {
                    return;
                };
                // Another network now: nothing is told.
                if rem.network.id != row.id {
                    return;
                }
                let name = network_label(&rem.network);
                w.names.insert(row.id, name.clone());
                let e = w.file.entry(&rem.network);
                if !e.settings.on {
                    return;
                }
                let alerts = e.state.apply(
                    &mut e.settings,
                    kind,
                    &sweep_found,
                    &rem.report,
                    &rem.inventory,
                    ping_available,
                    now,
                );
                let notify = e.settings.notify;
                w.save(cx);
                cx.notify();
                if !alerts.is_empty() {
                    cx.emit(WatchAlerts {
                        network: name,
                        alerts,
                        notify,
                    });
                }
            });
        })
        .detach();
    }

    /// Writes the file off the UI thread, one write at a time.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.file_path.clone() else {
            return;
        };
        if self.saving.is_some() {
            self.save_again = true;
            return;
        }
        let file = self.file.clone();
        let rx = offload(cx, move || file.save(&path));
        self.saving = Some(cx.spawn(async move |this, cx| {
            let _ = rx.recv().await;
            let _ = this.update(cx, |w, cx| {
                w.saving = None;
                if std::mem::take(&mut w.save_again) {
                    w.save(cx);
                }
            });
        }));
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
