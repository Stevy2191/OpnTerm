// SPDX-License-Identifier: GPL-3.0-or-later
//! The Discovery tab, as the app's: the server scans its own network (a
//! browser cannot), keeps an inventory of what it found, and this tab
//! shows it with the app's table, details and actions.
//!
//! - Opened with **Scan network…** in a workspace's or folder's menu, a
//!   page tab like a host's Metrics; Add as host puts hosts there first.
//! - The scan bar: one box for the network (the server's networks and the
//!   remembered ones, or anything typed), **Scan**, **Options** (what to
//!   look for, SNMP) and a status line. Nothing else to fill in.
//! - Under it: a square for each address scanned, a chip for each type
//!   found (a click lists only that type), and the table: type, name,
//!   system, maker, address, what it offers and more; sorted by any
//!   column, filtered, grouped by subnet. A device that is already one of
//!   the person's hosts (in any workspace) shows that host's name: matched
//!   here, since the server cannot read the vault.
//! - The details: everything known, the history, and the person's own
//!   name, type and notes; Add as host, Connect, Open in browser, Copy,
//!   Wake (sent by the server) and Forget.
//! - The inventory: the remembered networks, renamed and forgotten here;
//!   Export (CSV or JSON, made in the tab); scheduled scans when an admin
//!   turned them on.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_web_core::core::model::Protocol;
use opnterm_web_core::discovery::{
    self as disc, BRIDGE_NOTE, Column, ConnectKind, DiscoveryPrefs, Item, Network, NetworkMode,
    PortPreset, ScanInfo, ScanRequest, ScanState, Schedule, ScheduleRequest, Square, Status,
    Switch, Topology, browser_urls, can_wake, known_hosts,
};
use opnterm_web_core::edit::Change;
use opnterm_web_core::editing::folder_paths;
use opnterm_web_core::metrics::age_text;
use opnterm_web_core::server::discovery as api;
use opnterm_web_core::session::Net;
use opnterm_web_core::transfer::save_bytes;
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::rc::Rc;
use wasm_bindgen::JsCast;

use crate::app::{Ctx, Pane};
use crate::modal::{Ask, Dialog, Parts, ask_then, modal, segments};
use crate::server_page::net_when_free;
use crate::terminal::Place;

/// The columns shown and their order, in this browser's storage.
const COLUMNS_KEY: &str = "opnterm.discovery-columns";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten())
}

fn stored_columns() -> DiscoveryPrefs {
    let text = storage().and_then(|s| s.get_item(COLUMNS_KEY).ok().flatten());
    disc::columns_from_text(text.as_deref())
}

/// How often a running scan is asked for news.
const FOLLOW_MS: u32 = 700;

/// Where Add as host puts new hosts first: the workspace or folder whose
/// menu opened the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dest {
    pub(crate) ws: WorkspaceId,
    pub(crate) folder: Option<FolderId>,
}

/// What the table shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// The last scan's results.
    Scan,
    /// A remembered network.
    Network(i64),
}

/// A device on its way to the vault, and the session to open after.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Adding {
    item: Item,
    connect: Option<ConnectKind>,
}

/// The tab's state, kept while it is closed or another tab shows.
#[derive(Clone, Copy)]
pub(crate) struct Disc {
    /// The tab is open.
    pub(crate) open: RwSignal<Option<Dest>>,
    /// What this account may do here (`None` before the first answer).
    pub(crate) status: RwSignal<Option<Result<Status, String>>>,
    networks: RwSignal<Vec<Network>>,
    shown: RwSignal<Shown>,
    items: RwSignal<Vec<Item>>,
    scan: RwSignal<Option<ScanInfo>>,
    /// Moves when a scan starts or the page locks, so an older follow
    /// loop stops.
    ticket: StoredValue<u32>,
    /// The end of the last scan, or a note about it.
    lines: RwSignal<Vec<String>>,
    targets: RwSignal<String>,
    ports: RwSignal<String>,
    /// "My own ports" is chosen (otherwise the server looks for everything
    /// useful).
    own_ports: RwSignal<bool>,
    /// "Ask routers, switches and printers (SNMP)" is ticked.
    snmp_on: RwSignal<bool>,
    /// The SNMP community: kept in this tab only, cleared when the vault
    /// locks.
    snmp: RwSignal<String>,
    /// Options are open.
    options: RwSignal<bool>,
    /// The Export menu is open.
    export_open: RwSignal<bool>,
    /// The list of columns is open.
    columns_open: RwSignal<bool>,
    /// The columns shown and their order, kept in this browser.
    prefs: RwSignal<DiscoveryPrefs>,
    /// Asking for the community to ask the router with.
    ask_open: RwSignal<bool>,
    /// The list of networks under the network box is open.
    nets_open: RwSignal<bool>,
    /// The entry of that list the arrow keys are on.
    nets_active: RwSignal<Option<usize>>,
    /// The type chip chosen (`None`: all).
    kind: RwSignal<Option<disc::DeviceKind>>,
    /// The addresses of the last scan that were checked, as ranges.
    checked_ranges: RwSignal<String>,
    /// What the map draws: the targets of the last full scan.
    map_targets: RwSignal<String>,
    /// The address "Check all ports" is running on.
    all_ports: RwSignal<Option<String>>,
    filter: RwSignal<String>,
    sort: RwSignal<(Column, bool)>,
    /// The selected device's address.
    selected: RwSignal<Option<String>>,
    pub(crate) error: RwSignal<Option<String>>,
    busy: RwSignal<bool>,
    schedules: RwSignal<Option<Vec<Schedule>>>,
    every: RwSignal<String>,
    pub(crate) adding: RwSignal<Option<Adding>>,
    /// `devices` (the table) or `map` (the switches).
    view: RwSignal<String>,
    /// The managed switches (`None` before the first answer).
    pub(crate) switches: RwSignal<Option<Vec<Switch>>>,
    pub(crate) topology: RwSignal<Option<Result<Topology, String>>>,
    /// The switch Add switch… or Edit… opened (`Some(None)`: a new one).
    pub(crate) editing: RwSignal<Option<Option<Switch>>>,
    /// Switches being polled now.
    pub(crate) polling: RwSignal<Vec<uuid::Uuid>>,
    /// The devices ticked in the table (by address), for "Add N hosts".
    checked: RwSignal<Vec<String>>,
    /// Where "Add N hosts" puts them: a workspace or folder (`places`).
    into: RwSignal<String>,
}

impl Disc {
    pub(crate) fn new() -> Disc {
        Disc {
            open: RwSignal::new(None),
            status: RwSignal::new(None),
            networks: RwSignal::new(Vec::new()),
            shown: RwSignal::new(Shown::Scan),
            items: RwSignal::new(Vec::new()),
            scan: RwSignal::new(None),
            ticket: StoredValue::new(0),
            lines: RwSignal::new(Vec::new()),
            targets: RwSignal::new(String::new()),
            ports: RwSignal::new(String::new()),
            own_ports: RwSignal::new(false),
            snmp_on: RwSignal::new(false),
            snmp: RwSignal::new(String::new()),
            options: RwSignal::new(false),
            export_open: RwSignal::new(false),
            columns_open: RwSignal::new(false),
            prefs: RwSignal::new(stored_columns()),
            ask_open: RwSignal::new(false),
            nets_open: RwSignal::new(false),
            nets_active: RwSignal::new(None),
            kind: RwSignal::new(None),
            checked_ranges: RwSignal::new(String::new()),
            map_targets: RwSignal::new(String::new()),
            all_ports: RwSignal::new(None),
            filter: RwSignal::new(String::new()),
            sort: RwSignal::new((Column::Ip, false)),
            selected: RwSignal::new(None),
            error: RwSignal::new(None),
            busy: RwSignal::new(false),
            schedules: RwSignal::new(None),
            every: RwSignal::new("60".into()),
            adding: RwSignal::new(None),
            view: RwSignal::new("devices".into()),
            switches: RwSignal::new(None),
            topology: RwSignal::new(None),
            editing: RwSignal::new(None),
            polling: RwSignal::new(Vec::new()),
            checked: RwSignal::new(Vec::new()),
            into: RwSignal::new(String::new()),
        }
    }

    /// Locked or signed out: everything goes (the next account starts
    /// afresh).
    pub(crate) fn reset(self) {
        self.ticket.update_value(|t| *t = t.wrapping_add(1));
        self.open.set(None);
        self.status.set(None);
        self.networks.set(Vec::new());
        self.shown.set(Shown::Scan);
        self.items.set(Vec::new());
        self.scan.set(None);
        self.lines.set(Vec::new());
        self.targets.set(String::new());
        self.ports.set(String::new());
        self.own_ports.set(false);
        self.snmp_on.set(false);
        self.snmp.set(String::new());
        self.options.set(false);
        self.export_open.set(false);
        self.columns_open.set(false);
        self.ask_open.set(false);
        self.nets_open.set(false);
        self.nets_active.set(None);
        self.kind.set(None);
        self.checked_ranges.set(String::new());
        self.map_targets.set(String::new());
        self.all_ports.set(None);
        self.filter.set(String::new());
        self.selected.set(None);
        self.error.set(None);
        self.busy.set(false);
        self.schedules.set(None);
        self.adding.set(None);
        self.view.set("devices".into());
        self.switches.set(None);
        self.topology.set(None);
        self.editing.set(None);
        self.polling.set(Vec::new());
        self.checked.set(Vec::new());
        self.into.set(String::new());
    }

    /// This account may scan.
    pub(crate) fn allowed(self) -> bool {
        self.status.with(|s| matches!(s, Some(Ok(s)) if s.allowed))
    }
}

fn net(ctx: Ctx) -> Option<Net> {
    let shared = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared()))?;
    Some(Net {
        client: Rc::new(crate::app::client()),
        shared,
    })
}

/// Asks the server what this account may do, once the vault shows (the
/// sidebar's Scan network… needs it).
pub(crate) fn watch(ctx: Ctx) {
    Effect::new(move |_| {
        ctx.rev.track();
        if ctx.disc.status.with_untracked(Option::is_none) && net(ctx).is_some() {
            load_status(ctx);
        }
    });
}

fn load_status(ctx: Ctx) {
    let d = ctx.disc;
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        let r = api::status(&n).await;
        if let Ok(s) = &r
            && d.targets
                .try_get_untracked()
                .is_some_and(|t| t.trim().is_empty())
        {
            let _ = d.targets.try_set(disc::default_targets(s));
        }
        let ok = r.as_ref().is_ok_and(|s| s.allowed);
        let scheduled = r.as_ref().is_ok_and(|s| s.scheduled_scans);
        let _ = d.status.try_set(Some(r));
        if ok {
            load_networks(ctx);
            // For "Plugged into" in the details.
            crate::topology::load(ctx);
            if scheduled {
                load_schedules(ctx);
            }
        }
    });
}

fn load_networks(ctx: Ctx) {
    let d = ctx.disc;
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        match api::networks(&n).await {
            Ok(list) => {
                let _ = d.networks.try_set(list);
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

fn load_schedules(ctx: Ctx) {
    let d = ctx.disc;
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        match api::schedules(&n).await {
            Ok(list) => {
                let _ = d.schedules.try_set(Some(list));
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

/// Opens the Discovery tab; Add as host puts hosts in `folder` of `ws`
/// first.
pub(crate) fn open(ctx: Ctx, ws: WorkspaceId, folder: Option<FolderId>) {
    ctx.disc.open.set(Some(Dest { ws, folder }));
    ctx.menu.set(None);
    ctx.pane.set(Pane::Discovery);
    ctx.terms.show(None);
    if ctx.disc.status.get_untracked().is_none_or(|s| s.is_err()) {
        load_status(ctx);
    } else {
        load_networks(ctx);
    }
    crate::frame::leave_drawer(ctx);
}

/// Closes the tab; the Dashboard shows if it was shown.
pub(crate) fn close(ctx: Ctx) {
    ctx.disc.open.set(None);
    if ctx.pane.get_untracked() == Pane::Discovery {
        ctx.pane.set(Pane::Dashboard);
    }
}

fn show_network(ctx: Ctx, id: i64) {
    let d = ctx.disc;
    d.error.set(None);
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        match api::network(&n, id).await {
            Ok(nd) => {
                let items: Vec<Item> = nd.devices.into_iter().filter_map(Item::new).collect();
                // The device chosen before stays chosen when this network has it.
                let keep = d
                    .selected
                    .get_untracked()
                    .filter(|a| items.iter().any(|i| i.dev.ip().to_string() == *a));
                let _ = d.items.try_set(items);
                let _ = d.shown.try_set(Shown::Network(id));
                let _ = d.selected.try_set(keep);
                let _ = d.lines.try_set(Vec::new());
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

fn start_scan(ctx: Ctx) {
    let d = ctx.disc;
    if d.busy.get_untracked() || scanning(d) {
        return;
    }
    let targets = d.targets.get_untracked().trim().to_string();
    if targets.is_empty() {
        d.error
            .set(Some("Type a network, range or address to scan.".into()));
        return;
    }
    // Nothing chosen: the server looks for everything useful, in two steps.
    let ports = d
        .own_ports
        .get_untracked()
        .then(|| d.ports.get_untracked().trim().to_string());
    if ports.as_deref() == Some("") {
        d.error.set(Some(
            "Type the ports to try, or choose Everything useful.".into(),
        ));
        return;
    }
    let snmp = d.snmp_on.get_untracked().then(|| {
        let c = d.snmp.get_untracked().trim().to_string();
        if c.is_empty() {
            "public".to_string()
        } else {
            c
        }
    });
    let req = ScanRequest {
        targets: targets.clone(),
        ports,
        snmp_community: snmp,
    };
    d.error.set(None);
    // More than 1024 ports is an All ports scan: a few addresses only, and
    // asked about first. (The server enforces the limit too.)
    if let Some(list) = req
        .ports
        .as_deref()
        .and_then(|p| disc::parse_scan_ports(p).ok())
        .filter(|l| disc::is_all_ports(l))
        && let Ok(addrs) = disc::parse_targets(&targets)
    {
        if let Err(e) = disc::all_ports_limit(addrs.len(), &list) {
            d.error.set(Some(e));
            return;
        }
        let q = Ask::new(
            "Scan all ports?",
            &disc::all_ports_confirm_text(addrs.len(), disc::DEFAULT_PARALLEL),
            "Scan",
            false,
        );
        ask_then(q, move || begin_scan(ctx, req, None));
        return;
    }
    begin_scan(ctx, req, None);
}

/// "Check all ports" of one device: asks first, then scans that address
/// with ports 1 to 65535.
fn check_all_ports(ctx: Ctx, ip: String) {
    let d = ctx.disc;
    if d.busy.get_untracked() || scanning(d) {
        return;
    }
    let q = Ask::new(
        "Scan all ports?",
        &disc::all_ports_confirm_text(1, disc::DEFAULT_PARALLEL),
        "Scan",
        false,
    );
    let req = ScanRequest {
        targets: ip.clone(),
        ports: Some("1-65535".into()),
        snmp_community: None,
    };
    ask_then(q, move || begin_scan(ctx, req.clone(), Some(ip.clone())));
}

/// Starts the scan `req` on the server and follows it. `all_ports`: the
/// address of a "Check all ports", which adds to the list instead of
/// starting it afresh.
fn begin_scan(ctx: Ctx, req: ScanRequest, all_ports: Option<String>) {
    let d = ctx.disc;
    if d.busy.get_untracked() || scanning(d) {
        return;
    }
    let targets = req.targets.clone();
    d.busy.set(true);
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            let _ = d.busy.try_set(false);
            return;
        };
        let r = api::start(&n, &req).await;
        let _ = d.busy.try_set(false);
        match r {
            Ok(started) => {
                let _ = d
                    .lines
                    .try_set(disc::left_out_text(&started).into_iter().collect());
                if all_ports.is_none() {
                    let _ = d.options.try_set(false);
                    let _ = d.items.try_set(Vec::new());
                    let _ = d.selected.try_set(None);
                    let _ = d.kind.try_set(None);
                    let _ = d.map_targets.try_set(targets.clone());
                }
                // A "Check all ports" reports one address: the map keeps
                // what the full scan checked.
                if all_ports.is_none() {
                    let _ = d.checked_ranges.try_set(String::new());
                }
                let _ = d.all_ports.try_set(all_ports);
                let _ = d.ask_open.try_set(false);
                let _ = d.shown.try_set(Shown::Scan);
                let _ = d.scan.try_set(Some(ScanInfo {
                    id: started.id,
                    targets,
                    state: ScanState::Running,
                    started_ms: browser::unix_ms(),
                    ended_ms: None,
                    done: 0,
                    total: started.total,
                    found: 0,
                    scheduled: false,
                    email: None,
                    mine: true,
                    // Not known until the first events come: assume it, so
                    // the "server is not on this network" note does not
                    // flash up on a network the server is on.
                    attached: true,
                }));
                d.ticket.update_value(|t| *t = t.wrapping_add(1));
                follow(ctx, started.id, d.ticket.get_value());
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

/// Follows scan `id` to its end, adding devices as they come.
fn follow(ctx: Ctx, id: uuid::Uuid, ticket: u32) {
    let d = ctx.disc;
    leptos::task::spawn_local(async move {
        let mut after = 0;
        loop {
            if d.ticket.try_get_value() != Some(ticket) {
                return;
            }
            let Some(n) = net_when_free(ctx).await else {
                return;
            };
            match api::events(&n, id, after).await {
                Ok(ev) => {
                    if d.ticket.try_get_value() != Some(ticket) {
                        return;
                    }
                    after = ev.next;
                    if d.all_ports.get_untracked().is_none() {
                        let _ = d.checked_ranges.try_set(ev.checked);
                    }
                    let _ = d.items.try_update(|items| {
                        for dev in ev.devices {
                            disc::upsert(items, dev);
                        }
                    });
                    let over = ev.info.state != ScanState::Running;
                    let _ = d.scan.try_set(Some(ev.info));
                    if over {
                        if let Some(r) = ev.result {
                            let _ = d.items.try_update(|items| {
                                for dev in r.gone.clone() {
                                    disc::upsert(items, dev);
                                }
                            });
                            let _ = d.lines.try_update(|l| l.extend(disc::result_lines(&r)));
                        }
                        let _ = d.all_ports.try_set(None);
                        load_networks(ctx);
                        return;
                    }
                }
                Err(e) => {
                    let _ = d.error.try_set(Some(e));
                    return;
                }
            }
            browser::sleep_ms(FOLLOW_MS).await;
        }
    });
}

fn scanning(d: Disc) -> bool {
    d.scan
        .with_untracked(|s| s.as_ref().is_some_and(|s| s.state == ScanState::Running))
}

fn stop_scan(ctx: Ctx) {
    let d = ctx.disc;
    let Some(id) = d.scan.with_untracked(|s| s.as_ref().map(|s| s.id)) else {
        return;
    };
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        if let Err(e) = api::stop(&n, id).await {
            let _ = d.error.try_set(Some(e));
        }
    });
}

/// "Ask the router (SNMP)": asks for the community when there is none.
fn ask_router(ctx: Ctx) {
    let d = ctx.disc;
    if d.busy.get_untracked() || scanning(d) {
        return;
    }
    let community = d.snmp.get_untracked().trim().to_string();
    if community.is_empty() {
        if d.ask_open.get_untracked() {
            d.error.set(Some("Enter the SNMP community.".into()));
        }
        d.ask_open.set(true);
        return;
    }
    let Some(id) = d.scan.with_untracked(|s| s.as_ref().map(|s| s.id)) else {
        return;
    };
    d.error.set(None);
    d.busy.set(true);
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            let _ = d.busy.try_set(false);
            return;
        };
        let r = api::ask_snmp(&n, id, &community).await;
        let _ = d.busy.try_set(false);
        match r {
            Ok(()) => {
                let _ = d.ask_open.try_set(false);
                let _ = d.lines.try_set(Vec::new());
                let _ = d.scan.try_update(|s| {
                    if let Some(s) = s {
                        s.state = ScanState::Running;
                        s.ended_ms = None;
                    }
                });
                d.ticket.update_value(|t| *t = t.wrapping_add(1));
                follow(ctx, id, d.ticket.get_value());
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

/// Scrolls the table to a device's row, once the row is there.
fn show_row(addr: String) {
    leptos::task::spawn_local(async move {
        browser::sleep_ms(60).await;
        let sel = format!(".disc-row[data-addr=\"{addr}\"]");
        if let Some(el) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|doc| doc.query_selector(&sel).ok().flatten())
        {
            el.scroll_into_view();
        }
    });
}

/// The rows shown: indexes into the items, filtered and sorted.
fn rows(d: Disc) -> Vec<usize> {
    let (col, desc) = d.sort.get();
    let filter = d.filter.get();
    let kind = d.kind.get();
    d.items.with(|items| {
        let devs: Vec<_> = items.iter().map(|i| i.dev.clone()).collect();
        disc::view_rows(&devs, &filter, col, desc, kind)
    })
}

fn selected_item(d: Disc) -> Option<Item> {
    let addr = d.selected.get()?;
    d.items
        .with(|items| items.iter().find(|i| i.wire.addr == addr).cloned())
}

fn export(ctx: Ctx, json: bool) {
    let d = ctx.disc;
    let rows = untrack(|| rows(d));
    let text = d.items.with_untracked(|items| {
        let devs: Vec<_> = items.iter().map(|i| i.dev.clone()).collect();
        if json {
            disc::export_json(&devs, &rows)
        } else {
            disc::export_csv(&devs, &rows, &d.prefs.with_untracked(disc::menu_columns))
        }
    });
    let name = disc::export_name(if json { "json" } else { "csv" }, &browser::local_date());
    match save_bytes(&name, text.as_bytes()) {
        Ok(()) => ctx.note.set(Some(format!("Downloaded {name}"))),
        Err(e) => d.error.set(Some(e)),
    }
}

fn copy(ctx: Ctx, text: String, what: &'static str) {
    leptos::task::spawn_local(async move {
        match browser::copy(&text).await {
            Ok(()) => {
                let _ = ctx.note.try_set(Some(format!("{what} copied")));
            }
            Err(e) => {
                let _ = ctx.disc.error.try_set(Some(e));
            }
        }
    });
}

fn wake(ctx: Ctx, item: &Item) {
    let d = ctx.disc;
    let Some((network, key)) = item.place().map(|(n, k)| (n, k.to_string())) else {
        return;
    };
    let title = item.dev.title();
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        match api::wake(&n, network, &key).await {
            Ok(()) => {
                let _ = ctx
                    .note
                    .try_set(Some(format!("Wake-up packet sent to {title}")));
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

fn forget_device(ctx: Ctx, item: &Item) {
    let d = ctx.disc;
    let Some((network, key)) = item.place().map(|(n, k)| (n, k.to_string())) else {
        return;
    };
    let addr = item.wire.addr.clone();
    let q = Ask::new(
        &format!("Forget {}?", item.dev.title()),
        "The server forgets this device, its history, and your name, type and notes for it. \
         The next scan that finds it remembers it as new.",
        "Forget",
        true,
    );
    ask_then(q, move || {
        leptos::task::spawn_local(async move {
            let Some(n) = net_when_free(ctx).await else {
                return;
            };
            match api::forget_device(&n, network, &key).await {
                Ok(()) => {
                    let _ = d.items.try_update(|i| i.retain(|x| x.wire.addr != addr));
                    let _ = d.selected.try_set(None);
                    load_networks(ctx);
                }
                Err(e) => {
                    let _ = d.error.try_set(Some(e));
                }
            }
        });
    });
}

fn rename_network(ctx: Ctx, id: i64) {
    let d = ctx.disc;
    let old = d.networks.with_untracked(|n| {
        n.iter()
            .find(|n| n.id == id)
            .and_then(|n| n.name.clone())
            .unwrap_or_default()
    });
    let Some(name) = web_sys::window()
        .and_then(|w| {
            w.prompt_with_message_and_default("Name this network", &old)
                .ok()
        })
        .flatten()
    else {
        return;
    };
    let name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        match api::rename_network(&n, id, name).await {
            Ok(net) => {
                let _ = d.networks.try_update(|list| {
                    if let Some(x) = list.iter_mut().find(|x| x.id == net.id) {
                        *x = net;
                    }
                });
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

fn forget_network(ctx: Ctx, id: i64) {
    let d = ctx.disc;
    let label = d.networks.with_untracked(|n| {
        n.iter()
            .find(|n| n.id == id)
            .map(disc::network_label)
            .unwrap_or_default()
    });
    let q = Ask::new(
        &format!("Forget {label}?"),
        "The server forgets this network, its devices, their history, and your names, types \
         and notes for them.",
        "Forget",
        true,
    );
    ask_then(q, move || {
        leptos::task::spawn_local(async move {
            let Some(n) = net_when_free(ctx).await else {
                return;
            };
            match api::forget_network(&n, id).await {
                Ok(()) => {
                    let _ = d.items.try_set(Vec::new());
                    let _ = d.shown.try_set(Shown::Scan);
                    let _ = d.selected.try_set(None);
                    load_networks(ctx);
                }
                Err(e) => {
                    let _ = d.error.try_set(Some(e));
                }
            }
        });
    });
}

/// Connect: the saved host with this protocol at the device's address
/// (the first in the details' list), else Add as host first (then it
/// connects).
fn connect(ctx: Ctx, item: &Item, kind: ConnectKind) {
    let proto = kind.protocol();
    let found = ctx
        .with_vault(|v| {
            disc::known_hosts(v, &item.dev).into_iter().find(|k| {
                v.workspaces
                    .iter()
                    .filter(|w| w.id() == k.workspace)
                    .flat_map(|w| w.hosts.iter())
                    .any(|h| h.id == k.host && h.protocol == proto)
            })
        })
        .flatten()
        .map(|k| (k.workspace, k.host));
    match found {
        Some((ws, h)) => open_session(ctx, ws, h, kind),
        None => add(ctx, item.clone(), Some(kind)),
    }
}

fn open_session(ctx: Ctx, ws: WorkspaceId, h: HostId, kind: ConnectKind) {
    ctx.workspace.set(Some(ws));
    if kind == ConnectKind::Files {
        crate::files::open_files(ctx, ctx.terms, ws, h, Place::Here);
    } else {
        crate::terminal::open_host(ctx, ctx.terms, ws, h, Place::Here);
    }
}

fn add(ctx: Ctx, item: Item, connect: Option<ConnectKind>) {
    ctx.disc.adding.set(Some(Adding { item, connect }));
    ctx.open(Dialog::AddDevice);
}

fn save_device(ctx: Ctx, item: &Item, name: String, kind: String, notes: String) {
    let d = ctx.disc;
    let Some((network, key)) = item.place().map(|(n, k)| (n, k.to_string())) else {
        return;
    };
    let edit = disc::device_edit(&name, &kind, &notes);
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        match api::edit_device(&n, network, &key, &edit).await {
            Ok(dev) => {
                let _ = d.items.try_update(|items| disc::replace(items, dev));
                let _ = ctx.note.try_set(Some("Saved".into()));
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

// ----- The page -----

/// The Discovery tab's page.
#[component]
pub(crate) fn DiscoveryPage() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    let body = move || match d.status.get() {
        None => view! { <p class="muted">"Loading\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! {
            <p class="err">{e}</p>
            <div class="actions">
                <button type="button" class="secondary" on:click=move |_| load_status(ctx)>
                    "Try again"
                </button>
            </div>
        }
        .into_any(),
        Some(Ok(s)) if !s.allowed => view! {
            <section class="card disc-off">
                <p>{format!(
                    "Network discovery is not available: {}.",
                    s.why_not.clone().unwrap_or_else(|| "it is turned off".into())
                )}</p>
            </section>
        }
        .into_any(),
        Some(Ok(_)) if d.view.get() == "map" => view! { <crate::topology::MapView /> }.into_any(),
        Some(Ok(s)) => view! {
            <ScanBar status=s.clone() />
            <div class="disc-overview">
                <AddressMap />
                <Chips />
                <Inventory />
            </div>
            <div class="disc-main" class:open=move || d.selected.with(Option::is_some)>
                <section class="card disc-table-card">
                    <DeviceTable />
                </section>
                <Details />
            </div>
            {s.scheduled_scans.then(|| view! { <Schedules /> })}
        }
        .into_any(),
    };
    let views = move || {
        d.status
            .with(|s| matches!(s, Some(Ok(s)) if s.allowed))
            .then(|| {
                segments(
                    "View",
                    d.view,
                    || {
                        vec![
                            ("devices".into(), "Devices".into()),
                            ("map".into(), "Map".into()),
                        ]
                    },
                    &[],
                    None,
                    None,
                )
            })
    };
    view! {
        <div class="page-body discovery-page">
            <div class="disc-head">
                <h1>"Discovery"</h1>
                <span class="muted disc-sub">"Find devices on your networks"</span>
                <span class="grow"></span>
                <div class="disc-views">{views}</div>
            </div>
            <Show when=move || d.error.get().is_some()>
                <p class="banner err" role="alert">
                    {move || d.error.get()}
                    <button type="button" class="link" on:click=move |_| d.error.set(None)>"Dismiss"</button>
                </p>
            </Show>
            {body}
        </div>
    }
}

/// The network box, Scan and Stop, Options, and the status line.
#[component]
fn ScanBar(status: Status) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    let bridge = status.network == NetworkMode::Bridge;
    let interfaces = status.interfaces.clone();
    let max = status.max_addresses;
    let passive = match (status.listening, status.capture) {
        (true, true) => {
            Some("The server also listens for Bonjour announcements, ARP and DHCP between scans.")
        }
        (true, false) => Some("The server also listens for Bonjour announcements between scans."),
        _ => None,
    };
    let running = move || {
        d.scan
            .with(|s| s.as_ref().is_some_and(|s| s.state == ScanState::Running))
    };
    // The status line and the share done; the progress bar only while the
    // addresses are being looked at.
    let progress = move || {
        let info = d.scan.get()?;
        let checked = disc::checked_count(&d.checked_ranges.get());
        let checking_all = d.all_ports.get().is_some() && info.state == ScanState::Running;
        let text = if checking_all {
            "Checking all ports...".to_string()
        } else {
            d.items
                .with(|items| disc::status_line(&info, checked, items, browser::unix_ms()))
        };
        let bar = (info.state == ScanState::Running && !checking_all).then(|| {
            disc::progress_percent(&info)
                .max((checked * 100 / info.total.max(1) as usize).min(100) as u32)
        });
        Some((text, bar))
    };
    let away = move || {
        d.scan.get().and_then(|s| {
            if d.shown.get() != Shown::Scan || d.all_ports.get().is_some() {
                return None;
            }
            d.items.with(|items| disc::away_note(&s, items))
        })
    };
    let can_ask = move || {
        d.scan.with(|s| {
            s.as_ref().is_some_and(|s| {
                d.shown.get() == Shown::Scan
                    && d.items.with(|items| disc::can_ask_router(s, items))
                    && d.all_ports.get().is_none()
            })
        })
    };
    // The server's networks, then the remembered ones it is not on.
    let nets = Memo::new(move |_| {
        let mut out: Vec<(String, String)> = interfaces
            .iter()
            .filter(|i| i.allowed)
            .map(|i| (i.subnet.clone(), format!("{}, the server is on it", i.name)))
            .collect();
        let now = browser::unix_ms();
        for n in d.networks.get() {
            if out.iter().any(|(s, _)| *s == n.subnet) {
                continue;
            }
            let label = match &n.name {
                Some(name) => format!("{name}, scanned {}", age_text(now - n.last_seen_ms)),
                None => format!("scanned {}", age_text(now - n.last_seen_ms)),
            };
            out.push((n.subnet.clone(), label));
        }
        out
    });
    view! {
        <section class="disc-scan">
            <div class="disc-bar">
            <form class="disc-scan-form" on:submit=move |ev| {
                ev.prevent_default();
                start_scan(ctx);
            }>
                <div class="field disc-targets">
                    <input
                        id="disc-targets"
                        type="text"
                        role="combobox"
                        aria-controls="disc-nets"
                        aria-expanded=move || d.nets_open.get().to_string()
                        aria-activedescendant=move || {
                            d.nets_active
                                .get()
                                .filter(|_| d.nets_open.get())
                                .map(|i| format!("disc-net-{i}"))
                        }
                        placeholder="192.168.1.0/24, 10.0.0.5-20"
                        aria-label="Network"
                        title=format!("Type any network, range or address, then press Return. At most {max} addresses a scan.")
                        autocomplete="off"
                        prop:value=move || d.targets.get()
                        on:input=move |ev| {
                            d.targets.set(event_target_value(&ev));
                            d.nets_active.set(None);
                        }
                        on:focus=move |ev| {
                            // Select the text, so a click on an entry (or
                            // typing) replaces it.
                            if let Some(i) = ev
                                .target()
                                .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
                            {
                                i.select();
                            }
                            d.nets_open.set(true);
                        }
                        on:click=move |_| d.nets_open.set(true)
                        on:blur=move |_| d.nets_open.set(false)
                        on:keydown=move |ev: web_sys::KeyboardEvent| {
                            let list = nets.get_untracked();
                            let open = d.nets_open.get_untracked();
                            let active = d.nets_active.get_untracked();
                            match ev.key().as_str() {
                                "Escape" if open => {
                                    ev.stop_propagation();
                                    d.nets_open.set(false);
                                    d.nets_active.set(None);
                                }
                                "ArrowDown" | "ArrowUp" if !list.is_empty() => {
                                    ev.prevent_default();
                                    let n = list.len();
                                    let next = match (ev.key().as_str(), active) {
                                        ("ArrowDown", None) => 0,
                                        (_, None) => n - 1,
                                        ("ArrowDown", Some(i)) => (i + 1) % n,
                                        (_, Some(i)) => (i + n - 1) % n,
                                    };
                                    d.nets_open.set(true);
                                    d.nets_active.set(Some(next));
                                }
                                // Return on a highlighted entry picks it;
                                // otherwise it scans, as ever.
                                "Enter" => {
                                    if let Some((v, _)) = active
                                        .filter(|_| open)
                                        .and_then(|i| list.get(i).cloned())
                                    {
                                        ev.prevent_default();
                                        d.targets.set(v);
                                    }
                                    d.nets_open.set(false);
                                    d.nets_active.set(None);
                                }
                                _ => {
                                    d.nets_open.set(true);
                                    d.nets_active.set(None);
                                }
                            }
                        }
                    />
                    {move || {
                        let list = if d.nets_open.get() { nets.get() } else { Vec::new() };
                        (!list.is_empty()).then(|| view! {
                            <ul class="disc-nets" id="disc-nets" role="listbox">
                                {list
                                    .into_iter()
                                    .enumerate()
                                    .map(|(n, (v, l))| {
                                        let pick = v.clone();
                                        let shown = v.clone();
                                        view! {
                                            <li
                                                role="option"
                                                id=format!("disc-net-{n}")
                                                class="disc-net"
                                                class:active=move || d.nets_active.get() == Some(n)
                                                aria-selected=move || (d.nets_active.get() == Some(n)).to_string()
                                                data-net=v.clone()
                                                // Keeps the focus in the box, so its blur
                                                // does not close the list before the click.
                                                on:mousedown=move |ev| ev.prevent_default()
                                                on:click=move |_| {
                                                    d.targets.set(pick.clone());
                                                    d.nets_open.set(false);
                                                }
                                            >
                                                <span>{shown}</span>
                                                <span class="muted small">{l}</span>
                                            </li>
                                        }
                                    })
                                    .collect_view()}
                            </ul>
                        })
                    }}
                </div>
                <div class="actions disc-go">
                    <Show
                        when=running
                        fallback=move || view! {
                            <button type="submit" class="primary" id="disc-scan" disabled=move || d.busy.get()>
                                {move || if d.scan.with(Option::is_some) { "Scan again" } else { "Scan" }}
                            </button>
                        }
                    >
                        <button type="button" class="secondary" id="disc-stop" on:click=move |_| stop_scan(ctx)>
                            "Stop"
                        </button>
                    </Show>
                    <div class="disc-options-wrap">
                        <button
                            type="button"
                            class="secondary"
                            id="disc-options"
                            aria-expanded=move || d.options.get().to_string()
                            on:click=move |_| d.options.update(|o| *o = !*o)
                        >
                            "Options\u{2026}"
                        </button>
                        <Show when=move || d.options.get()>
                            <Options />
                        </Show>
                    </div>
                </div>
            </form>
            {move || progress().map(|(text, bar)| view! {
                <div class="disc-progress" role="status">
                    {bar.map(|pct| view! {
                        <span class="meter"><span class="fill ok" style:width=format!("{pct}%")></span></span>
                    })}
                    <span class="small" id="disc-progress-text">{text}</span>
                </div>
            })}
            <span class="spacer"></span>
            <Tools />
            </div>
            {bridge.then(|| view! { <p class="muted small bridge-note">{BRIDGE_NOTE}</p> })}
            <Show when=move || away().is_some() || can_ask()>
                <div class="disc-router">
                    {move || away().map(|t| view! {
                        <p class="muted small disc-away" id="disc-away">{t}</p>
                    })}
                    <Show when=can_ask>
                        <button type="button" class="secondary" id="disc-ask-router" on:click=move |_| ask_router(ctx)>
                            "Ask the router (SNMP)"
                        </button>
                    </Show>
                </div>
            </Show>
            <Show when=move || d.ask_open.get()>
                <form class="disc-router-ask" on:submit=move |ev| {
                    ev.prevent_default();
                    ask_router(ctx);
                }>
                    <label class="field">
                        <span class="caption">"SNMP community"</span>
                        <input
                            id="disc-router-community"
                            type="password"
                            placeholder="public"
                            autocomplete="off"
                            prop:value=move || d.snmp.get()
                            on:input=move |ev| d.snmp.set(event_target_value(&ev))
                        />
                    </label>
                    <p class="muted small">"Sent unencrypted on the network. Kept until OpnTerm locks or this tab closes."</p>
                    <div class="actions">
                        <button type="submit" class="primary" id="disc-router-go" disabled=move || d.busy.get()>
                            "Ask the router"
                        </button>
                        <button type="button" class="secondary" on:click=move |_| d.ask_open.set(false)>
                            "Cancel"
                        </button>
                    </div>
                </form>
            </Show>
            <Show when=move || !d.lines.get().is_empty()>
                <ul class="disc-lines small">
                    {move || d.lines.get().into_iter().map(|l| view! { <li>{l}</li> }).collect_view()}
                </ul>
            </Show>
            {passive.map(|p| view! { <p class="muted small">{p}</p> })}
        </section>
    }
}

/// What to look for, and the SNMP question: a panel over the page, so the
/// table keeps its room. A press outside it, or Escape, closes it.
#[component]
fn Options() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    let press = window_event_listener(leptos::ev::mousedown, move |ev| {
        let inside = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .is_some_and(|e| e.closest(".disc-options-wrap").ok().flatten().is_some());
        if !inside {
            let _ = d.options.try_set(false);
        }
    });
    let escape = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" {
            let _ = d.options.try_set(false);
        }
    });
    on_cleanup(move || {
        press.remove();
        escape.remove();
    });
    view! {
        <div class="card disc-options" id="disc-options-panel">
            <div class="field disc-presets" role="group" aria-label="What to look for on each device">
                <span class="caption">"What to look for on each device"</span>
                <div class="segs">
                    {PortPreset::ALL
                        .into_iter()
                        .map(|p| {
                            let label = p.label();
                            view! {
                                <button type="button" class="seg" title=p.tip()
                                    data-preset=p.key()
                                    class:on=move || (p == PortPreset::Custom) == d.own_ports.get()
                                    on:click=move |_| match p {
                                        PortPreset::Useful => d.own_ports.set(false),
                                        PortPreset::Custom => {
                                            d.own_ports.set(true);
                                            if d.ports.get_untracked().trim().is_empty() {
                                                d.ports.set("22, 80, 443".into());
                                            }
                                        }
                                    }>
                                    {label}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            </div>
            <Show when=move || d.own_ports.get()>
                <label class="field disc-ports">
                    <span class="caption">"Ports"</span>
                    <input
                        id="disc-ports"
                        type="text"
                        placeholder="22, 80, 8000-8100"
                        autocomplete="off"
                        prop:value=move || d.ports.get()
                        on:input=move |ev| d.ports.set(event_target_value(&ev))
                    />
                </label>
            </Show>
            <label
                class="check disc-snmp-on"
                title="SNMP v2c sends the community in clear text to each device found, and to the server's gateway for a network behind a router. It gives names, and MAC addresses across routers."
            >
                <input
                    id="disc-snmp-on"
                    type="checkbox"
                    prop:checked=move || d.snmp_on.get()
                    on:change=move |ev| d.snmp_on.set(event_target_checked(&ev))
                />
                <span>"Ask routers, switches and printers (SNMP)"</span>
            </label>
            <Show when=move || d.snmp_on.get()>
                <label class="field disc-snmp">
                    <span class="caption">"SNMP community"</span>
                    <input
                        id="disc-snmp"
                        type="password"
                        placeholder="public"
                        autocomplete="off"
                        prop:value=move || d.snmp.get()
                        on:input=move |ev| d.snmp.set(event_target_value(&ev))
                    />
                    <span class="muted small">
                        "Sent unencrypted on the network. Kept until OpnTerm locks or this tab closes."
                    </span>
                </label>
            </Show>
        </div>
    }
}

/// A square for each address of the last scan, a block for each /24.
#[component]
fn AddressMap() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    let blocks = Memo::new(move |_| {
        let targets = d.map_targets.get();
        disc::parse_targets(&targets)
            .map(|a| disc::page::blocks(&a))
            .unwrap_or_default()
    });
    let checked = Memo::new(move |_| -> HashSet<Ipv4Addr> {
        disc::parse_targets(&d.checked_ranges.get())
            .map(|a| a.into_iter().collect())
            .unwrap_or_default()
    });
    let pick = move |addr: Ipv4Addr| {
        let a = addr.to_string();
        // A type chosen that would hide it is cleared.
        let hidden = d.kind.get_untracked().is_some_and(|k| {
            d.items.with_untracked(|items| {
                items
                    .iter()
                    .find(|i| i.wire.addr == a)
                    .is_some_and(|i| i.dev.kind() != k)
            })
        });
        if hidden {
            d.kind.set(None);
        }
        d.selected.set(Some(a.clone()));
        show_row(a);
    };
    let body = move || {
        let blocks = blocks.get();
        if blocks.is_empty() || d.shown.get() != Shown::Scan {
            return None;
        }
        let over = d
            .scan
            .with(|s| s.as_ref().is_some_and(|s| s.state == ScanState::Finished));
        let chosen = d.kind.get();
        let selected = d.selected.get();
        let many = blocks.len() > 1;
        let checked = checked.get();
        // Borrowed, not cloned: up to 1,024 squares are drawn on each poll.
        let grids = d.items.with(|items| {
            let by_ip: HashMap<Ipv4Addr, &Item> = items.iter().map(|i| (i.dev.ip(), i)).collect();
            blocks
            .into_iter()
            .map(|block| {
                let squares = block
                    .cells
                    .into_iter()
                    .map(|(ip, in_scan)| {
                        let item = by_ip.get(&ip).copied();
                        let sq = disc::page::square(
                            in_scan,
                            over || checked.contains(&ip),
                            item.map(|i| &i.dev),
                        );
                        let has = item.is_some();
                        let words = disc::square_words(sq);
                        let title = match item.and_then(|i| i.dev.display_name()) {
                            Some(n) => format!("{ip} \u{b7} {n}\n{words}"),
                            None => format!("{ip}\n{words}"),
                        };
                        let dim = chosen.is_some_and(|k| item.is_none_or(|i| i.dev.kind() != k));
                        let on = selected.as_deref() == Some(ip.to_string().as_str());
                        let class = format!(
                            "sq {}{}{}{}",
                            disc::square_class(sq),
                            if dim { " dim" } else { "" },
                            if on { " sel" } else { "" },
                            if has { " has" } else { "" },
                        );
                        view! {
                            <span
                                class=class
                                data-addr=ip.to_string()
                                title=title
                                on:click=move |_| {
                                    if has {
                                        pick(ip);
                                    }
                                }
                            ></span>
                        }
                    })
                    .collect_view();
                view! {
                    <div class="disc-block">
                        {many.then(|| view! { <span class="caption">{block.label.clone()}</span> })}
                        <div class="disc-grid">{squares}</div>
                    </div>
                }
            })
            .collect_view()
        });
        Some(view! {
            <div class=if many { "disc-blocks many" } else { "disc-blocks" }>{grids}</div>
            <div class="disc-key small muted">
                {[Square::Answered, Square::Quiet, Square::Nothing]
                    .into_iter()
                    .map(|q| view! {
                        <span class="key"><span class=format!("sq {}", disc::square_class(q))></span>{disc::square_words(q)}</span>
                    })
                    .collect_view()}
            </div>
        })
    };
    view! {
        {move || body().map(|b| view! {
            <section class="disc-squares" id="disc-squares" aria-label="Addresses">
                {b}
            </section>
        })}
    }
}

/// What was found, by type; a click lists only that type, a second click
/// lists all again.
#[component]
fn Chips() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    view! {
        {move || {
            let running = d
                .scan
                .with(|s| s.as_ref().is_some_and(|s| s.state == ScanState::Running));
            let (chips, identifying, total) = d.items.with(|items| {
                let devs: Vec<_> = items.iter().map(|i| i.dev.clone()).collect();
                let (c, i) = disc::page::chips(&devs, running);
                (c, i, devs.len())
            });
            if total == 0 {
                return None;
            }
            let chosen = d.kind.get();
            Some(view! {
                <div class="disc-chips" id="disc-chips" role="group" aria-label="Types found">
                    <button type="button" class="chip" class:on=chosen.is_none()
                        data-kind="all" on:click=move |_| d.kind.set(None)>
                        "All "<span class="muted">{total}</span>
                    </button>
                    {chips.into_iter().map(|c| {
                        let kind = c.kind;
                        let label = if kind == disc::DeviceKind::Unknown { "Unknown" } else { kind.label() };
                        view! {
                            <button type="button" class="chip" class:on=chosen == Some(kind)
                                data-kind=kind.key()
                                on:click=move |_| d.kind.update(|k| *k = (*k != Some(kind)).then_some(kind))>
                                {label}" "<span class="muted">{c.count}</span>
                            </button>
                        }
                    }).collect_view()}
                    {(identifying > 0).then(|| view! {
                        <span class="muted small chip-note">{format!("{identifying} being identified\u{2026}")}</span>
                    })}
                </div>
            })
        }}
    }
}

/// The remembered networks: which one the table shows.
#[component]
fn Inventory() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    let shown_value = move || match d.shown.get() {
        Shown::Scan => String::new(),
        Shown::Network(id) => id.to_string(),
    };
    let network = move || match d.shown.get() {
        Shown::Network(id) => Some(id),
        Shown::Scan => None,
    };
    view! {
        <div
            class="disc-inventory"
            data-shown=move || match d.shown.get() {
                Shown::Scan => "scan".to_string(),
                Shown::Network(id) => id.to_string(),
            }
        >
            <Show when=move || !d.networks.with(Vec::is_empty)>
                <select
                    id="disc-show"
                    aria-label="Show"
                    title="Show the last scan, or a network the server remembers"
                    prop:value=shown_value
                    on:change=move |ev| {
                        match event_target_value(&ev).parse::<i64>() {
                            Ok(id) => show_network(ctx, id),
                            Err(_) => {
                                d.shown.set(Shown::Scan);
                                d.items.set(Vec::new());
                                d.selected.set(None);
                            }
                        }
                    }
                >
                    <option value="">"The last scan"</option>
                    {move || {
                        let current = shown_value();
                        d.networks
                            .get()
                            .into_iter()
                            .map(|n| {
                                let count = match n.devices {
                                    1 => "1 device".to_string(),
                                    c => format!("{c} devices"),
                                };
                                let mut label = format!("{} ({count})", disc::network_label(&n));
                                if let Some(e) = n.email.as_ref().filter(|_| !n.mine) {
                                    label.push_str(&format!(" \u{b7} {e}"));
                                }
                                let v = n.id.to_string();
                                let sel = v == current;
                                view! { <option value=v selected=sel>{label}</option> }
                            })
                            .collect_view()
                    }}
                </select>
            </Show>
            {move || network().map(|id| view! {
                <div class="actions">
                    <button type="button" class="secondary" on:click=move |_| rename_network(ctx, id)>"Rename\u{2026}"</button>
                    <button type="button" class="secondary danger" on:click=move |_| forget_network(ctx, id)>"Forget network\u{2026}"</button>
                </div>
            })}
        </div>
    }
}

/// The filter, Columns and Export, at the end of the first line.
#[component]
fn Tools() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    view! {
        <div class="disc-tools">
            <input
                id="disc-filter"
                type="search"
                aria-label="Filter"
                placeholder="Filter by name, address, type\u{2026}"
                prop:value=move || d.filter.get()
                on:input=move |ev| d.filter.set(event_target_value(&ev))
            />
            <ColumnsMenu />
            <div class="disc-export">
                <button
                    type="button"
                    class="secondary"
                    id="disc-export"
                    aria-haspopup="true"
                    aria-expanded=move || d.export_open.get().to_string()
                    on:click=move |_| {
                        d.columns_open.set(false);
                        d.export_open.update(|o| *o = !*o);
                    }
                >
                    "Export \u{25be}"
                </button>
                <Show when=move || d.export_open.get()>
                    <div class="disc-export-menu" role="menu">
                        <button type="button" class="menu-item" role="menuitem" id="disc-export-csv"
                            on:click=move |_| { d.export_open.set(false); export(ctx, false) }>
                            "Spreadsheet (CSV)"
                        </button>
                        <button type="button" class="menu-item" role="menuitem" id="disc-export-json"
                            on:click=move |_| { d.export_open.set(false); export(ctx, true) }>
                            "Full details (JSON)"
                        </button>
                    </div>
                </Show>
            </div>
        </div>
    }
}

/// "Columns" and, when open, a tick to show or hide each and arrows to
/// move it, as in the app.
#[component]
fn ColumnsMenu() -> impl IntoView {
    let d = expect_context::<Ctx>().disc;
    let change = move |f: &dyn Fn(&mut DiscoveryPrefs)| {
        d.prefs.update(|p| f(p));
        if let Some(s) = storage() {
            let _ = s.set_item(COLUMNS_KEY, &d.prefs.with(disc::columns_to_text));
        }
    };
    let list = move || {
        let p = d.prefs.get();
        disc::menu_columns(&p)
            .into_iter()
            .map(|c| {
                let label = if c.can_hide() {
                    c.title().to_string()
                } else {
                    format!("{} (always)", c.title())
                };
                let arrow = move |text: &'static str, name: &'static str, by: i32| {
                    view! {
                        <button type="button" class="link" aria-label=format!("Move {} {name}", c.title())
                            on:click=move |_| change(&|p| disc::move_column(p, c, by))>{text}</button>
                    }
                };
                view! {
                    <div class="disc-column">
                        <label class="check">
                            <input
                                type="checkbox"
                                data-column=c.key()
                                disabled=!c.can_hide()
                                prop:checked=p.is_shown(c)
                                on:change=move |_| change(&|p| p.toggle(c))
                            />
                            <span>{label}</span>
                        </label>
                        {arrow("\u{2191}", "earlier", -1)}
                        {arrow("\u{2193}", "later", 1)}
                    </div>
                }
            })
            .collect_view()
    };
    view! {
        <div class="disc-export">
            <button
                type="button"
                class="secondary"
                id="disc-columns"
                aria-expanded=move || d.columns_open.get().to_string()
                on:click=move |_| {
                    d.export_open.set(false);
                    d.columns_open.update(|o| *o = !*o);
                }
            >
                "Columns \u{25be}"
            </button>
            <Show when=move || d.columns_open.get()>
                <div class="disc-export-menu disc-columns-menu">{list}</div>
            </Show>
        </div>
    }
}

fn header(d: Disc, c: Column) -> impl IntoView {
    let arrow = move || {
        let (col, desc) = d.sort.get();
        if col != c {
            ""
        } else if desc {
            " \u{25be}"
        } else {
            " \u{25b4}"
        }
    };
    let label = if c == Column::Status { "" } else { c.label() };
    view! {
        <th class=format!("col-{}", c.key())>
            <button
                type="button"
                class="sort"
                title=format!("Sort by {}", c.title().to_lowercase())
                on:click=move |_| d.sort.update(|(col, desc)| {
                    if *col == c {
                        *desc = !*desc;
                    } else {
                        *col = c;
                        *desc = false;
                    }
                })
            >
                {label}
                {arrow}
            </button>
        </th>
    }
}

fn cell(ctx: Ctx, item: &Item, c: Column, running: bool) -> AnyView {
    let dev = &item.dev;
    let now = browser::unix_ms();
    match c {
        Column::Status => {
            let dot = if dev.answering { "dot ok" } else { "dot off" };
            view! {
                <td class="col-status">
                    <span class=dot title=if dev.answering { "Answering" } else { "No answer" }></span>
                </td>
            }
            .into_any()
        }
        Column::Type => {
            let text = disc::page::type_text(dev, running);
            view! { <td class="col-type" title=disc::kind_text(dev)>{text}</td> }.into_any()
        }
        Column::Name => {
            let known = ctx.with_vault(|v| known_hosts(v, dev)).unwrap_or_default();
            let badge = disc::badge(&item.wire);
            let saved = known.first().map(|k| format!("Saved as {}", k.name));
            view! {
                <td class="col-name">
                    <span class="disc-title">{dev.display_name().unwrap_or_default().to_string()}</span>
                    {badge.map(|(class, text, title)| view! {
                        <span class=format!("pill disc-badge {class}") title=title>{text}</span>
                    })}
                    {(dev.smb1 == Some(true)).then(|| view! {
                        <span class="pill disc-badge old" title="Old file sharing (SMBv1) is on">"Old file sharing"</span>
                    })}
                    {saved.map(|s| view! { <span class="muted small known">{s}</span> })}
                </td>
            }
            .into_any()
        }
        Column::Ip => view! { <td class="col-ip mono">{dev.ip().to_string()}</td> }.into_any(),
        Column::Mac => {
            view! { <td class="col-mac mono">{dev.mac.clone().unwrap_or_default()}</td> }.into_any()
        }
        Column::System => {
            view! { <td class="col-system">{disc::page::system_text(dev).unwrap_or_default()}</td> }
                .into_any()
        }
        Column::Group => {
            view! { <td class="col-group">{disc::page::group_text(dev).unwrap_or_default()}</td> }
                .into_any()
        }
        Column::Uptime => view! {
            <td class="col-uptime">{dev.uptime_s.map(disc::page::uptime_text).unwrap_or_default()}</td>
        }
        .into_any(),
        Column::Vendor => {
            view! { <td class="col-vendor">{dev.vendor.clone().unwrap_or_default()}</td> }
                .into_any()
        }
        Column::Ports => {
            let text = disc::offers_text(&dev.open_ports);
            view! { <td class="col-ports" title=disc::ports_text(dev)>{text}</td> }.into_any()
        }
        Column::Rtt => view! {
            <td class="col-rtt">{dev.rtt_us.map(disc::rtt_text).unwrap_or_default()}</td>
        }
        .into_any(),
        Column::FirstSeen | Column::LastSeen => {
            let ms = if c == Column::FirstSeen {
                dev.first_seen
            } else {
                dev.last_seen
            };
            let (text, title) = if ms > 0 {
                (age_text(now - ms), browser::local_time(ms))
            } else {
                (String::new(), String::new())
            };
            view! { <td class=format!("col-{} muted small", c.key()) title=title>{text}</td> }
                .into_any()
        }
    }
}

/// The devices, grouped by subnet.
#[component]
fn DeviceTable() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    let groups = move || {
        let r = rows(d);
        let nets = d.networks.get();
        d.items.with(|items| disc::groups(items, &r, &nets))
    };
    let empty = move || {
        if d.items.with(Vec::is_empty) {
            if scanning(d) {
                "Nothing has answered yet."
            } else {
                "Scan a network to see its devices, or show one the server remembers."
            }
        } else {
            "No devices match."
        }
    };
    view! {
        {move || {
            let g = groups();
            if g.is_empty() {
                return view! { <p class="muted disc-empty">{empty()}</p> }.into_any();
            }
            let selected = d.selected.get();
            let running = d
                .scan
                .with(|s| s.as_ref().is_some_and(|s| s.state == ScanState::Running));
            let shown = d.prefs.with(disc::visible_columns);
            let cols = d.items.with(|items| {
                let devs: Vec<_> = items.iter().map(|i| i.dev.clone()).collect();
                disc::page::shown_columns(&shown, &devs)
            });
            let cols_n = cols.len();
            view! {
                <div class="table-wrap">
                    <table class="disc-table">
                        <thead>
                            <tr>
                                <th class="col-check">
                                    <input
                                        type="checkbox"
                                        aria-label="Select all"
                                        prop:checked=move || {
                                            let shown = shown_addrs(d);
                                            !shown.is_empty() && d.checked.with(|c| shown.iter().all(|a| c.contains(a)))
                                        }
                                        on:change=move |ev| {
                                            let on = event_target_checked(&ev);
                                            let shown = shown_addrs(d);
                                            d.checked.update(|c| {
                                                c.retain(|a| !shown.contains(a));
                                                if on {
                                                    c.extend(shown);
                                                }
                                            });
                                        }
                                    />
                                </th>
                                {cols.iter().map(|c| header(d, *c)).collect_view()}
                                <th class="col-add"></th>
                            </tr>
                        </thead>
                        {g.into_iter().map(|group| {
                            let count = group.rows.len();
                            let rows = d.items.with(|items| {
                                group.rows.iter().filter_map(|i| items.get(*i).cloned()).collect::<Vec<_>>()
                            });
                            view! {
                                <tbody>
                                    <tr class="disc-group">
                                        <th colspan=(cols_n + 2).to_string()>
                                            {format!("{} \u{b7} {count}", group.label)}
                                        </th>
                                    </tr>
                                    {rows.into_iter().map(|item| {
                                        let addr = item.wire.addr.clone();
                                        let on = selected.as_deref() == Some(addr.as_str());
                                        let gone = matches!(item.wire.status, disc::DeviceStatus::Gone);
                                        let check_addr = item.wire.addr.clone();
                                        let is_saved = ctx
                                            .with_vault(|v| !known_hosts(v, &item.dev).is_empty())
                                            .unwrap_or(false);
                                        view! {
                                            <tr
                                                class="disc-row"
                                                class:current=on
                                                class:gone=gone
                                                data-addr=addr.clone()
                                                tabindex="0"
                                                on:click=move |_| d.selected.set(Some(addr.clone()))
                                            >
                                                <td class="col-check" on:click=move |ev| ev.stop_propagation()>
                                                    <input
                                                        type="checkbox"
                                                        aria-label=format!("Select {check_addr}")
                                                        prop:checked={
                                                            let a = check_addr.clone();
                                                            move || d.checked.with(|c| c.contains(&a))
                                                        }
                                                        on:change={
                                                            let a = check_addr.clone();
                                                            move |ev| {
                                                                let on = event_target_checked(&ev);
                                                                d.checked.update(|c| {
                                                                    c.retain(|x| *x != a);
                                                                    if on {
                                                                        c.push(a.clone());
                                                                    }
                                                                });
                                                            }
                                                        }
                                                    />
                                                </td>
                                                {cols.iter().map(|c| cell(ctx, &item, *c, running)).collect_view()}
                                                <td class="col-add" on:click=move |ev| ev.stop_propagation()>
                                                    {if is_saved {
                                                        view! { <span class="muted small disc-saved">"\u{2713} Saved"</span> }.into_any()
                                                    } else {
                                                        let item = item.clone();
                                                        view! {
                                                            <button type="button" class="secondary small disc-add-row"
                                                                on:click=move |_| add(ctx, item.clone(), None)>
                                                                "Add host"
                                                            </button>
                                                        }
                                                        .into_any()
                                                    }}
                                                </td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            }
                        }).collect_view()}
                    </table>
                </div>
            }
            .into_any()
        }}
        <AddBar />
    }
}

/// The addresses of the devices the table shows now.
fn shown_addrs(d: Disc) -> Vec<String> {
    let r = rows(d);
    d.items.with(|items| {
        r.iter()
            .filter_map(|i| items.get(*i).map(|i| i.wire.addr.clone()))
            .collect()
    })
}

/// "3 selected, into [folder], Add 3 hosts": the ticked devices become
/// hosts in the chosen folder, each once; the ones already saved are
/// skipped.
#[component]
fn AddBar() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    let count = move || d.checked.with(Vec::len);
    let options = move || {
        let list = places(ctx);
        let current = d.into.get();
        let default = d
            .open
            .get()
            .map(place_value)
            .or_else(|| list.first().map(|(v, _)| v.clone()))
            .unwrap_or_default();
        let value = if current.is_empty() || !list.iter().any(|(v, _)| *v == current) {
            default
        } else {
            current
        };
        list.into_iter()
            .map(|(v, label)| {
                let sel = v == value;
                view! { <option value=v selected=sel>{label}</option> }
            })
            .collect_view()
    };
    let label = move || match count() {
        1 => "Add 1 host".to_string(),
        n => format!("Add {n} hosts"),
    };
    let go = move |_| {
        let list = places(ctx);
        let place = d.into.get_untracked();
        let place = if list.iter().any(|(v, _)| *v == place) {
            place
        } else {
            d.open
                .get_untracked()
                .map(place_value)
                .or_else(|| list.first().map(|(v, _)| v.clone()))
                .unwrap_or_default()
        };
        if let Some(to) = parse_place(&place) {
            add_checked(ctx, to);
        }
    };
    view! {
        <Show when=move || !d.checked.with(Vec::is_empty)>
            <div class="disc-addbar" role="group" aria-label="Add the selected devices">
                <span class="disc-selected">{move || format!("{} selected", count())}</span>
                <button type="button" class="link" on:click=move |_| d.checked.set(Vec::new())>"Clear"</button>
                <span class="spacer"></span>
                <span class="muted small">"into"</span>
                <select
                    id="disc-into"
                    aria-label="Folder for the new hosts"
                    on:change=move |ev| d.into.set(event_target_value(&ev))
                >
                    {options}
                </select>
                <button type="button" class="primary" id="disc-add-many" disabled=move || d.busy.get() on:click=go>
                    {label}
                </button>
            </div>
        </Show>
    }
}

/// Adds the ticked devices to `to`: each once, the saved ones skipped,
/// one host after the other (each synced as any new host).
fn add_checked(ctx: Ctx, to: Dest) {
    let d = ctx.disc;
    let addrs = d.checked.get_untracked();
    let devices: Vec<disc::DiscoveredDevice> = d.items.with_untracked(|items| {
        let mut seen = std::collections::HashSet::new();
        items
            .iter()
            .filter(|i| addrs.contains(&i.wire.addr) && seen.insert(i.wire.addr.clone()))
            .map(|i| i.dev.clone())
            .collect()
    });
    let planned = ctx.with_workspace(to.ws, |w| {
        let snap = w.snapshot();
        let rows: Vec<disc::ScanRow> =
            disc::scan_rows(devices.iter().map(|x| x.to_found()).collect(), &snap)
                .into_iter()
                .filter(|r| r.selected)
                .collect();
        let mut hosts = disc::hosts_from_rows(&rows, to.ws, to.folder, &snap);
        for (h, r) in hosts.iter_mut().zip(&rows) {
            // As Add as host does: the device's own port and profile.
            if let Some(dev) = devices.iter().find(|x| x.ip() == r.device.addr) {
                h.protocol = disc::suggested_protocol(&dev.open_ports);
                if let Some(p) = disc::device_profile_hint(dev) {
                    h.settings.device_profile = opnterm_web_core::core::model::Inheritable::Value(
                        opnterm_web_core::core::model::DeviceProfile::Named(p.into()),
                    );
                }
            }
        }
        (hosts, rows.len())
    });
    let Some((hosts, n)) = planned else {
        return d.error.set(Some("That workspace is not open.".into()));
    };
    let skipped = devices.len() - n;
    let target = places(ctx)
        .into_iter()
        .find(|(v, _)| *v == place_value(to))
        .map(|(_, l)| l.rsplit(" \u{203a} ").next().unwrap_or(&l).to_string())
        .unwrap_or_default();
    d.busy.set(true);
    add_next(ctx, hosts, 0, skipped, target);
}

fn add_next(
    ctx: Ctx,
    mut hosts: Vec<opnterm_web_core::core::model::Host>,
    done: usize,
    skipped: usize,
    target: String,
) {
    let d = ctx.disc;
    if hosts.is_empty() {
        let _ = d.busy.try_set(false);
        let _ = d.checked.try_set(Vec::new());
        let mut text = if done == 0 {
            "Nothing new to add.".to_string()
        } else {
            disc::added_text(done, &target)
        };
        if skipped > 0 {
            text.push_str(&format!(" {skipped} already saved."));
        }
        let _ = ctx.note.try_set(Some(text));
        return;
    }
    let host = hosts.remove(0);
    ctx.change(Change::Host(Box::new(host)), move |r| match r {
        Ok(()) => add_next(ctx, hosts, done + 1, skipped, target),
        Err(e) => {
            let _ = d.busy.try_set(false);
            let _ = d.error.try_set(Some(e));
        }
    });
}

/// The selected device: everything known, the person's own name, type
/// and notes, and the actions.
#[component]
fn Details() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    move || {
        let Some(item) = selected_item(d) else {
            return view! {
                <aside class="card disc-details empty">
                    <p class="muted small">"Choose a device to see what is known about it."</p>
                </aside>
            }
            .into_any();
        };
        let dev = item.dev.clone();
        let known = ctx.with_vault(|v| known_hosts(v, &dev)).unwrap_or_default();
        let urls = browser_urls(&dev);
        let ports = dev.open_ports.clone();
        let remembered = item.place().is_some();
        let name = RwSignal::new(dev.user_name.clone().unwrap_or_default());
        let kind = RwSignal::new(
            dev.user_kind
                .map(|k| k.key().to_string())
                .unwrap_or_default(),
        );
        let notes = RwSignal::new(dev.user_notes.clone().unwrap_or_default());
        let mut lines = disc::detail_lines(&item);
        if let Some(at) = dev.mac.as_ref().and_then(|m| {
            d.topology.with(|t| {
                t.as_ref()
                    .and_then(|t| t.as_ref().ok())
                    .and_then(|t| opnterm_web_core::topology::plugged_into(t, m))
            })
        }) {
            lines.insert(1, ("Plugged into", at));
        }
        let ip = dev.ip().to_string();
        let ip_all = ip.clone();
        let smb1 = dev.smb1 == Some(true);
        let hides_maker = dev.kind() == disc::DeviceKind::Unknown
            && dev.vendor.as_deref() == Some(disc::PRIVATE_ADDRESS);
        let port_lines: Vec<(String, String)> = ports
            .iter()
            .map(|p| {
                (
                    format!("port {p}"),
                    disc::port_words(*p)
                        .or_else(|| disc::service_name(*p))
                        .unwrap_or("")
                        .to_string(),
                )
            })
            .collect();
        let no_ports = if dev.ping {
            "None of the ports tried; it answered ping"
        } else if dev.arp_only {
            "None; it answered only ARP"
        } else {
            "None of the ports tried"
        };
        let mac = dev.mac.clone();
        let it = StoredValue::new(item.clone());
        let connect_kinds: Vec<ConnectKind> = [(22, ConnectKind::Ssh), (23, ConnectKind::Telnet)]
            .into_iter()
            .filter(|(p, _)| ports.contains(p))
            .map(|(_, k)| k)
            .chain((!ports.contains(&22) && !ports.contains(&23)).then_some(ConnectKind::Ssh))
            .collect();
        let has_ssh = ports.contains(&22);
        view! {
            <aside class="card disc-details" id="disc-details">
                <h2>{dev.title()}</h2>
                <p class="muted small mono">{ip.clone()}</p>
                {(!known.is_empty()).then(|| view! {
                    <div class="disc-known">
                        <span class="caption">"Your hosts"</span>
                        {known.into_iter().map(|k| {
                            let (ws, h) = (k.workspace, k.host);
                            view! {
                                <button
                                    type="button"
                                    class="link known-host"
                                    title="Open the host editor"
                                    on:click=move |_| crate::frame::open_in(ctx, ws, Dialog::Host { id: Some(h), folder: None })
                                >
                                    {format!("{} ({})", k.name, k.workspace_name)}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                })}
                <div class="actions disc-actions">
                    <button type="button" class="primary" id="disc-add" on:click=move |_| add(ctx, it.get_value(), None)>
                        "Add as host\u{2026}"
                    </button>
                    {connect_kinds.into_iter().map(|k| view! {
                        <button
                            type="button"
                            class="secondary disc-connect"
                            on:click=move |_| connect(ctx, &it.get_value(), k)
                        >
                            {format!("Connect ({})", k.label())}
                        </button>
                    }).collect_view()}
                    {has_ssh.then(|| view! {
                        <button type="button" class="secondary" on:click=move |_| connect(ctx, &it.get_value(), ConnectKind::Files)>
                            "Files"
                        </button>
                    })}
                    {urls.into_iter().map(|u| view! {
                        <a class="button secondary" href=u.clone() target="_blank" rel="noopener noreferrer">
                            {format!("Open {u}")}
                        </a>
                    }).collect_view()}
                    <button type="button" class="secondary" on:click={
                        let ip = ip.clone();
                        move |_| copy(ctx, ip.clone(), "IP address")
                    }>"Copy IP"</button>
                    {mac.clone().map(|m| view! {
                        <button type="button" class="secondary" on:click=move |_| copy(ctx, m.clone(), "MAC address")>
                            "Copy MAC"
                        </button>
                    })}
                    {(can_wake(&dev) && remembered).then(|| view! {
                        <button type="button" class="secondary" id="disc-wake" on:click=move |_| wake(ctx, &it.get_value())>
                            "Wake"
                        </button>
                    })}
                </div>
                {smb1.then(|| view! {
                    <div class="disc-warn" id="disc-smb1">
                        <strong>"Old file sharing (SMBv1) is on"</strong>
                        <span>
                            "Attacks such as WannaCry spread through it. Turn it off unless something old still needs it."
                        </span>
                    </div>
                })}
                {hides_maker.then(|| view! {
                    <p class="muted small">"It hides its maker. Probably a phone or tablet."</p>
                })}
                <dl class="disc-lines-list">
                    {lines.into_iter().map(|(k, v)| view! { <dt>{k}</dt><dd>{v}</dd> }).collect_view()}
                </dl>
                <span class="caption-head">"Open ports"</span>
                {if port_lines.is_empty() {
                    view! { <p class="muted small">{no_ports}</p> }.into_any()
                } else {
                    view! {
                        <dl class="disc-lines-list disc-ports-list">
                            {port_lines.into_iter().map(|(k, v)| view! { <dt>{k}</dt><dd>{v}</dd> }).collect_view()}
                        </dl>
                    }
                    .into_any()
                }}
                {move || {
                    let mine = d.all_ports.get().as_deref() == Some(ip_all.as_str());
                    let on = d.scan.with(|s| s.as_ref().is_some_and(|s| s.state == ScanState::Running));
                    if mine && on {
                        view! {
                            <div class="actions">
                                <span class="small" id="disc-all-ports-text">"Checking all ports..."</span>
                                <button type="button" class="secondary" id="disc-all-stop" on:click=move |_| stop_scan(ctx)>
                                    "Stop"
                                </button>
                            </div>
                        }
                        .into_any()
                    } else if on {
                        ().into_any()
                    } else {
                        let ip = ip_all.clone();
                        view! {
                            <div class="actions">
                                <button type="button" class="secondary" id="disc-all-ports"
                                    title="Try every port from 1 to 65,535 on this device"
                                    on:click=move |_| check_all_ports(ctx, ip.clone())>
                                    "Check all ports"
                                </button>
                            </div>
                        }
                        .into_any()
                    }
                }}
                {if remembered {
                    view! {
                        <form class="disc-edit" on:submit=move |ev| {
                            ev.prevent_default();
                            save_device(ctx, &it.get_value(), name.get_untracked(), kind.get_untracked(), notes.get_untracked());
                        }>
                            <span class="caption-head">"Yours"</span>
                            <label class="field">
                                <span class="caption">"Name"</span>
                                <input
                                    id="disc-name"
                                    type="text"
                                    placeholder=dev.name.clone().unwrap_or_default()
                                    prop:value=move || name.get()
                                    on:input=move |ev| name.set(event_target_value(&ev))
                                />
                            </label>
                            <label class="field">
                                <span class="caption">"Type"</span>
                                <select id="disc-kind" on:change=move |ev| kind.set(event_target_value(&ev))>
                                    <option value="" selected=kind.get_untracked().is_empty()>
                                        {format!("As guessed ({})", dev.guess.kind.label())}
                                    </option>
                                    {disc::kind_choices().into_iter().map(|(k, l)| {
                                        let sel = kind.get_untracked() == k;
                                        view! { <option value=k selected=sel>{l}</option> }
                                    }).collect_view()}
                                </select>
                            </label>
                            <label class="field">
                                <span class="caption">"Notes"</span>
                                <textarea
                                    id="disc-notes"
                                    rows="3"
                                    prop:value=move || notes.get()
                                    on:input=move |ev| notes.set(event_target_value(&ev))
                                ></textarea>
                            </label>
                            <div class="actions">
                                <button type="submit" class="secondary" id="disc-save">"Save"</button>
                                <span class="spacer"></span>
                                <button type="button" class="link danger" on:click=move |_| forget_device(ctx, &it.get_value())>
                                    "Forget device\u{2026}"
                                </button>
                            </div>
                        </form>
                    }
                    .into_any()
                } else {
                    view! {
                        <p class="muted small">
                            "Your name, type and notes can be set once the scan has finished and the server remembers the device."
                        </p>
                    }
                    .into_any()
                }}
            </aside>
        }
        .into_any()
    }
}

/// Scheduled scans (when an admin turned them on).
#[component]
fn Schedules() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    let add_schedule = move |_| {
        let targets = d.targets.get_untracked().trim().to_string();
        if targets.is_empty() {
            d.error
                .set(Some("Type the addresses to scan first, above.".into()));
            return;
        }
        let req = ScheduleRequest {
            targets,
            ports: d
                .own_ports
                .get_untracked()
                .then(|| d.ports.get_untracked().trim().to_string())
                .filter(|p| !p.is_empty()),
            every_minutes: d.every.get_untracked().parse().unwrap_or(60),
            enabled: true,
        };
        leptos::task::spawn_local(async move {
            let Some(n) = net_when_free(ctx).await else {
                return;
            };
            match api::add_schedule(&n, &req).await {
                Ok(_) => load_schedules(ctx),
                Err(e) => {
                    let _ = d.error.try_set(Some(e));
                }
            }
        });
    };
    let toggle = move |s: Schedule| {
        let req = ScheduleRequest {
            targets: s.targets.clone(),
            ports: s.ports.clone(),
            every_minutes: s.every_minutes,
            enabled: !s.enabled,
        };
        leptos::task::spawn_local(async move {
            let Some(n) = net_when_free(ctx).await else {
                return;
            };
            match api::update_schedule(&n, s.id, &req).await {
                Ok(_) => load_schedules(ctx),
                Err(e) => {
                    let _ = d.error.try_set(Some(e));
                }
            }
        });
    };
    let remove = move |s: Schedule| {
        let q = Ask::new(
            &format!("Remove the schedule for {}?", s.targets),
            "Its scans stop. What they found stays in the inventory.",
            "Remove",
            true,
        );
        ask_then(q, move || {
            leptos::task::spawn_local(async move {
                let Some(n) = net_when_free(ctx).await else {
                    return;
                };
                match api::remove_schedule(&n, s.id).await {
                    Ok(()) => load_schedules(ctx),
                    Err(e) => {
                        let _ = d.error.try_set(Some(e));
                    }
                }
            });
        });
    };
    view! {
        <section class="card disc-schedules">
            <h2>"Scheduled scans"</h2>
            <p class="muted small">
                "The server scans these on its own, so the inventory stays fresh. A schedule uses the addresses and ports above."
            </p>
            <div class="actions">
                <select id="disc-every" on:change=move |ev| d.every.set(event_target_value(&ev))>
                    {disc::EVERY_CHOICES.into_iter().map(|(m, l)| {
                        let sel = d.every.get_untracked() == m.to_string();
                        view! { <option value=m.to_string() selected=sel>{l}</option> }
                    }).collect_view()}
                </select>
                <button type="button" class="secondary" id="disc-schedule" on:click=add_schedule>"Schedule these addresses"</button>
            </div>
            {move || match d.schedules.get() {
                None => view! { <p class="muted small">"Loading\u{2026}"</p> }.into_any(),
                Some(list) if list.is_empty() => {
                    view! { <p class="muted small">"No scheduled scans."</p> }.into_any()
                }
                Some(list) => view! {
                    <ul class="rows disc-schedule-list">
                        {list.into_iter().map(|s| {
                            let (t, r) = (s.clone(), s.clone());
                            let next = s.next_run_ms.filter(|_| s.enabled).map(|ms| format!("next {}", browser::local_time(ms)));
                            let who = s.email.clone().filter(|_| !s.mine);
                            view! {
                                <li class="row">
                                    <span class="mono">{s.targets.clone()}</span>
                                    <span class="muted small">
                                        {disc::every_text(s.every_minutes)}
                                        {next.map(|n| format!(" \u{b7} {n}"))}
                                        {who.map(|w| format!(" \u{b7} {w}"))}
                                        {(!s.enabled).then_some(" \u{b7} paused")}
                                    </span>
                                    <span class="spacer"></span>
                                    <button type="button" class="secondary small" on:click=move |_| toggle(t.clone())>
                                        {if s.enabled { "Pause" } else { "Resume" }}
                                    </button>
                                    <button type="button" class="link danger" on:click=move |_| remove(r.clone())>"Remove"</button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }
                .into_any(),
            }}
        </section>
    }
}

// ----- Add as host -----

/// The places a new host can go: (value, label) of every workspace and
/// folder; the value is `ws` or `ws/folder`.
fn places(ctx: Ctx) -> Vec<(String, String)> {
    ctx.with_vault(|v| {
        let mut out = Vec::new();
        for w in &v.workspaces {
            let name = w.name().to_string();
            out.push((w.id().0.to_string(), name.clone()));
            for (f, path) in folder_paths(w, None) {
                out.push((
                    format!("{}/{}", w.id().0, f.0),
                    format!("{name} \u{203a} {}", path.replace(" / ", " \u{203a} ")),
                ));
            }
        }
        out
    })
    .unwrap_or_default()
}

fn place_value(dest: Dest) -> String {
    match dest.folder {
        Some(f) => format!("{}/{}", dest.ws.0, f.0),
        None => dest.ws.0.to_string(),
    }
}

fn parse_place(v: &str) -> Option<Dest> {
    let (ws, folder) = match v.split_once('/') {
        Some((w, f)) => (w, Some(f)),
        None => (v, None),
    };
    Some(Dest {
        ws: WorkspaceId(ws.parse().ok()?),
        folder: match folder {
            Some(f) => Some(FolderId(f.parse().ok()?)),
            None => None,
        },
    })
}

/// Add as host: the device becomes a host in the person's vault (made
/// here, encrypted in the tab), then Connect opens it.
#[component]
pub(crate) fn AddDeviceDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::AddDevice;
    let Some(adding) = ctx.disc.adding.get_untracked() else {
        return crate::editors::locked(me);
    };
    let dev = adding.item.dev.clone();
    let dest = ctx.disc.open.get_untracked().or_else(|| {
        ctx.workspace
            .get_untracked()
            .map(|ws| Dest { ws, folder: None })
    });
    let Some(dest) = dest else {
        return crate::editors::locked(me);
    };
    let name = RwSignal::new(dev.title());
    let protocol = RwSignal::new(
        adding
            .connect
            .map(|k| k.protocol())
            .unwrap_or_else(|| disc::suggested_protocol(&dev.open_ports)),
    );
    let port = RwSignal::new(String::new());
    let place = RwSignal::new(place_value(dest));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let save = move || {
        if busy.get_untracked() {
            return;
        }
        error.set(None);
        let Some(to) = parse_place(&place.get_untracked()) else {
            return error.set(Some("Choose where the host goes.".into()));
        };
        let port_text = port.get_untracked();
        let port_num = match port_text.trim() {
            "" => None,
            p => match p.parse::<u16>() {
                Ok(n) if n > 0 => Some(n),
                _ => return error.set(Some("The port is a number from 1 to 65535.".into())),
            },
        };
        let proto = protocol.get_untracked();
        let host = ctx
            .with_workspace(to.ws, |w| {
                disc::host_from_device(
                    &dev,
                    &name.get_untracked(),
                    proto,
                    port_num,
                    to.ws,
                    to.folder,
                    &w.snapshot(),
                )
            })
            .flatten();
        let Some(host) = host else {
            return error.set(Some("That workspace is not open.".into()));
        };
        let id = host.id;
        let connect = adding.connect;
        busy.set(true);
        ctx.change(Change::Host(Box::new(host)), move |r| {
            let _ = busy.try_set(false);
            match r {
                Ok(()) => {
                    ctx.close(me);
                    ctx.disc.adding.set(None);
                    ctx.note.set(Some("Host added".into()));
                    if let Some(k) = connect {
                        open_session(ctx, to.ws, id, k);
                    }
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    let protocols = [
        Protocol::Ssh,
        Protocol::Telnet,
        Protocol::Rdp,
        Protocol::Vnc,
    ];
    let body = view! {
        <label class="field">
            <span class="caption">"Name"</span>
            <input
                id="add-device-name"
                type="text"
                prop:value=move || name.get()
                on:input=move |ev| name.set(event_target_value(&ev))
            />
        </label>
        <div class="row2">
            <label class="field">
                <span class="caption">"Protocol"</span>
                <select
                    id="add-device-protocol"
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        if let Some(p) = protocols.into_iter().find(|p| opnterm_web_core::view::protocol_label(*p) == v) {
                            protocol.set(p);
                        }
                    }
                >
                    {protocols.into_iter().map(|p| {
                        let l = opnterm_web_core::view::protocol_label(p);
                        let sel = protocol.get_untracked() == p;
                        view! { <option value=l selected=sel>{l}</option> }
                    }).collect_view()}
                </select>
            </label>
            <label class="field">
                <span class="caption">"Port"</span>
                <input
                    id="add-device-port"
                    type="text"
                    inputmode="numeric"
                    placeholder=move || protocol.get().default_port().map(|p| p.to_string()).unwrap_or_default()
                    prop:value=move || port.get()
                    on:input=move |ev| port.set(event_target_value(&ev))
                />
            </label>
        </div>
        <label class="field">
            <span class="caption">"Where"</span>
            <select id="add-device-place" on:change=move |ev| place.set(event_target_value(&ev))>
                {places(ctx).into_iter().map(|(v, l)| {
                    let sel = v == place.get_untracked();
                    view! { <option value=v selected=sel>{l}</option> }
                }).collect_view()}
            </select>
        </label>
        <p class="muted small">
            "The host is saved in your vault, encrypted in this tab. It takes the folder\u{2019}s settings (credential, jump host and so on)."
        </p>
    };
    let label = if adding.connect.is_some() {
        "Add and connect"
    } else {
        "Add host"
    };
    modal(Parts {
        title: Signal::derive(|| "Add as host".to_string()),
        subtitle: Some(Signal::derive(move || adding.item.wire.addr.clone())),
        tabs: None,
        actions: None,
        width: 480,
        class: "add-device",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((Signal::derive(move || label.to_string()), busy.into())),
        on_save: Rc::new(save),
        on_close: Rc::new(move || {
            ctx.close(me);
            ctx.disc.adding.set(None);
        }),
        fixed: false,
    })
    .into_any()
}

/// The map's device `mac`: chosen in the table, when the table has it.
pub(crate) fn select_mac(ctx: Ctx, mac: &str) {
    let d = ctx.disc;
    let mac = mac.to_ascii_lowercase();
    let addr = d.items.with_untracked(|items| {
        items
            .iter()
            .find(|i| {
                i.dev.mac.as_deref().map(str::to_ascii_lowercase).as_deref() == Some(mac.as_str())
            })
            .map(|i| i.dev.ip().to_string())
    });
    match addr {
        Some(a) => {
            d.selected.set(Some(a));
            d.view.set("devices".into());
        }
        None => ctx.note.set(Some(format!(
            "{mac} is not in the table shown: show its network first"
        ))),
    }
}
