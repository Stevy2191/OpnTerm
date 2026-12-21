// SPDX-License-Identifier: GPL-3.0-or-later
//! The Discovery tab: scan networks for devices and act on them.
//!
//! - **Scan setup** at the top: this computer's networks (picked from a
//!   list), typed addresses, subnets and ranges, saved address lists, the
//!   ports to try (the useful ones or your own list), SNMP (off unless turned on,
//!   with its community masked and never saved) and the parallel limit.
//! - **Table**: devices stream in as they answer and fill in as names
//!   arrive. Columns can be chosen and reordered (remembered in the
//!   settings), any column sorts (the IP numerically), and a filter box
//!   narrows the list. It is a `uniform_list` with fixed column widths, and
//!   is rebuilt at most every [`REBUILD_EVERY`], like the Dashboard.
//! - **Details** of the selected device: its type and OS with what decided
//!   them, every name with its source, open ports, Bonjour services, UPnP,
//!   NetBIOS, SNMP, banners (SSH, web), MAC and manufacturer, and a live
//!   ping readout.
//! - **Type** column and details: an icon, the type and the confidence,
//!   guessed by the rules in `opnterm-state` ([`opnterm_state::device_kind`]).
//!   The user can rename a device, change its type and keep notes about
//!   it (details or row menu); that wins everywhere, by MAC (or IP).
//! - **Remembered networks** ([`opnterm_state::inventory`]): a finished
//!   scan of one network this computer is on is saved to that network's
//!   device inventory, recognised by its subnet and gateway MAC. Rows get
//!   New, Changed and Gone badges, a bar above the table shows the network
//!   and a summary ("3 new, 1 gone"), and the details pane its history.
//!   The network can be renamed, and its history (or all of it) cleared.
//! - **Actions** (row menu and details buttons): Connect, Add as host,
//!   Open in browser, Copy IP / MAC, Wake-on-LAN, Rescan, Ping.
//! - **Export** of the filtered table to CSV or JSON.
//!
//! Scans run on the app's runtime through the installed [`ScannerHandle`];
//! the logic lives in `opnterm-state` ([`opnterm_state::discovery`]).
//! Remembered networks are kept in the device-local Discovery tables
//! (`opnterm_core::discovery_store`), read and written off the UI thread;
//! they are never synced, backed up or logged. The column choices and
//! saved address lists are kept in the settings.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::Ipv4Addr;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    UniformListScrollHandle, Window, anchored, canvas, deferred, div, prelude::FluentBuilder, px,
    relative, uniform_list,
};
use opnterm_core::discovery_store::{DiscoveryDb, NetworkRow};
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::Protocol;
use opnterm_core::words::THIS_COMPUTER_TITLE;
use opnterm_scan::{
    Community, Device, Interface, MacAddr, Network, ScanEvent, ScanOptions, Targets, interfaces,
    netinfo, reach,
};
use opnterm_state::device_kind::{DeviceId, DeviceKind, DeviceOverrides};
use opnterm_state::discovery::{
    Column, ConnectKind, DiscoveredDevice, DiscoveryPrefs, PARALLEL_RANGE, PortPreset,
    all_ports_confirm_text, all_ports_limit, apply_overrides, browser_urls, can_wake, connect_host,
    device_id, export_csv, export_file_name, export_json, host_from_device, is_all_ports,
    kind_text, mac_counts, parse_ports, parse_targets, port_list_text, rtt_text, service_name,
    suggested_protocol, time_text, view_rows,
};
use opnterm_state::inventory::{
    Change, DeviceStatus, Inventory, Remembered, ScanSummary, SeenNetwork, change_text,
    clean_user_name, gone_row, network_label, remember_scan, rows_of, save_devices, seen_text,
};
use opnterm_state::page;
use opnterm_state::ports::offers_text;
use opnterm_state::{AppData, TabId, Workbench, folder_choices, now_ms};

use crate::device_icons::device_icon;
use crate::dialogs::{ConfirmDialog, Dismissed, NameDialog};
use crate::modal::ModalLayer;
use crate::offload::{offload, spawn_async};
use crate::scan::{ScanHandle, ScannerHandle};
use crate::settings::AppSettings;
use crate::sidebar::SidebarEvent;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, disabled, dropdown, error_text,
    field, modal_footer, modal_panel, segment, segments, tooltip,
};

/// New results redraw the table at most this often.
const REBUILD_EVERY: Duration = Duration::from_millis(250);
/// Column choices are saved this long after the last change.
const SAVE_PREFS_AFTER: Duration = Duration::from_secs(2);
/// Table row height.
const ROW_H: f32 = 30.0;
/// The details pane's width.
const DETAILS_W: f32 = 340.0;
/// Continuous ping: one request this often, each waiting this long.
const PING_EVERY: Duration = Duration::from_secs(1);
const PING_TIMEOUT: Duration = Duration::from_millis(1000);
/// A continuous ping run stops by itself after this long.
const PING_MAX: Duration = Duration::from_secs(10 * 60);
/// Ping results kept for the readout.
const PING_KEPT: usize = 60;

/// Fixed column widths in points; the name takes what is left.
fn col_width(c: Column) -> Option<f32> {
    Some(match c {
        Column::Status => 18.0,
        Column::Type => 150.0,
        Column::Name => return None,
        Column::System => 150.0,
        Column::Ip => 118.0,
        Column::Group => 120.0,
        Column::Uptime => 84.0,
        Column::Mac => 136.0,
        Column::Vendor => 170.0,
        Column::Ports => 170.0,
        Column::Rtt => 74.0,
        Column::FirstSeen => 76.0,
        Column::LastSeen => 76.0,
    })
}
const NAME_MIN: f32 = 140.0;
const COL_GAP: f32 = 10.0;
/// The tick box column and the trailing "Saved" / "Add host" column.
const TICK_W: f32 = 18.0;
const ACTION_W: f32 = 74.0;

/// An action on a device.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Connect(ConnectKind),
    AddHost,
    Browse(String),
    CopyIp,
    CopyMac,
    Wake,
    Rescan,
    Ping,
    /// Give it a name of the user's own.
    Rename,
    /// Choose its type.
    ChangeType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    Columns,
    Saved,
    Connect,
    /// The details pane's type choice.
    Kind,
    /// "Add N hosts": where the ticked devices go.
    AddTo,
}

/// The live ping readout of the selected device.
struct PingWatch {
    addr: Ipv4Addr,
    /// A run stops by itself after [`PING_MAX`].
    started: Instant,
    /// Round-trip times in microseconds; `None` for no reply. Newest last.
    results: VecDeque<Option<u64>>,
    sent: u64,
    error: Option<String>,
    _task: Task<()>,
}

/// How a device of the last remembered scan compares with before.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Badge {
    /// Never seen on this network.
    New,
    /// Seen before; these changed.
    Changed(Vec<Change>),
    /// Remembered here, not found though the scan covered its address.
    Gone,
}

impl Badge {
    fn label(&self) -> &'static str {
        match self {
            Badge::New => "New",
            Badge::Changed(_) => "Changed",
            Badge::Gone => "Gone",
        }
    }
}

/// The networks the user typed in the target box: a network as it is, a
/// range or an address as the /24 holding its first address. Entries that
/// do not parse are left out.
fn typed_networks(text: &str) -> Vec<Network> {
    text.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|e| !e.trim().is_empty())
        .filter_map(|e| match Targets::parse(e) {
            Ok(Targets::Network(n)) => Some(n),
            Ok(Targets::Range(a, _) | Targets::Single(a)) => Network::new(a, 24),
            Err(_) => None,
        })
        .collect()
}

/// The network a scan of `scanned` ran on (loopback left out): the
/// attached subnet holding all its addresses, else the network the user
/// typed that holds them (the bool: this computer is not on it, it is
/// reached through a router). An error says why it cannot be remembered.
fn scan_network(
    scanned: &HashSet<Ipv4Addr>,
    interfaces: &[Interface],
    typed: &[Network],
) -> Result<(Network, bool), String> {
    let mut net: Option<(Network, bool)> = None;
    for a in scanned.iter().filter(|a| !a.is_loopback()) {
        let found = interfaces
            .iter()
            .filter(|i| i.network.contains(*a))
            .max_by_key(|i| i.network.prefix())
            .map(|i| (i.network, false))
            .or_else(|| {
                typed
                    .iter()
                    .filter(|n| n.contains(*a))
                    .max_by_key(|n| n.prefix())
                    .map(|n| (*n, true))
            });
        let Some(found) = found else {
            return Err(
                "Only scans of a network this computer is on, or one you typed, are \
                        remembered."
                    .into(),
            );
        };
        match net {
            Some(n) if n != found => {
                return Err("Scans of more than one network are not remembered.".into());
            }
            _ => net = Some(found),
        }
    }
    net.ok_or_else(|| {
        "Only scans of a network this computer is on, or one you typed, are remembered.".into()
    })
}

/// How the current or last scan went.
#[derive(Clone, Debug, Default)]
struct ScanState {
    done: usize,
    total: usize,
    /// Names are being looked up.
    naming: bool,
    /// How long the last finished scan took.
    took: Option<Duration>,
    stopped: bool,
}

pub struct DiscoveryView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    focus: FocusHandle,
    // Scan setup.
    interfaces: Vec<Interface>,
    /// The networks picked from the list (`192.168.1.0/24`).
    chosen: Vec<String>,
    targets: Entity<TextField>,
    custom_ports: Entity<TextField>,
    parallel: Entity<TextField>,
    snmp: bool,
    community: Entity<TextField>,
    /// The name field of "Save list", while it is shown.
    save_name: Option<Entity<TextField>>,
    setup_error: Option<String>,
    /// Where Add as host puts new hosts first.
    dest: Option<(WorkspaceId, Option<FolderId>)>,
    /// The devices ticked for "Add N hosts".
    ticked: HashSet<Ipv4Addr>,
    /// Addresses a saved host has already (refreshed when drawing).
    saved_addrs: HashSet<String>,
    // The scan.
    running: Option<ScanHandle>,
    scan_id: u64,
    started: Option<Instant>,
    state: ScanState,
    /// The addresses of the running scan.
    scanning: HashSet<Ipv4Addr>,
    /// Devices this scan added (removed again if the scan's final list
    /// leaves them out).
    added_now: HashSet<Ipv4Addr>,
    /// The user's names, types and notes for devices: from the remembered
    /// network's inventory, and for this session where none is.
    overrides: DeviceOverrides,
    // Remembered networks.
    /// Where the Discovery store is (`None`: a store in memory; nothing is
    /// remembered).
    db_path: Option<PathBuf>,
    /// The network the last finished scan was saved to, its subnet, and
    /// its device inventory.
    network: Option<(NetworkRow, Network, Inventory)>,
    /// The last saved scan's badges, and each device's key in the
    /// inventory, by address.
    badges: HashMap<Ipv4Addr, Badge>,
    keys: HashMap<Ipv4Addr, String>,
    scan_summary: Option<ScanSummary>,
    /// Why the last finished scan was not remembered.
    not_remembered: Option<String>,
    /// How many networks are remembered (`None`: not read yet).
    remembered: Option<usize>,
    /// A finished scan is being compared and saved.
    remembering: Option<Task<()>>,
    /// Editing the notes of a device: its address, the field, and whether
    /// the field still needs the focus.
    notes_edit: Option<(Ipv4Addr, Entity<TextField>, bool)>,
    /// The ports the running scan or rescan tries.
    probing: Vec<u16>,
    /// Renaming a device: its address, the name field, and whether the
    /// field still needs the focus.
    rename: Option<(Ipv4Addr, Entity<TextField>, bool)>,
    rename_sub: Option<Subscription>,
    notes: Vec<String>,
    // Devices and the table.
    devices: Vec<DiscoveredDevice>,
    index: HashMap<Ipv4Addr, usize>,
    rows: Rc<Vec<usize>>,
    filter: Entity<TextField>,
    prefs: DiscoveryPrefs,
    save_prefs: Option<Task<()>>,
    last_build: Instant,
    rebuild_task: Option<Task<()>>,
    selected: Option<Ipv4Addr>,
    menu: Option<Menu>,
    row_menu: Option<(Ipv4Addr, Point<Pixels>)>,
    scroll: UniformListScrollHandle,
    /// The device being rescanned (one at a time, within the parallel
    /// limit, and not during a scan).
    rescan: Option<(Ipv4Addr, ScanHandle)>,
    ping: Option<PingWatch>,
    /// What the setup would scan, worked out when the choice changes
    /// (never while drawing): the text, and a line saying how much and
    /// whether it can be reached (`true`: shown as a problem).
    summary_for: String,
    summary: Option<(String, bool)>,
    /// The Discovery tab is shown in some pane (continuous ping pauses
    /// while it is not).
    visible: bool,
    tab: TabId,
    /// What the last action did (`true`: an error).
    note: Option<(String, bool)>,
    dialog_sub: Option<Subscription>,
    /// The table's width at the last layout (0 before the first).
    list_width: Rc<Cell<f32>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for DiscoveryView {}

/// The chosen columns that fit `width`: the last optional ones are left
/// out until the rest fit; status, name and IP address always stay.
fn fit_columns(chosen: &[Column], width: f32) -> Vec<Column> {
    let need = |cols: &[Column]| -> f32 {
        let fixed: f32 = cols.iter().filter_map(|c| col_width(*c)).sum();
        let name = if cols.contains(&Column::Name) {
            NAME_MIN
        } else {
            0.0
        };
        fixed
            + name
            + COL_GAP * cols.len().saturating_sub(1) as f32
            + 24.0
            + TICK_W
            + ACTION_W
            + 2.0 * COL_GAP
    };
    let mut cols = chosen.to_vec();
    while width > 0.0 && need(&cols) > width {
        let Some(i) = cols
            .iter()
            .rposition(|c| !matches!(c, Column::Status | Column::Name | Column::Ip))
        else {
            break;
        };
        cols.remove(i);
    }
    cols
}

impl Focusable for DiscoveryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiscoveryView {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workbench: Entity<Workbench>,
        tab: TabId,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = AppSettings::get(cx).discovery;
        let interfaces = interfaces();
        // The first interface's subnet (usually Wi-Fi or Ethernet).
        let chosen: Vec<String> = interfaces
            .iter()
            .find(|i| i.network.prefix() >= 16)
            .map(|i| i.network.to_string())
            .into_iter()
            .collect();
        let targets = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("More: 10.1.1.0/24, 10.1.2.1-10.1.2.254, 127.0.0.1")
        });
        let custom_ports = cx.new(|cx| {
            TextField::new(&prefs.custom_ports, cx)
                .mono()
                .placeholder("22, 80, 443, 8000-8100")
        });
        let parallel = cx.new(|cx| TextField::new(&prefs.parallel.to_string(), cx).mono());
        let community = cx.new(|cx| TextField::new("", cx).mono().masked().placeholder("public"));
        let filter = cx.new(|cx| {
            TextField::new("", cx).placeholder("Filter by name, address, MAC, maker, type or port")
        });
        let subs = vec![
            cx.subscribe(&targets, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.start(cx),
                TextFieldEvent::Cancel => {}
                TextFieldEvent::Changed => {
                    this.setup_error = None;
                    this.refresh_summary(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&custom_ports, |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Submit => this.start(cx),
                TextFieldEvent::Cancel => {}
                TextFieldEvent::Changed => {
                    let text = f.read(cx).text().to_string();
                    this.setup_error = None;
                    let mut p = this.prefs.clone();
                    match p.set_custom_ports(&text) {
                        Ok(()) => this.set_prefs(cx, |pr| *pr = p),
                        Err(e) => this.setup_error = Some(e),
                    }
                    this.refresh_summary(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&parallel, |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Submit => this.start(cx),
                TextFieldEvent::Cancel => {}
                TextFieldEvent::Changed => {
                    if let Ok(n) = f.read(cx).text().trim().parse::<u32>()
                        && PARALLEL_RANGE.contains(&n)
                    {
                        this.set_prefs(cx, |p| p.parallel = n);
                    }
                }
            }),
            cx.subscribe(&community, |this: &mut Self, _, ev, cx| {
                if let TextFieldEvent::Submit = ev {
                    this.start(cx)
                }
            }),
            cx.subscribe(&filter, |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Cancel => f.update(cx, |f, cx| f.set_text("", cx)),
                _ => this.rebuild(cx),
            }),
            cx.observe(&workbench, |this: &mut Self, wb, cx| {
                let shown = wb.read(cx).is_shown(this.tab);
                if shown != this.visible {
                    this.visible = shown;
                    // Shown again: the networks may have changed.
                    if shown && this.running.is_none() {
                        this.reload_interfaces();
                        this.summary = None;
                        this.refresh_summary(cx);
                    }
                    cx.notify();
                }
            }),
        ];
        let visible = workbench.read(cx).is_shown(tab);
        let db_path = data.read(cx).store().discovery_path();
        let mut view = DiscoveryView {
            data,
            modals,
            focus: cx.focus_handle(),
            interfaces,
            chosen,
            targets,
            custom_ports,
            parallel,
            snmp: false,
            community,
            save_name: None,
            setup_error: None,
            dest: None,
            ticked: HashSet::new(),
            saved_addrs: HashSet::new(),
            running: None,
            scan_id: 0,
            started: None,
            state: ScanState::default(),
            scanning: HashSet::new(),
            added_now: HashSet::new(),
            overrides: DeviceOverrides::default(),
            db_path,
            network: None,
            badges: HashMap::new(),
            keys: HashMap::new(),
            scan_summary: None,
            not_remembered: None,
            remembered: None,
            remembering: None,
            notes_edit: None,
            probing: Vec::new(),
            rename: None,
            rename_sub: None,
            notes: Vec::new(),
            devices: Vec::new(),
            index: HashMap::new(),
            rows: Rc::new(Vec::new()),
            filter,
            prefs,
            save_prefs: None,
            last_build: Instant::now(),
            rebuild_task: None,
            selected: None,
            menu: None,
            row_menu: None,
            scroll: UniformListScrollHandle::new(),
            rescan: None,
            ping: None,
            summary_for: String::new(),
            summary: None,
            visible,
            tab,
            note: None,
            dialog_sub: None,
            list_width: Rc::new(Cell::new(0.0)),
            _subs: subs,
        };
        view.refresh_summary(cx);
        view.count_networks(cx);
        view
    }

    /// The vaults were locked: scans, rescans and continuous ping stop.
    pub fn on_lock(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        self.rescan = None;
        self.ping = None;
        cx.notify();
    }

    /// Reads this computer's networks again (they change when Wi-Fi or a
    /// VPN does); chosen networks that are gone are unticked.
    fn reload_interfaces(&mut self) {
        self.interfaces = interfaces();
        let nets: Vec<String> = self
            .interfaces
            .iter()
            .map(|i| i.network.to_string())
            .collect();
        self.chosen.retain(|n| nets.contains(n));
    }

    /// Works out what the setup would scan, for the line under it. Only
    /// when the choice changes, so drawing never parses or asks the system.
    fn refresh_summary(&mut self, cx: &App) {
        let current = self.targets_text(cx);
        let key = format!(
            "{current}|{:?}|{}",
            self.prefs.ports, self.prefs.custom_ports
        );
        if key == self.summary_for && self.summary.is_some() {
            return;
        }
        self.summary_for = key;
        self.summary = match parse_targets(&current) {
            Ok(t) => {
                let count = match t.len() {
                    1 => "1 address".to_string(),
                    n => format!("{n} addresses"),
                };
                let ports = self.ports(cx);
                let many = ports.as_ref().is_ok_and(|p| p.len() > 10);
                let ports = match ports {
                    Ok(p) if p.len() == 1 => format!("1 port ({})", port_list_text(&p)),
                    Ok(p) if p.len() <= 6 => {
                        format!("{} ports ({})", p.len(), port_list_text(&p))
                    }
                    Ok(p) => format!("{} ports", p.len()),
                    Err(_) => "no ports".to_string(),
                };
                let slow = if many && t.len() > 64 {
                    " Many ports on many addresses take longer."
                } else {
                    ""
                };
                // Loopback addresses are this computer; the reach of the
                // first other address says more.
                let (reach_text, ok) = match t.iter().find(|a| !a.is_loopback()) {
                    Some(a) => {
                        let r = reach(*a, &self.interfaces);
                        (r.describe(&a.to_string()), r.reachable())
                    }
                    None => (
                        format!("{} is {}.", t[0], opnterm_core::words::THIS_COMPUTER),
                        true,
                    ),
                };
                Some((format!("{count}, {ports} each. {reach_text}{slow}"), !ok))
            }
            Err(_) if current.trim().is_empty() => None,
            Err(e) => Some((e, false)),
        };
    }

    /// Where Add as host puts new hosts first ("Scan network…" on a
    /// folder).
    pub fn set_destination(
        &mut self,
        dest: Option<(WorkspaceId, Option<FolderId>)>,
        cx: &mut Context<Self>,
    ) {
        if dest.is_some() {
            self.dest = dest;
            cx.notify();
        }
    }

    /// Focuses the filter field.
    pub fn focus_filter(&self, window: &mut Window, cx: &mut App) {
        self.filter.update(cx, |f, cx| f.focus(window, cx));
    }

    // --- Setup --------------------------------------------------------

    /// What to scan, as text: the picked networks and the typed entries.
    fn targets_text(&self, cx: &App) -> String {
        let typed = self.targets.read(cx).text().trim().to_string();
        let mut parts = self.chosen.clone();
        if !typed.is_empty() {
            parts.push(typed);
        }
        parts.join(", ")
    }

    fn ports(&self, cx: &App) -> Result<Vec<u16>, String> {
        match self.prefs.ports.ports() {
            Some(p) => Ok(p),
            None => parse_ports(self.custom_ports.read(cx).text()),
        }
    }

    /// Picks a port preset; Custom starts from the ports chosen before,
    /// when its own list is empty.
    fn choose_ports(&mut self, p: PortPreset, cx: &mut Context<Self>) {
        self.setup_error = None;
        if p == PortPreset::Custom
            && self.prefs.ports != PortPreset::Custom
            && self.custom_ports.read(cx).text().trim().is_empty()
            && let Ok(current) = self.ports(cx)
        {
            let text = current
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            // Saved to the prefs by the field's Changed event.
            self.custom_ports.update(cx, |f, cx| f.set_text(&text, cx));
        }
        self.set_prefs(cx, |pr| pr.ports = p);
        self.refresh_summary(cx);
    }

    fn options(&self, cx: &App) -> Result<ScanOptions, String> {
        let ports = self.ports(cx)?;
        let parallel = self.parallel.read(cx).text().trim().parse::<u32>().ok();
        let parallel = match parallel {
            Some(n) if PARALLEL_RANGE.contains(&n) => n,
            _ => {
                return Err(format!(
                    "Parallel connections: enter a number from {} to {}.",
                    PARALLEL_RANGE.start(),
                    PARALLEL_RANGE.end()
                ));
            }
        };
        let community = self.community.read(cx).text().trim().to_string();
        let opts = ScanOptions {
            concurrency: parallel as usize,
            snmp: self.snmp.then(|| {
                Community(if community.is_empty() {
                    "public".into()
                } else {
                    community
                })
            }),
            ..ScanOptions::default()
        };
        // The default list is looked at in two steps; the user's own ports
        // are the only ones tried, on every address.
        Ok(if self.prefs.ports == PortPreset::Custom {
            opts.with_ports(ports)
        } else {
            opts
        })
    }

    fn scanner(&mut self, cx: &mut Context<Self>) -> Option<ScannerHandle> {
        let s = cx.try_global::<ScannerHandle>().cloned();
        if s.is_none() {
            self.setup_error = Some("Scanning is not available in this build.".into());
            cx.notify();
        }
        s
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.start_confirmed(false, cx);
    }

    /// Starts the scan. An All ports scan covers at most
    /// [`ALL_PORTS_MAX_ADDRESSES`] addresses and first asks (`confirmed`:
    /// it has been asked).
    fn start_confirmed(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        // A rescan would add to the scan's parallel limit.
        self.rescan = None;
        // The networks may have changed since the tab opened.
        self.reload_interfaces();
        self.summary = None;
        self.refresh_summary(cx);
        let addrs = match parse_targets(&self.targets_text(cx)) {
            Ok(a) => a,
            Err(e) => {
                self.setup_error = Some(e);
                cx.notify();
                return;
            }
        };
        let opts = match self.options(cx) {
            Ok(o) => o,
            Err(e) => {
                self.setup_error = Some(e);
                cx.notify();
                return;
            }
        };
        if is_all_ports(&opts.ports) {
            if let Err(e) = all_ports_limit(addrs.len(), &opts.ports) {
                self.setup_error = Some(e);
                cx.notify();
                return;
            }
            if !confirmed {
                let view = cx.weak_entity();
                let dialog = cx.new(|cx| {
                    ConfirmDialog::new(
                        "Scan all ports?",
                        all_ports_confirm_text(addrs.len(), opts.concurrency as u32),
                        "Scan",
                        move |cx| {
                            let _ = view.update(cx, |v, cx| v.start_confirmed(true, cx));
                            Ok(())
                        },
                        cx,
                    )
                    .safe()
                });
                self.modals.update(cx, |m, cx| m.show(dialog, cx));
                return;
            }
        }
        let Some(scanner) = self.scanner(cx) else {
            return;
        };
        if !self.prefs.keep_results {
            self.clear(cx);
        }
        self.probing = opts.ports.clone();
        self.setup_error = None;
        self.notes.clear();
        self.badges.clear();
        self.scan_summary = None;
        self.not_remembered = None;
        self.remembering = None;
        self.state = ScanState {
            total: addrs.len(),
            ..ScanState::default()
        };
        self.scanning = addrs.iter().copied().collect();
        self.added_now.clear();
        self.started = Some(Instant::now());
        self.scan_id += 1;
        let id = self.scan_id;
        let this = cx.weak_entity();
        let inner = scanner.0.start(
            addrs,
            opts,
            cx,
            Box::new(move |ev, cx| {
                let _ = this.update(cx, |v: &mut DiscoveryView, cx| {
                    if v.scan_id == id && v.running.is_some() {
                        v.on_event(ev, cx)
                    }
                });
            }),
        );
        let handle = ScanHandle::new(move || {
            drop(inner);
        });
        self.running = Some(handle);
        cx.notify();
    }

    /// Empties the table, the details and the scan's results. Remembered
    /// networks and the user's names, types and notes stay.
    fn clear(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        self.rescan = None;
        self.ping = None;
        self.devices.clear();
        self.index.clear();
        self.selected = None;
        self.menu = None;
        self.row_menu = None;
        self.rename = None;
        self.rename_sub = None;
        self.notes_edit = None;
        self.network = None;
        self.badges.clear();
        self.keys.clear();
        self.scan_summary = None;
        self.not_remembered = None;
        self.remembering = None;
        self.notes.clear();
        self.scanning.clear();
        self.added_now.clear();
        self.started = None;
        self.state = ScanState::default();
        self.rebuild(cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.running.take().is_some() {
            self.state.naming = false;
            self.state.stopped = true;
            self.scanning.clear();
            cx.notify();
        }
    }

    fn on_event(&mut self, ev: ScanEvent, cx: &mut Context<Self>) {
        let now = now_ms();
        match ev {
            ScanEvent::Progress { done, total } => {
                self.state.done = done;
                self.state.total = total;
            }
            // Not drawn yet.
            ScanEvent::Checked(_) | ScanEvent::Ports { .. } | ScanEvent::Asked { .. } => {}
            ScanEvent::Answered(d) => {
                let addr = d.addr;
                if self.upsert(*d, now, false) {
                    self.added_now.insert(addr);
                }
            }
            ScanEvent::Found { devices } => {
                self.state.done = self.state.total;
                self.state.naming = true;
                self.settle(devices, now);
            }
            ScanEvent::Updated(d) => {
                self.upsert(*d, now, true);
            }
            ScanEvent::Finished {
                devices,
                ping_available,
                refusals_ignored,
            } => {
                self.settle(devices, now);
                self.running = None;
                self.state.naming = false;
                self.state.done = self.state.total;
                self.state.took = self.started.map(|s| s.elapsed());
                let scanned = std::mem::take(&mut self.scanning);
                self.remember(scanned, cx);
                if !ping_available {
                    self.notes.push(
                        "Ping is not available here, so only ports were checked. Devices \
                         that answer nothing but ping were not found."
                            .into(),
                    );
                }
                if refusals_ignored {
                    self.notes.push(
                        "Almost every address refused connections, which usually means a \
                         firewall answers for them. Only devices with an open port or that \
                         answered ping are listed."
                            .into(),
                    );
                }
            }
        }
        self.request_rebuild(cx);
    }

    /// The scan's list of devices: they are brought up to date; scanned
    /// addresses missing from it no longer answer (or go, if this scan
    /// added them).
    fn settle(&mut self, devices: Vec<Device>, now: i64) {
        let found: HashSet<Ipv4Addr> = devices.iter().map(|d| d.addr).collect();
        for d in devices {
            self.upsert(d, now, true);
        }
        let gone: Vec<Ipv4Addr> = self
            .devices
            .iter()
            .map(|d| d.ip())
            .filter(|a| self.scanning.contains(a) && !found.contains(a))
            .collect();
        let mut removed = false;
        for a in gone {
            if self.added_now.contains(&a) {
                removed = true;
                self.devices.retain(|d| d.ip() != a);
            } else if let Some(&i) = self.index.get(&a) {
                self.devices[i].answering = false;
            }
        }
        if removed {
            self.reindex();
        }
    }

    fn reindex(&mut self) {
        self.index = self
            .devices
            .iter()
            .enumerate()
            .map(|(i, d)| (d.ip(), i))
            .collect();
    }

    /// Adds or updates a device; true when it is new. Its type is guessed
    /// again (when its signals changed); the user's names and types are
    /// applied at the next rebuild. `complete`: the report has the result
    /// of every port tried (not one from the middle of the sweep).
    fn upsert(&mut self, d: Device, now: i64, complete: bool) -> bool {
        let probed: &[u16] = if complete { &self.probing } else { &[] };
        let mut d = opnterm_discovery::discovery::from_scan(d, now, probed);
        match self.index.get(&d.ip()) {
            Some(&i) => {
                self.devices[i].merge(d, now);
                false
            }
            None => {
                d.refresh_guess();
                self.index.insert(d.ip(), self.devices.len());
                self.devices.push(d);
                true
            }
        }
    }

    /// Sets (or clears) the user's name or type for a device.
    fn set_override(
        &mut self,
        addr: Ipv4Addr,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut DeviceOverrides, DeviceId),
    ) {
        let Some(&i) = self.index.get(&addr) else {
            return;
        };
        let counts = mac_counts(&self.devices);
        f(&mut self.overrides, device_id(&self.devices[i], &counts));
        // Applied to every device in `rebuild`.
        self.rebuild(cx);
        self.save_overrides(cx);
    }

    fn set_kind(&mut self, addr: Ipv4Addr, kind: Option<DeviceKind>, cx: &mut Context<Self>) {
        self.menu = None;
        self.set_override(addr, cx, |o, id| o.set_kind(id, kind));
    }

    /// Shows the name field for `addr`, filled with its current name.
    fn start_rename(&mut self, addr: Ipv4Addr, cx: &mut Context<Self>) {
        let Some(d) = self.device(addr) else {
            return;
        };
        let current = d.display_name().unwrap_or_default().to_string();
        let found = d.name.clone().unwrap_or_else(|| addr.to_string());
        let field = cx.new(|cx| TextField::new(&current, cx).placeholder(found));
        self.rename_sub = Some(
            cx.subscribe(&field, move |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Submit => {
                    let name = f.read(cx).text().to_string();
                    this.finish_rename(addr, Some(name), cx);
                }
                TextFieldEvent::Cancel => this.finish_rename(addr, None, cx),
                TextFieldEvent::Changed => {}
            }),
        );
        self.rename = Some((addr, field, true));
        cx.notify();
    }

    /// Saves the typed name (blank: back to the name found), or with `None`
    /// just closes the field.
    fn finish_rename(&mut self, addr: Ipv4Addr, name: Option<String>, cx: &mut Context<Self>) {
        self.rename = None;
        self.rename_sub = None;
        if let Some(name) = name {
            self.set_override(addr, cx, |o, id| o.set_name(id, Some(&name)));
        }
        cx.notify();
    }

    // --- Remembered networks -----------------------------------------

    /// Runs `job` on the Discovery store off the UI thread, then `done`
    /// with its result here. Nothing runs without a store on disk.
    fn with_db<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&DiscoveryDb) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) -> Option<Task<()>> {
        let path = self.db_path.clone()?;
        let rx = offload(cx, move || {
            let db = DiscoveryDb::open(&path).map_err(|e| e.to_string())?;
            job(&db)
        });
        Some(cx.spawn(async move |this, cx| {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("the Discovery store stopped unexpectedly".into()));
            let _ = this.update(cx, |v, cx| {
                done(v, result, cx);
                cx.notify();
            });
        }))
    }

    /// [`Self::with_db`], left to finish (a small read or write).
    fn run_db<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&DiscoveryDb) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        if let Some(t) = self.with_db(cx, job, done) {
            t.detach();
        }
    }

    /// Reads how many networks are remembered, for the network bar.
    fn count_networks(&mut self, cx: &mut Context<Self>) {
        self.run_db(
            cx,
            |db| db.networks().map(|n| n.len()).map_err(|e| e.to_string()),
            |v, r, _| v.remembered = r.ok(),
        );
    }

    /// Saves a finished scan of `scanned` to its network's inventory, when
    /// it was one network this computer is on, and shows how it compares.
    fn remember(&mut self, scanned: HashSet<Ipv4Addr>, cx: &mut Context<Self>) {
        if self.db_path.is_none() {
            return;
        }
        let typed = typed_networks(&self.targets_text(cx));
        let (subnet, not_attached) = match scan_network(&scanned, &self.interfaces, &typed) {
            Ok(n) => n,
            Err(why) => {
                self.not_remembered = Some(why);
                return;
            }
        };
        // What this scan found (not rows from earlier scans or gone ones).
        let found: Vec<DiscoveredDevice> = self
            .devices
            .iter()
            .filter(|d| d.answering && scanned.contains(&d.ip()))
            .cloned()
            .collect();
        let ips: Vec<Ipv4Addr> = found.iter().map(DiscoveredDevice::ip).collect();
        let probed = self.probing.clone();
        let now = now_ms();
        let via = scanned
            .iter()
            .filter(|a| !a.is_loopback())
            .min()
            .copied()
            .unwrap_or(Ipv4Addr::UNSPECIFIED);
        self.remembering = self.with_db(
            cx,
            move |db| {
                // Runs system tools: the gateway, its MAC, the Wi-Fi name.
                let id = if not_attached {
                    netinfo::routed(subnet, via).ok_or_else(|| {
                        "the router this network is reached through could not be identified"
                            .to_string()
                    })?
                } else {
                    netinfo::current(subnet)
                        .ok_or_else(|| "this computer is no longer on that network".to_string())?
                };
                let subnet_text = id.subnet.to_string();
                let mac = id.gateway_mac.map(|m| m.to_string());
                let seen = SeenNetwork {
                    subnet: &subnet_text,
                    gateway_mac: mac.as_deref(),
                    wifi: id.wifi.as_deref(),
                };
                remember_scan(db, &seen, &found, |ip| scanned.contains(&ip), &probed, now)
                    .map_err(|e| e.to_string())
            },
            move |v, r, cx| {
                v.remembering = None;
                match r {
                    Ok(Some(r)) => v.remembered_scan(r, subnet, &ips, cx),
                    Ok(None) => {
                        v.not_remembered = Some(
                            "Another remembered network has the same addresses, and its \
                             router could not be identified this time, so this scan was not \
                             remembered."
                                .into(),
                        )
                    }
                    Err(e) => {
                        v.not_remembered = Some(format!("This scan was not remembered: {e}."))
                    }
                }
            },
        );
    }

    /// Shows a saved scan: badges, gone devices, and the user's names,
    /// types and notes from the inventory.
    fn remembered_scan(
        &mut self,
        r: Remembered,
        subnet: Network,
        ips: &[Ipv4Addr],
        cx: &mut Context<Self>,
    ) {
        let Remembered {
            network,
            inventory,
            report,
        } = r;
        self.badges.clear();
        self.keys.clear();
        for ((ip, status), key) in ips.iter().zip(&report.statuses).zip(&report.write) {
            self.keys.insert(*ip, key.clone());
            match status {
                DeviceStatus::New => {
                    self.badges.insert(*ip, Badge::New);
                }
                DeviceStatus::Changed(c) => {
                    self.badges.insert(*ip, Badge::Changed(c.clone()));
                }
                DeviceStatus::Known => {}
            }
        }
        let mut added = false;
        for g in &report.gone {
            let (Some(ip), Some(rec)) = (g.ip, inventory.get(&g.key)) else {
                continue;
            };
            match self.index.get(&ip) {
                // Its address answers as another device now: listed in
                // the summary only.
                Some(&i) if self.devices[i].answering => continue,
                Some(_) => {}
                None => {
                    self.index.insert(ip, self.devices.len());
                    self.devices.push(gone_row(rec, ip));
                    added = true;
                }
            }
            self.keys.insert(ip, g.key.clone());
            self.badges.insert(ip, Badge::Gone);
        }
        if added {
            self.reindex();
        }
        // The inventory's names, types and notes, with this session's own
        // edits (newer) on top.
        let mut o = inventory.overrides();
        for (k, v) in self.overrides.iter() {
            o.insert(k.clone(), v.clone());
        }
        self.overrides = o;
        let new_network = self
            .network
            .as_ref()
            .is_none_or(|(n, _, _)| n.id != network.id);
        self.scan_summary = Some(report.summary);
        self.network = Some((network, subnet, inventory));
        self.rebuild(cx);
        self.save_overrides(cx);
        if new_network {
            self.count_networks(cx);
        }
    }

    /// Saves the user's names, types and notes of the remembered network's
    /// devices to its inventory.
    fn save_overrides(&mut self, cx: &mut Context<Self>) {
        let Some((net, subnet, inv)) = self.network.as_mut() else {
            return;
        };
        // Only this network's devices: one from another network may show
        // the same MAC.
        let on_net: Vec<DiscoveredDevice> = self
            .devices
            .iter()
            .filter(|d| subnet.contains(d.ip()))
            .cloned()
            .collect();
        let keys = inv.take_overrides(&on_net, &self.overrides);
        if keys.is_empty() {
            return;
        }
        let rows = rows_of(inv, &keys);
        let id = net.id;
        self.run_db(
            cx,
            move |db| save_devices(db, id, &rows).map_err(|e| e.to_string()),
            |v, r, _| {
                if let Err(e) = r {
                    v.note = Some((format!("Could not save: {e}"), true));
                }
            },
        );
    }

    /// Asks for a new name for the remembered network.
    fn rename_network(&mut self, cx: &mut Context<Self>) {
        let Some((net, _, _)) = &self.network else {
            return;
        };
        let (id, current) = (net.id, net.name.clone().unwrap_or_default());
        let view = cx.weak_entity();
        let dialog = cx.new(|cx| {
            NameDialog::new(
                "Name this network",
                "Save",
                &current,
                move |name, cx| {
                    let name = clean_user_name(&name);
                    let _ = view.update(cx, |v, cx| {
                        let n = name.clone();
                        v.run_db(
                            cx,
                            move |db| {
                                db.rename_network(id, n.as_deref())
                                    .map_err(|e| e.to_string())
                            },
                            move |v, r, _| match r {
                                Ok(()) => {
                                    if let Some((net, _, _)) =
                                        v.network.as_mut().filter(|(n, _, _)| n.id == id)
                                    {
                                        net.name = name;
                                    }
                                }
                                Err(e) => v.note = Some((format!("Could not rename: {e}"), true)),
                            },
                        );
                    });
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(dialog, cx));
    }

    /// Asks, then forgets the remembered network (`all`: every network).
    fn confirm_forget(&mut self, all: bool, cx: &mut Context<Self>) {
        let current = self
            .network
            .as_ref()
            .map(|(n, _, _)| (n.id, network_label(n)));
        let (title, body, id) = match (all, current) {
            (false, Some((id, label))) => (
                "Forget this network?".to_string(),
                format!(
                    "OpnTerm forgets \u{201c}{label}\u{201d} and everything seen on it: its \
                     devices, their history, and your names, types and notes for them. This \
                     cannot be undone."
                ),
                Some(id),
            ),
            (false, None) => return,
            (true, _) => (
                "Forget every network?".to_string(),
                "OpnTerm forgets every remembered network and everything seen on them: \
                 devices, their history, and your names, types and notes for them. This \
                 cannot be undone."
                    .to_string(),
                None,
            ),
        };
        let view = cx.weak_entity();
        let dialog = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                if all { "Forget all" } else { "Forget" },
                move |cx| {
                    let _ = view.update(cx, |v, cx| v.forget(id, cx));
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(dialog, cx));
    }

    /// Forgets network `id` (`None`: all of them).
    fn forget(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        self.run_db(
            cx,
            move |db| {
                match id {
                    Some(id) => db.clear_network(id),
                    None => db.clear_all(),
                }
                .map_err(|e| e.to_string())
            },
            move |v, r, cx| match r {
                Ok(()) => {
                    let current = v.network.as_ref().map(|(n, _, _)| n.id);
                    if id.is_none() || id == current {
                        v.network = None;
                        v.badges.clear();
                        v.keys.clear();
                        v.scan_summary = None;
                        // Its names, types and notes are forgotten too.
                        v.overrides = DeviceOverrides::default();
                        v.rebuild(cx);
                    }
                    v.note = Some((
                        if id.is_some() {
                            "Forgot the network".to_string()
                        } else {
                            "Forgot every network".to_string()
                        },
                        false,
                    ));
                    v.count_networks(cx);
                }
                Err(e) => v.note = Some((format!("Could not forget: {e}"), true)),
            },
        );
    }

    /// Shows the notes field for `addr`, filled with its notes.
    fn start_notes(&mut self, addr: Ipv4Addr, cx: &mut Context<Self>) {
        let Some(d) = self.device(addr) else {
            return;
        };
        let current = d.user_notes.clone().unwrap_or_default();
        let field = cx.new(|cx| {
            TextField::new(&current, cx)
                .multiline()
                .placeholder("Where it is, who owns it, how to log in\u{2026}")
        });
        self.notes_edit = Some((addr, field, true));
        cx.notify();
    }

    /// Saves the typed notes (blank: none), or with `false` just closes the
    /// field.
    fn finish_notes(&mut self, save: bool, cx: &mut Context<Self>) {
        let Some((addr, field, _)) = self.notes_edit.take() else {
            return;
        };
        if save {
            let text = field.read(cx).text().to_string();
            self.set_override(addr, cx, |o, id| o.set_notes(id, Some(&text)));
        }
        cx.notify();
    }

    // --- Table --------------------------------------------------------

    /// Redraws soon, at most every [`REBUILD_EVERY`].
    fn request_rebuild(&mut self, cx: &mut Context<Self>) {
        if self.rebuild_task.is_some() {
            return;
        }
        let wait = REBUILD_EVERY.saturating_sub(self.last_build.elapsed());
        self.rebuild_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |v, cx| {
                v.rebuild_task = None;
                v.rebuild(cx);
            });
        }));
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.last_build = Instant::now();
        apply_overrides(&mut self.devices, &mut self.overrides);
        let filter = self.filter.read(cx).text().to_string();
        self.rows = Rc::new(view_rows(
            &self.devices,
            &filter,
            self.prefs.sort,
            self.prefs.descending,
        ));
        cx.notify();
    }

    /// Changes a choice: applied at once, saved a little later.
    fn set_prefs(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut DiscoveryPrefs)) {
        f(&mut self.prefs);
        self.rebuild(cx);
        self.save_prefs = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_PREFS_AFTER).await;
            let _ = this.update(cx, |v, cx| {
                let p = v.prefs.clone();
                AppSettings::update_quietly(cx, |s| s.discovery = p);
            });
        }));
    }

    fn device(&self, addr: Ipv4Addr) -> Option<&DiscoveredDevice> {
        self.index.get(&addr).and_then(|i| self.devices.get(*i))
    }

    fn select(&mut self, addr: Option<Ipv4Addr>, cx: &mut Context<Self>) {
        if self.selected != addr {
            self.selected = addr;
            self.rename = None;
            self.rename_sub = None;
            if self.menu == Some(Menu::Kind) {
                self.menu = None;
            }
            // Continuous ping follows the selection: it stops here.
            if self.ping.as_ref().is_some_and(|p| Some(p.addr) != addr) {
                self.ping = None;
            }
        }
        cx.notify();
    }

    // --- Actions ------------------------------------------------------

    fn act(&mut self, addr: Ipv4Addr, action: Action, cx: &mut Context<Self>) {
        self.row_menu = None;
        self.menu = None;
        let Some(d) = self.device(addr).cloned() else {
            return;
        };
        match action {
            Action::Connect(kind) => self.connect(&d, kind, cx),
            Action::AddHost => self.add_host(&d, suggested_protocol(&d.open_ports), None, cx),
            Action::Browse(url) => crate::settings::open_link(&url, cx),
            Action::CopyIp => {
                cx.write_to_clipboard(ClipboardItem::new_string(addr.to_string()));
                self.note = Some((format!("Copied {addr}."), false));
            }
            Action::CopyMac => {
                if let Some(m) = &d.mac {
                    cx.write_to_clipboard(ClipboardItem::new_string(m.clone()));
                    self.note = Some((format!("Copied {m}."), false));
                }
            }
            Action::Wake => self.wake(&d, cx),
            Action::Rescan => self.rescan(addr, cx),
            Action::Ping => {
                if self.ping.as_ref().is_some_and(|p| p.addr == addr) {
                    self.ping = None;
                } else {
                    self.selected = Some(addr);
                    self.start_ping(addr, cx);
                }
            }
            Action::Rename => {
                self.select(Some(addr), cx);
                self.start_rename(addr, cx);
            }
            Action::ChangeType => {
                self.select(Some(addr), cx);
                self.menu = Some(Menu::Kind);
            }
        }
        cx.notify();
    }

    /// The workspaces to look in: the destination's first, then every
    /// other unlocked one.
    fn workspaces(&self, cx: &App) -> Vec<WorkspaceId> {
        let data = self.data.read(cx);
        let mut out: Vec<WorkspaceId> = self
            .dest
            .map(|(w, _)| w)
            .filter(|w| data.is_unlocked(*w))
            .into_iter()
            .collect();
        for w in data.workspaces() {
            if data.is_unlocked(w.id) && !out.contains(&w.id) {
                out.push(w.id);
            }
        }
        out
    }

    /// Connects with a saved host that matches, else adds one first.
    fn connect(&mut self, d: &DiscoveredDevice, kind: ConnectKind, cx: &mut Context<Self>) {
        let found = self.workspaces(cx).into_iter().find_map(|w| {
            let snap = self.data.read(cx).snapshot(w)?;
            connect_host(d, kind, snap).map(|h| (w, h))
        });
        match found {
            Some((w, h)) => open_host(kind, w, h, cx),
            None => self.add_host(d, kind.protocol(), Some(kind), cx),
        }
    }

    fn add_host(
        &mut self,
        d: &DiscoveredDevice,
        protocol: Protocol,
        then: Option<ConnectKind>,
        cx: &mut Context<Self>,
    ) {
        let workspaces = self.workspaces(cx);
        if workspaces.is_empty() {
            self.note = Some(("Unlock a workspace to add hosts to it.".into(), true));
            cx.notify();
            return;
        }
        let dest = self
            .dest
            .filter(|(w, _)| workspaces.contains(w))
            .unwrap_or((workspaces[0], None));
        let data = self.data.clone();
        let device = d.clone();
        let dialog = cx.new(|cx| AddHostDialog::new(data, device, protocol, dest, then, cx));
        self.dialog_sub = Some(
            cx.subscribe(&dialog, |this: &mut Self, _, ev: &HostAdded, cx| {
                this.note = Some((ev.text.clone(), false));
                // New hosts from here go to the same place.
                this.dest = Some((ev.workspace, ev.folder));
                if let Some(kind) = ev.connect {
                    open_host(kind, ev.workspace, ev.host, cx);
                }
                cx.notify();
            }),
        );
        self.modals.update(cx, |m, cx| m.show(dialog, cx));
    }

    /// The addresses of the saved hosts of every unlocked workspace.
    fn refresh_saved(&mut self, cx: &App) {
        let data = self.data.read(cx);
        self.saved_addrs = data
            .workspaces()
            .iter()
            .filter_map(|w| data.snapshot(w.id))
            .flat_map(|snap| snap.hosts.iter().map(|h| h.address.clone()))
            .collect();
        // A device saved meanwhile is not ticked any more.
        let saved = &self.saved_addrs;
        self.ticked.retain(|a| !saved.contains(&a.to_string()));
    }

    /// Every place new hosts can go: each unlocked workspace and its folders.
    fn places(&self, cx: &App) -> Vec<((WorkspaceId, Option<FolderId>), String)> {
        let data = self.data.read(cx);
        let mut out = Vec::new();
        for w in data.workspaces() {
            let Some(snap) = data.snapshot(w.id) else {
                continue;
            };
            out.push(((w.id, None), w.name.clone()));
            for (f, path) in folder_choices(snap) {
                out.push(((w.id, Some(f)), format!("{} \u{203a} {path}", w.name)));
            }
        }
        out
    }

    /// Ticks or unticks a device (a saved one has no tick).
    fn toggle_tick(&mut self, addr: Ipv4Addr, cx: &mut Context<Self>) {
        if self.saved_addrs.contains(&addr.to_string()) {
            return;
        }
        if !self.ticked.remove(&addr) {
            self.ticked.insert(addr);
        }
        cx.notify();
    }

    /// The header's tick: every listed device that is not saved yet, or
    /// none when they are all ticked already.
    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        let open: Vec<Ipv4Addr> = self
            .rows
            .iter()
            .filter_map(|ix| self.devices.get(*ix))
            .map(|d| d.ip())
            .filter(|a| !self.saved_addrs.contains(&a.to_string()))
            .collect();
        if open.iter().all(|a| self.ticked.contains(a)) {
            for a in &open {
                self.ticked.remove(a);
            }
        } else {
            self.ticked.extend(open);
        }
        cx.notify();
    }

    /// "Add N hosts": the ticked devices become hosts in the chosen place,
    /// each once; saved ones are left out. They sync like any host.
    fn add_ticked(&mut self, cx: &mut Context<Self>) {
        let places = self.places(cx);
        let Some((ws, folder)) = self
            .dest
            .filter(|d| places.iter().any(|(p, _)| p == d))
            .or_else(|| places.first().map(|(p, _)| *p))
        else {
            self.note = Some(("Unlock a workspace to add hosts to it.".into(), true));
            cx.notify();
            return;
        };
        let found: Vec<opnterm_state::FoundDevice> = self
            .devices
            .iter()
            .filter(|d| self.ticked.contains(&d.ip()))
            .map(DiscoveredDevice::to_found)
            .collect();
        let r = self.data.update(cx, |d, cx| {
            let r = opnterm_state::add_found_hosts(d, ws, folder, &found);
            cx.notify();
            r
        });
        match r {
            Ok(added) => {
                let place = places
                    .iter()
                    .find(|(p, _)| *p == (ws, folder))
                    .map(|(_, l)| l.clone())
                    .unwrap_or_default();
                self.dest = Some((ws, folder));
                self.ticked.clear();
                let mut text = opnterm_state::added_text(added.added.len(), &place);
                if added.skipped > 0 {
                    text.push_str(&format!(" {} already saved.", added.skipped));
                }
                self.note = Some((text, false));
            }
            Err(e) => self.note = Some((format!("Could not add the hosts: {e}"), true)),
        }
        cx.notify();
    }

    /// The bar under the table once devices are ticked: how many, where
    /// they go, and "Add N hosts".
    fn render_add_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.ticked.is_empty() {
            return None;
        }
        let n = self.ticked.len();
        let places = self.places(cx);
        let dest = self
            .dest
            .filter(|d| places.iter().any(|(p, _)| p == d))
            .or_else(|| places.first().map(|(p, _)| *p));
        let label = places
            .iter()
            .find(|(p, _)| Some(*p) == dest)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| "No workspace".into());
        let this = cx.entity().downgrade();
        let items: Vec<DropdownItem> = places
            .into_iter()
            .map(|(place, text)| {
                let t = this.clone();
                DropdownItem::new(text, Some(place) == dest, move |_, _, cx| {
                    let _ = t.update(cx, |v, cx| {
                        v.dest = Some(place);
                        v.menu = None;
                        cx.notify();
                    });
                })
            })
            .collect();
        let (t, d) = (this.clone(), this.clone());
        let picker = div().w(px(260.0)).child(dropdown(
            "disc-add-to",
            label,
            self.menu == Some(Menu::AddTo),
            true,
            items,
            move |_, _, cx| {
                let _ = t.update(cx, |v, cx| {
                    v.menu = (v.menu != Some(Menu::AddTo)).then_some(Menu::AddTo);
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = d.update(cx, |v, cx| {
                    if v.menu == Some(Menu::AddTo) {
                        v.menu = None;
                        cx.notify();
                    }
                });
            },
            theme,
        ));
        Some(
            div()
                .flex()
                .flex_row()
                .flex_shrink_0()
                .items_center()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.bg_panel)
                .child(div().child(format!("{n} selected into")))
                .child(picker)
                .child(div().flex_1())
                .child(
                    button(
                        "disc-add-hosts",
                        if n == 1 {
                            "Add 1 host".to_string()
                        } else {
                            format!("Add {n} hosts")
                        },
                        ButtonKind::Primary,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.add_ticked(cx))),
                ),
        )
    }

    fn wake(&mut self, d: &DiscoveredDevice, cx: &mut Context<Self>) {
        let Some(mac) = d.mac.as_deref().and_then(|m| m.parse::<MacAddr>().ok()) else {
            return;
        };
        // The networks may have changed since the tab opened.
        self.reload_interfaces();
        self.refresh_summary(cx);
        let Some(broadcast) = opnterm_scan::wol::broadcast_for(d.ip(), &self.interfaces) else {
            self.note = Some((
                format!(
                    "Cannot wake {}: it is not on a directly attached network, and \
                     Wake-on-LAN packets do not cross routers.",
                    d.title()
                ),
                true,
            ));
            return;
        };
        let rx = spawn_async(cx, opnterm_scan::wol::wake(mac, broadcast));
        let name = d.title();
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await;
            let _ = this.update(cx, |v, cx| {
                v.note = Some(match r {
                    Ok(Ok(())) => (
                        format!("Sent a Wake-on-LAN packet to {name} ({mac}) via {broadcast}."),
                        false,
                    ),
                    Ok(Err(e)) => (format!("Could not send the Wake-on-LAN packet: {e}"), true),
                    Err(_) => ("Could not send the Wake-on-LAN packet.".into(), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn rescan(&mut self, addr: Ipv4Addr, cx: &mut Context<Self>) {
        // One at a time, and not during a scan: they share the parallel
        // limit.
        if self.running.is_some() {
            self.note = Some(("Wait for the scan to finish, then rescan.".into(), true));
            return;
        }
        if let Some((other, _)) = &self.rescan {
            if *other != addr {
                self.note = Some((
                    format!("Rescanning {other}; try again when it is done."),
                    true,
                ));
            }
            return;
        }
        let opts = match self.options(cx) {
            Ok(o) => o,
            Err(e) => {
                self.note = Some((e, true));
                return;
            }
        };
        self.probing = opts.ports.clone();
        let Some(scanner) = self.scanner(cx) else {
            return;
        };
        let this = cx.weak_entity();
        let handle = scanner.0.start(
            vec![addr],
            opts,
            cx,
            Box::new(move |ev, cx| {
                let _ = this.update(cx, |v: &mut DiscoveryView, cx| v.on_rescan(addr, ev, cx));
            }),
        );
        self.rescan = Some((addr, handle));
    }

    fn on_rescan(&mut self, addr: Ipv4Addr, ev: ScanEvent, cx: &mut Context<Self>) {
        if self.rescan.as_ref().is_none_or(|(a, _)| *a != addr) {
            return;
        }
        let now = now_ms();
        match ev {
            ScanEvent::Progress { .. }
            | ScanEvent::Checked(_)
            | ScanEvent::Ports { .. }
            | ScanEvent::Asked { .. } => {
                return;
            }
            ScanEvent::Answered(d) => {
                self.upsert(*d, now, false);
            }
            ScanEvent::Updated(d) => {
                self.upsert(*d, now, true);
            }
            ScanEvent::Found { devices } => {
                for d in devices {
                    self.upsert(d, now, true);
                }
            }
            ScanEvent::Finished { devices, .. } => {
                self.rescan = None;
                let answered = devices.iter().any(|d| d.addr == addr);
                for d in devices {
                    self.upsert(d, now, true);
                }
                if !answered && let Some(&i) = self.index.get(&addr) {
                    self.devices[i].answering = false;
                }
            }
        }
        self.request_rebuild(cx);
    }

    fn start_ping(&mut self, addr: Ipv4Addr, cx: &mut Context<Self>) {
        enum Next {
            Ping(async_channel::Receiver<std::io::Result<Option<Duration>>>),
            Wait,
            Stop,
        }
        let task = cx.spawn(async move |this, cx| {
            let mut seq: u16 = 0;
            loop {
                let next = this.update(cx, |v, cx| {
                    let Some(p) = v.ping.as_mut().filter(|p| p.addr == addr) else {
                        return Next::Stop;
                    };
                    if p.started.elapsed() >= PING_MAX {
                        p.error = Some("Ping stopped after 10 minutes.".into());
                        cx.notify();
                        return Next::Stop;
                    }
                    // Paused while the tab is not shown.
                    if !v.visible {
                        return Next::Wait;
                    }
                    Next::Ping(spawn_async(cx, opnterm_scan::ping(addr, seq, PING_TIMEOUT)))
                });
                let rx = match next {
                    Ok(Next::Ping(rx)) => rx,
                    Ok(Next::Wait) => {
                        cx.background_executor().timer(PING_EVERY).await;
                        continue;
                    }
                    Ok(Next::Stop) | Err(_) => break,
                };
                let r = rx.recv().await;
                let alive = this.update(cx, |v, cx| v.on_ping(addr, r.ok(), cx));
                if !matches!(alive, Ok(true)) {
                    break;
                }
                seq = seq.wrapping_add(1);
                cx.background_executor().timer(PING_EVERY).await;
            }
        });
        self.ping = Some(PingWatch {
            addr,
            started: Instant::now(),
            results: VecDeque::new(),
            sent: 0,
            error: None,
            _task: task,
        });
    }

    /// A ping result; false when pinging should stop.
    fn on_ping(
        &mut self,
        addr: Ipv4Addr,
        r: Option<std::io::Result<Option<Duration>>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(p) = self.ping.as_mut().filter(|p| p.addr == addr) else {
            return false;
        };
        p.sent += 1;
        match r {
            Some(Ok(rtt)) => {
                p.error = None;
                p.results
                    .push_back(rtt.map(|d| d.as_micros().min(u128::from(u64::MAX)) as u64));
                if p.results.len() > PING_KEPT {
                    p.results.pop_front();
                }
            }
            // Ping cannot work here: stop asking.
            Some(Err(e)) => {
                p.error = Some(format!("Ping is not available here ({e})."));
                cx.notify();
                return false;
            }
            None => p.error = Some("Ping stopped.".into()),
        }
        cx.notify();
        true
    }

    // --- Export -------------------------------------------------------

    fn export(&mut self, json: bool, cx: &mut Context<Self>) {
        let rows = self.rows.clone();
        if rows.is_empty() {
            return;
        }
        let text = if json {
            export_json(&self.devices, &rows)
        } else {
            export_csv(&self.devices, &rows, &self.prefs.visible())
        };
        let ext = if json { "json" } else { "csv" };
        let name = export_file_name(ext, now_ms());
        let Some(home) = opnterm_core::home_os()
            .map(PathBuf::from)
            .filter(|h| !h.as_os_str().is_empty() && h.is_dir())
        else {
            self.note = Some((
                "Could not export: there is no home folder to save into.".into(),
                true,
            ));
            cx.notify();
            return;
        };
        let rx = cx.prompt_for_new_path(&home, Some(&name));
        let count = rows.len();
        cx.spawn(async move |this, cx| {
            // `Ok(path)`: the user chose it (the panel asked about
            // replacing). `Err(dir)`: no save panel here (some Linux
            // desktops), so a new file in Downloads, else home.
            let target = match rx.await {
                Ok(Ok(Some(p))) => Ok(p),
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(_)) => {
                    let downloads = home.join("Downloads");
                    Err(if downloads.is_dir() { downloads } else { home })
                }
            };
            let Ok(write) = this.update(cx, |_, cx| {
                offload(cx, move || match target {
                    Ok(p) => std::fs::write(&p, &text).map(|()| p),
                    Err(dir) => write_new(&dir, &name, text.as_bytes()),
                })
            }) else {
                return;
            };
            let r = write.recv().await;
            let _ = this.update(cx, |v, cx| {
                let devices = if count == 1 {
                    "1 device".to_string()
                } else {
                    format!("{count} devices")
                };
                v.note = Some(match r {
                    Ok(Ok(path)) => (format!("Exported {devices} to {}.", path.display()), false),
                    Ok(Err(e)) => (format!("Could not export: {e}"), true),
                    Err(_) => ("Could not export.".into(), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn save_list(&mut self, cx: &mut Context<Self>) {
        let Some(field) = self.save_name.take() else {
            let field = cx.new(|cx| TextField::new("", cx).placeholder("Name of this list"));
            let sub = cx.subscribe(&field, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.save_list(cx),
                TextFieldEvent::Cancel => {
                    this.save_name = None;
                    cx.notify();
                }
                TextFieldEvent::Changed => {}
            });
            self._subs.push(sub);
            self.save_name = Some(field);
            cx.notify();
            return;
        };
        let name = field.read(cx).text().trim().to_string();
        let targets = self.targets_text(cx);
        if let Err(e) = parse_targets(&targets) {
            self.setup_error = Some(e);
            self.save_name = Some(field);
            cx.notify();
            return;
        }
        let mut prefs = self.prefs.clone();
        if let Err(e) = prefs.save_targets(&name, &targets) {
            self.setup_error = Some(e);
            self.save_name = Some(field);
            cx.notify();
            return;
        }
        self.setup_error = None;
        self.set_prefs(cx, |p| *p = prefs);
        self.note = Some((format!("Saved the list \u{201c}{name}\u{201d}."), false));
    }

    fn load_list(&mut self, targets: String, cx: &mut Context<Self>) {
        self.menu = None;
        self.chosen.clear();
        self.targets.update(cx, |f, cx| f.set_text(&targets, cx));
        self.setup_error = None;
        self.refresh_summary(cx);
        cx.notify();
    }
}

/// Writes `data` to a new file `name` in `dir`, never replacing one: when
/// the name is taken, `name-1.ext`, `name-2.ext` and so on.
fn write_new(dir: &std::path::Path, name: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (name, String::new()),
    };
    for n in 0..1000 {
        let file = if n == 0 {
            name.to_string()
        } else {
            format!("{stem}-{n}{ext}")
        };
        let path = dir.join(file);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(data)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "too many files with that name",
    ))
}

/// Opens a saved host's terminal or Files tab.
fn open_host(kind: ConnectKind, w: WorkspaceId, h: HostId, cx: &mut Context<DiscoveryView>) {
    cx.emit(match kind {
        ConnectKind::Files => SidebarEvent::OpenFiles(w, h),
        _ => SidebarEvent::OpenHost(w, h),
    });
}

/// The colour of a device's type icon.
fn kind_color(d: &DiscoveredDevice, theme: &Theme) -> Hsla {
    if d.kind_is_users() {
        theme.accent
    } else if d.kind() == DeviceKind::Unknown {
        theme.text_muted
    } else {
        theme.text
    }
}

// --- Drawing ------------------------------------------------------------

fn status_color(d: &DiscoveredDevice, theme: &Theme) -> Hsla {
    if !d.answering {
        theme.text_muted
    } else if d.arp_only {
        theme.warning
    } else {
        theme.success
    }
}

fn status_text(d: &DiscoveredDevice) -> &'static str {
    if !d.answering {
        "No answer in the last scan"
    } else if d.arp_only {
        "Answered only the neighbour table (ARP)"
    } else if d.ping {
        "Answered ping"
    } else {
        "Answered on a port"
    }
}

/// A New / Changed / Gone label.
fn badge_pill(b: &Badge, theme: &Theme) -> gpui::Div {
    let color = match b {
        Badge::New => theme.accent,
        Badge::Changed(_) => theme.warning,
        Badge::Gone => theme.text_muted,
    };
    div()
        .flex_shrink_0()
        .px(px(6.0))
        .rounded(px(4.0))
        .text_size(px(10.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(color)
        .bg(color.opacity(0.15))
        .child(b.label())
}

fn small(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    button(id, label, ButtonKind::Secondary, theme)
        .h(px(26.0))
        .px(px(10.0))
        .text_size(px(12.0))
}

fn cell(width: Option<f32>) -> gpui::Div {
    let d = div()
        .flex_shrink_0()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis();
    match width {
        Some(w) => d.w(px(w)),
        None => d.flex_1().min_w(px(NAME_MIN)),
    }
}

impl DiscoveryView {
    fn render_setup(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let running = self.running.is_some();
        // This computer's networks: pick any number.
        let mut nets = div().flex().flex_row().flex_wrap().gap(px(6.0));
        if self.interfaces.is_empty() {
            nets = nets.child(div().text_color(theme.warning).child(format!(
                "{THIS_COMPUTER_TITLE} has no network connection. You can still type addresses."
            )));
        }
        for (i, iface) in self.interfaces.iter().enumerate() {
            let net = iface.network.to_string();
            let on = self.chosen.contains(&net);
            nets = nets.child(
                checkbox(
                    ("disc-iface", i),
                    on,
                    true,
                    div().child(iface.label()),
                    theme,
                )
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(theme.bg_input)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.chosen.iter().position(|n| *n == net) {
                        this.chosen.remove(p);
                    } else {
                        this.chosen.push(net.clone());
                    }
                    this.setup_error = None;
                    this.refresh_summary(cx);
                    cx.notify();
                })),
            );
        }
        let this = cx.entity().downgrade();
        let saved_items: Vec<DropdownItem> = self
            .prefs
            .saved_targets
            .iter()
            .map(|s| {
                let (t, targets) = (this.clone(), s.targets.clone());
                DropdownItem::new(
                    format!("{} \u{2014} {}", s.name, s.targets),
                    false,
                    move |_, _, cx| {
                        let targets = targets.clone();
                        let _ = t.update(cx, |v, cx| v.load_list(targets, cx));
                    },
                )
            })
            .collect();
        let saved = if saved_items.is_empty() {
            None
        } else {
            let (t, d) = (this.clone(), this.clone());
            Some(div().w(px(170.0)).child(dropdown(
                "disc-saved",
                "Saved lists",
                self.menu == Some(Menu::Saved),
                !running,
                saved_items,
                move |_, _, cx| {
                    let _ = t.update(cx, |v, cx| {
                        v.menu = (v.menu != Some(Menu::Saved)).then_some(Menu::Saved);
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = d.update(cx, |v, cx| {
                        if v.menu == Some(Menu::Saved) {
                            v.menu = None;
                            cx.notify();
                        }
                    });
                },
                theme,
            )))
        };
        // A saved list matching what is chosen now can be forgotten.
        let current = self.targets_text(cx);
        let matching = self
            .prefs
            .saved_targets
            .iter()
            .find(|s| s.targets == current)
            .map(|s| s.name.clone());
        let mut list_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w_0().child(self.targets.clone()))
            .children(saved);
        if let Some(field) = &self.save_name {
            list_row = list_row
                .child(div().w(px(180.0)).child(field.clone()))
                .child(
                    small("disc-save-ok", "Save", theme)
                        .on_click(cx.listener(|this, _, _, cx| this.save_list(cx))),
                );
        } else if let Some(name) = matching {
            list_row = list_row.child(
                small("disc-forget", "Forget list", theme)
                    .tooltip(tooltip(format!(
                        "Forget the saved list \u{201c}{name}\u{201d}"
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let name = name.clone();
                        this.set_prefs(cx, |p| p.forget_targets(&name));
                    })),
            );
        } else {
            list_row = list_row.child(
                small("disc-save", "Save list\u{2026}", theme)
                    .on_click(cx.listener(|this, _, _, cx| this.save_list(cx))),
            );
        }

        // Ports, parallel connections, SNMP, Start / Stop.
        let mut presets = segments(theme).flex_none();
        for (i, p) in PortPreset::ALL.into_iter().enumerate() {
            let (label, tip) = (p.label().to_string(), p.tip());
            presets = presets.child(
                segment(("disc-ports", i), label, self.prefs.ports == p, true, theme)
                    .flex_none()
                    .tooltip(tooltip(tip))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_ports(p, cx))),
            );
        }
        let start = if running {
            button("disc-stop", "Stop", ButtonKind::Secondary, theme)
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else {
            button("disc-start", "Start scan", ButtonKind::Primary, theme)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        };
        let clear = button("disc-clear", "Clear", ButtonKind::Secondary, theme).tooltip(tooltip(
            "Empty the table. Remembered networks and your names, types and notes stay.",
        ));
        let clear = if running || self.devices.is_empty() {
            disabled(clear)
        } else {
            clear.on_click(cx.listener(|this, _, _, cx| this.clear(cx)))
        };
        let keep = checkbox(
            "disc-keep",
            self.prefs.keep_results,
            !running,
            div().child("Keep earlier results"),
            theme,
        )
        .tooltip(tooltip(
            "On: each scan adds to the devices already listed. Off: each scan starts with an \
             empty table.",
        ))
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_prefs(cx, |p| p.keep_results = !p.keep_results);
        }));
        let options = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .child(
                caption("Ports to check", theme)
                    .id("disc-ports-caption")
                    .tooltip(tooltip(
                        "Each address is pinged and these TCP ports are tried. A device that does \
                     not answer ping is still found when one of them answers, and the open ones \
                     are listed under Open ports. More ports make a slower scan.",
                    )),
            )
            .child(presets)
            .when(self.prefs.ports == PortPreset::Custom, |d| {
                d.child(div().w(px(220.0)).child(self.custom_ports.clone()))
            })
            .child(caption("Parallel", theme))
            .child(div().w(px(64.0)).child(self.parallel.clone()))
            .child(
                checkbox(
                    "disc-snmp",
                    self.snmp,
                    true,
                    div().child("Ask SNMP devices"),
                    theme,
                )
                .tooltip(tooltip(
                    "SNMP v2c sends the community in clear text to each device found, and to \
                     this computer's gateway for a subnet behind a router. It gives names, and \
                     MAC addresses across routers. It is used for this scan only and never \
                     saved.",
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.snmp = !this.snmp;
                    cx.notify();
                })),
            )
            .when(self.snmp, |d| {
                d.child(div().w(px(150.0)).child(self.community.clone()))
            })
            .child(div().flex_1())
            .child(keep)
            .child(clear)
            .child(start);

        // What would be scanned (worked out when the choice changed).
        let summary = self.summary.clone().map(|(text, problem)| {
            div()
                .text_size(px(12.0))
                .text_color(if problem {
                    theme.danger
                } else {
                    theme.text_muted
                })
                .child(text)
        });

        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(theme.radius)
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .child(crate::chrome::section_header("What to scan", theme))
            .child(nets)
            .child(list_row)
            .child(options)
            .children(summary)
            .children(self.setup_error.clone().map(|e| error_text(e, theme)))
    }

    fn render_progress(&self, theme: &Theme) -> Option<gpui::Div> {
        let s = &self.state;
        if s.total == 0 {
            return None;
        }
        let frac = if s.total == 0 {
            1.0
        } else {
            s.done as f32 / s.total as f32
        };
        let answering = self.devices.iter().filter(|d| d.answering).count();
        let found = match answering {
            1 => "1 device answering".to_string(),
            n => format!("{n} devices answering"),
        };
        let text = if self.running.is_some() {
            let mut t = format!("Checked {} of {} addresses \u{b7} {found}", s.done, s.total);
            if s.naming {
                t.push_str(" \u{b7} looking up names\u{2026}");
            }
            t
        } else if s.stopped {
            format!(
                "Stopped after {} of {} addresses \u{b7} {found}",
                s.done, s.total
            )
        } else {
            let took = s
                .took
                .map(|d| format!(" in {:.0} s", d.as_secs_f32().max(1.0)))
                .unwrap_or_default();
            format!("Scanned {} addresses{took} \u{b7} {found}", s.total)
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(text),
                )
                .child(
                    div()
                        .id("disc-progress")
                        .h(px(5.0))
                        .w_full()
                        .rounded(px(3.0))
                        .bg(theme.bg_input)
                        .child(
                            div()
                                .h_full()
                                .w(relative(frac.clamp(0.0, 1.0)))
                                .rounded(px(3.0))
                                .bg(theme.accent),
                        ),
                )
                .children(self.notes.iter().map(|n| {
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.warning)
                        .child(n.clone())
                })),
        )
    }

    /// The remembered network above the table: its name, how the last
    /// scan compares, Rename and Forget; or why the scan was not
    /// remembered; or how many networks are.
    fn render_network_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let count = self.remembered.unwrap_or(0);
        let bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(6.0))
            .rounded(theme.radius)
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .text_size(px(12.0));
        let forget_all = || {
            small("disc-forget-all", "Forget all\u{2026}", theme)
                .tooltip(tooltip("Forget every remembered network and its devices"))
                .on_click(cx.listener(|this, _, _, cx| this.confirm_forget(true, cx)))
        };
        if let Some((net, subnet, _)) = &self.network {
            let mut about = vec![net.subnet.clone()];
            // The label is the Wi-Fi name when the user gave it no name.
            if let Some(w) = net.wifi.as_ref().filter(|_| net.name.is_some()) {
                about.push(format!("Wi-Fi {w}"));
            }
            if self.devices.iter().any(|d| !subnet.contains(d.ip())) {
                about.push("the table also lists devices from other scans".into());
            }
            let summary = if self.remembering.is_some() {
                "Comparing with the last scan\u{2026}".to_string()
            } else {
                self.scan_summary.map(|s| s.text()).unwrap_or_default()
            };
            return Some(
                bar.child(crate::chrome::section_header("Network", theme))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(network_label(net)),
                    )
                    .child(caption(about.join(" \u{b7} "), theme))
                    .child(div().text_color(theme.accent).child(summary))
                    .child(div().flex_1())
                    .child(
                        small("disc-net-rename", "Rename\u{2026}", theme)
                            .on_click(cx.listener(|this, _, _, cx| this.rename_network(cx))),
                    )
                    .child(
                        small("disc-net-forget", "Forget network\u{2026}", theme)
                            .tooltip(tooltip("Forget this network and its devices"))
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_forget(false, cx))),
                    )
                    .when(count > 1, |b| b.child(forget_all())),
            );
        }
        let text = if self.remembering.is_some() {
            Some(("Comparing with the last scan\u{2026}".to_string(), false))
        } else if let Some(why) = &self.not_remembered {
            Some((why.clone(), true))
        } else if count > 0 {
            Some((
                match count {
                    1 => "1 network remembered. Scan it again to see what is new, changed or gone."
                        .to_string(),
                    n => format!(
                        "{n} networks remembered. Scan one again to see what is new, changed or gone."
                    ),
                },
                false,
            ))
        } else {
            None
        }?;
        Some(
            bar.child(
                div()
                    .text_color(if text.1 {
                        theme.warning
                    } else {
                        theme.text_muted
                    })
                    .child(text.0),
            )
            .child(div().flex_1())
            .when(count > 0, |b| b.child(forget_all())),
        )
    }

    fn render_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let columns = self.render_columns_button(theme, cx);
        let shown = self.rows.len();
        let count = if shown == self.devices.len() {
            match shown {
                1 => "1 device".to_string(),
                n => format!("{n} devices"),
            }
        } else {
            format!("{shown} of {}", self.devices.len())
        };
        let any = !self.rows.is_empty();
        let export = |id: &'static str, label: &'static str, json: bool| {
            let b = small(id, label, theme);
            if any {
                b.on_click(cx.listener(move |this, _, _, cx| this.export(json, cx)))
            } else {
                disabled(b)
            }
        };
        div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border)
            .child(crate::chrome::section_header("Devices", theme))
            .child(caption(count, theme))
            .child(div().flex_1())
            .child(
                div()
                    .w(px(260.0))
                    .min_w(px(90.0))
                    .flex_shrink(1.0)
                    .child(self.filter.clone()),
            )
            .child(columns)
            .child(export("disc-csv", "Export CSV", false))
            .child(export("disc-json", "Export JSON", true))
    }

    /// "Columns ▾" and, when open, the list of columns: a tick to show
    /// or hide each, and arrows to move it earlier or later.
    fn render_columns_button(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let open = self.menu == Some(Menu::Columns);
        let button = small("disc-columns", "Columns \u{25be}", theme)
            .when(open, |b| b.border_color(theme.accent))
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = (this.menu != Some(Menu::Columns)).then_some(Menu::Columns);
                cx.notify();
            }));
        let mut wrap = div().relative().flex_shrink_0().child(button);
        if !open {
            return wrap;
        }
        let arrow = |id: (&'static str, usize), label: &'static str, c: Column, by: i32| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(22.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(|s| s.bg(theme.bg_input).text_color(theme.text))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_prefs(cx, |p| p.move_column(c, by));
                }))
        };
        let mut list = div()
            .id("disc-columns-list")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(230.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.menu == Some(Menu::Columns) {
                    this.menu = None;
                    cx.notify();
                }
            }));
        for (i, c) in self.prefs.columns.iter().copied().enumerate() {
            let label = if c.can_hide() {
                c.title().to_string()
            } else {
                format!("{} (always)", c.title())
            };
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(28.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .hover(|s| s.bg(theme.bg_input))
                    .child(
                        checkbox(
                            ("disc-col", i),
                            self.prefs.is_shown(c),
                            c.can_hide(),
                            div().child(label),
                            theme,
                        )
                        .flex_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_prefs(cx, |p| p.toggle(c));
                        })),
                    )
                    .child(arrow(("disc-col-up", i), "\u{2191}", c, -1))
                    .child(arrow(("disc-col-down", i), "\u{2193}", c, 1)),
            );
        }
        wrap = wrap.child(
            div()
                .absolute()
                .top(px(30.0))
                .right_0()
                .child(deferred(anchored().snap_to_window().child(list)).with_priority(1)),
        );
        wrap
    }

    fn render_header(&self, cols: &[Column], theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut row = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(COL_GAP))
            .px(px(12.0))
            .py(px(5.0))
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .border_b_1()
            .border_color(theme.border);
        let all_ticked = {
            let open = self
                .rows
                .iter()
                .filter_map(|ix| self.devices.get(*ix))
                .map(|d| d.ip())
                .filter(|a| !self.saved_addrs.contains(&a.to_string()))
                .collect::<Vec<_>>();
            !open.is_empty() && open.iter().all(|a| self.ticked.contains(a))
        };
        row = row.child(
            cell(Some(TICK_W)).child(
                checkbox(
                    "disc-tick-all",
                    all_ticked,
                    !self.rows.is_empty(),
                    "",
                    theme,
                )
                .tooltip(tooltip("Tick every device that is not saved yet"))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx))),
            ),
        );
        for (i, c) in cols.iter().copied().enumerate() {
            let arrow = if self.prefs.sort == c {
                if self.prefs.descending {
                    " \u{25be}"
                } else {
                    " \u{25b4}"
                }
            } else {
                ""
            };
            row = row.child(
                cell(col_width(c))
                    .id(("disc-head", i))
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme.text))
                    .when(self.prefs.sort == c, |d| d.text_color(theme.text))
                    .child(format!("{}{arrow}", c.label()))
                    .tooltip(tooltip(format!("Sort by {}", c.title().to_lowercase())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_prefs(cx, |p| p.sort_by(c));
                    })),
            );
        }
        row.child(cell(Some(ACTION_W)))
    }

    fn render_row(
        &self,
        ix: usize,
        d: &DiscoveredDevice,
        cols: &[Column],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let addr = d.ip();
        let selected = self.selected == Some(addr);
        let muted = |t: Option<String>| match t {
            Some(t) if !t.is_empty() => div().text_color(theme.text).child(t),
            _ => div().text_color(theme.text_muted).child("\u{2014}"),
        };
        let mut row = div()
            .id(("disc-row", ix))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(COL_GAP))
            .h(px(ROW_H))
            .w_full()
            .px(px(12.0))
            .text_size(px(12.0))
            .border_b_1()
            .border_color(theme.border.opacity(0.5))
            .when(selected, |r| r.bg(theme.accent_soft))
            .hover(|s| s.bg(theme.bg_panel));
        let is_saved = self.saved_addrs.contains(&addr.to_string());
        row = row.child(
            cell(Some(TICK_W)).child(
                checkbox(
                    ("disc-tick", ix),
                    self.ticked.contains(&addr),
                    !is_saved,
                    "",
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_tick(addr, cx);
                })),
            ),
        );
        for c in cols.iter().copied() {
            let w = col_width(c);
            let el = match c {
                Column::Status => cell(w)
                    .flex()
                    .justify_center()
                    .child(crate::chrome::status_dot(
                        status_color(d, theme),
                        8.0,
                        theme,
                    )),
                Column::Type => {
                    let kind = d.kind();
                    let label = if kind == DeviceKind::Unknown {
                        "Unknown device".to_string()
                    } else {
                        kind.label().to_string()
                    };
                    cell(w)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(device_icon(kind, kind_color(d, theme), 15.0))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .when(kind == DeviceKind::Unknown, |e| {
                                    e.text_color(theme.text_muted)
                                })
                                .child(label),
                        )
                        .children(d.confidence().map(|c| {
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(format!("{c}%"))
                        }))
                }
                Column::Name => cell(w)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(muted(d.display_name().map(str::to_string))),
                    )
                    .children(self.badges.get(&addr).map(|b| badge_pill(b, theme))),
                Column::Ip => cell(w)
                    .font_family(theme.mono_font.clone())
                    .child(addr.to_string()),
                Column::Mac => cell(w)
                    .font_family(theme.mono_font.clone())
                    .child(muted(d.mac.clone())),
                Column::System => cell(w).child(muted(page::system_text(d))),
                Column::Group => cell(w).child(muted(page::group_text(d))),
                Column::Uptime => cell(w).child(muted(d.uptime_s.map(page::uptime_text))),
                Column::Vendor => cell(w).child(muted(d.vendor.clone())),
                Column::Ports => cell(w).child(muted(
                    Some(offers_text(&d.open_ports))
                        .filter(|t| !t.is_empty())
                        .or_else(|| {
                            if d.ping {
                                None
                            } else if d.arp_only {
                                Some("ARP only".into())
                            } else {
                                None
                            }
                        }),
                )),
                Column::Rtt => cell(w).child(muted(d.rtt_us.map(rtt_text))),
                Column::FirstSeen => cell(w)
                    .text_color(theme.text_muted)
                    .child(time_text(d.first_seen)),
                Column::LastSeen => cell(w)
                    .text_color(theme.text_muted)
                    .child(time_text(d.last_seen)),
            };
            row = row.child(el);
        }
        row = row.child(cell(Some(ACTION_W)).child(if is_saved {
            div()
                .text_color(theme.success)
                .child("\u{2713} Saved")
                .into_any_element()
        } else {
            let dev = d.clone();
            div()
                .id(("disc-add-host", ix))
                .text_color(theme.accent)
                .cursor_pointer()
                .hover(|s| s.text_color(theme.text))
                .child("Add host")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let protocol = suggested_protocol(&dev.open_ports);
                    this.add_host(&dev, protocol, None, cx);
                }))
                .into_any_element()
        }));
        row.on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
            this.row_menu = None;
            this.select(Some(addr), cx);
            if e.click_count() >= 2
                && let Some(d) = this.device(addr)
            {
                let kind = match suggested_protocol(&d.open_ports) {
                    Protocol::Telnet => ConnectKind::Telnet,
                    Protocol::Rdp => ConnectKind::Rdp,
                    Protocol::Vnc => ConnectKind::Vnc,
                    _ => ConnectKind::Ssh,
                };
                this.act(addr, Action::Connect(kind), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                this.select(Some(addr), cx);
                this.row_menu = Some((addr, e.position));
                cx.notify();
            }),
        )
        .into_any_element()
    }

    /// The actions that apply to `d`, with their labels.
    fn actions(&self, d: &DiscoveredDevice) -> Vec<(Action, String)> {
        let mut out: Vec<(Action, String)> = ConnectKind::ALL
            .into_iter()
            .map(|k| (Action::Connect(k), format!("Connect: {}", k.label())))
            .collect();
        out.push((Action::AddHost, "Add as host\u{2026}".into()));
        out.push((Action::Rename, "Rename\u{2026}".into()));
        out.push((Action::ChangeType, "Change type\u{2026}".into()));
        for url in browser_urls(d) {
            out.push((Action::Browse(url.clone()), format!("Open {url}")));
        }
        out.push((Action::CopyIp, "Copy IP address".into()));
        if d.mac.is_some() {
            out.push((Action::CopyMac, "Copy MAC address".into()));
        }
        if can_wake(d) {
            out.push((Action::Wake, "Wake-on-LAN".into()));
        }
        out.push((Action::Rescan, "Rescan this device".into()));
        let pinging = self.ping.as_ref().is_some_and(|p| p.addr == d.ip());
        out.push((
            Action::Ping,
            if pinging {
                "Stop pinging".into()
            } else {
                "Ping continuously".into()
            },
        ));
        out
    }

    fn render_row_menu(
        &self,
        addr: Ipv4Addr,
        position: Point<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let d = self.device(addr)?;
        let mut list = div()
            .id("disc-row-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(220.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.row_menu = None;
                cx.notify();
            }));
        for (i, (action, label)) in self.actions(d).into_iter().enumerate() {
            let sep = matches!(action, Action::AddHost | Action::CopyIp | Action::Rescan);
            list = list.child(
                div()
                    .id(("disc-menu-item", i))
                    .flex()
                    .items_center()
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(sep, |d| d.mt(px(4.0)))
                    .hover(|s| s.bg(theme.accent_soft))
                    .child(label)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.act(addr, action.clone(), cx)),
                    ),
            );
        }
        Some(
            deferred(anchored().position(position).snap_to_window().child(list))
                .with_priority(1)
                .into_any_element(),
        )
    }

    fn render_details(
        &self,
        d: &DiscoveredDevice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let addr = d.ip();
        let line = |label: &str, value: String| {
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .text_size(px(12.0))
                .child(
                    div()
                        .w(px(96.0))
                        .flex_shrink_0()
                        .text_color(theme.text_muted)
                        .child(label.to_string()),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let section = |title: &str| {
            div()
                .mt(px(10.0))
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(title.to_uppercase())
        };
        let mut body = div()
            .id("disc-details")
            .flex()
            .flex_col()
            .gap(px(4.0))
            .w(px(DETAILS_W))
            .flex_shrink_0()
            .min_h_0()
            .p(px(12.0))
            .rounded(theme.radius)
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(crate::chrome::status_dot(
                        status_color(d, theme),
                        9.0,
                        theme,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(px(15.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(d.title()),
                    )
                    .child(
                        div()
                            .id("disc-details-close")
                            .cursor_pointer()
                            .text_color(theme.text_muted)
                            .hover(|s| s.text_color(theme.text))
                            .child("\u{00d7}")
                            .on_click(cx.listener(|this, _, _, cx| this.select(None, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .child(addr.to_string()),
                    )
                    .child(format!("\u{b7} {}", status_text(d))),
            );
        // How it compares with the last scan of this network.
        if let Some(b) = self.badges.get(&addr) {
            let mut what = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .mt(px(4.0))
                .text_size(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(badge_pill(b, theme))
                        .child(match b {
                            Badge::New => "Not seen on this network before".to_string(),
                            Badge::Changed(_) => "Since the last scan:".to_string(),
                            Badge::Gone => {
                                "Not found, though this scan covered its address".to_string()
                            }
                        }),
                );
            if let Badge::Changed(changes) = b {
                for c in changes {
                    what = what.child(
                        div()
                            .pl(px(8.0))
                            .text_color(theme.text_muted)
                            .child(format!("\u{2022} {}", change_text(c))),
                    );
                }
            }
            body = body.child(what);
        }
        body = body.child(self.render_kind(d, theme, cx));

        // Saved as: any host with this address.
        let saved: Vec<String> = {
            let data = self.data.read(cx);
            let ip = addr.to_string();
            data.workspaces()
                .iter()
                .filter_map(|w| data.snapshot(w.id))
                .flat_map(|s| s.hosts.iter())
                .filter(|h| h.address.trim() == ip)
                .map(|h| format!("{} ({})", h.name, protocol_label(h.protocol)))
                .collect()
        };
        if !saved.is_empty() {
            body = body.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.success)
                    .child(format!("Saved as {}", saved.join(", "))),
            );
        }

        // Actions.
        let this = cx.entity().downgrade();
        let connect_items: Vec<DropdownItem> = ConnectKind::ALL
            .into_iter()
            .map(|k| {
                let t = this.clone();
                DropdownItem::new(k.label(), false, move |_, _, cx| {
                    let _ = t.update(cx, |v, cx| v.act(addr, Action::Connect(k), cx));
                })
            })
            .collect();
        let (t, dm) = (this.clone(), this.clone());
        let connect = div().w(px(110.0)).child(dropdown(
            "disc-connect",
            "Connect",
            self.menu == Some(Menu::Connect),
            true,
            connect_items,
            move |_, _, cx| {
                let _ = t.update(cx, |v, cx| {
                    v.menu = (v.menu != Some(Menu::Connect)).then_some(Menu::Connect);
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = dm.update(cx, |v, cx| {
                    if v.menu == Some(Menu::Connect) {
                        v.menu = None;
                        cx.notify();
                    }
                });
            },
            theme,
        ));
        let act = |id: &'static str, label: String, action: Action| {
            small(id, label, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.act(addr, action.clone(), cx)))
        };
        let pinging = self.ping.as_ref().is_some_and(|p| p.addr == addr);
        let mut buttons = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .mt(px(6.0))
            .child(connect)
            .child(act(
                "disc-add",
                "Add as host\u{2026}".into(),
                Action::AddHost,
            ));
        if let Some(url) = browser_urls(d).into_iter().next() {
            buttons = buttons.child(
                act(
                    "disc-browse",
                    "Open in browser".into(),
                    Action::Browse(url.clone()),
                )
                .tooltip(tooltip(url)),
            );
        }
        buttons = buttons.child(act("disc-copy-ip", "Copy IP".into(), Action::CopyIp));
        if d.mac.is_some() {
            buttons = buttons.child(act("disc-copy-mac", "Copy MAC".into(), Action::CopyMac));
        }
        if can_wake(d) {
            buttons = buttons.child(
                act("disc-wake", "Wake-on-LAN".into(), Action::Wake)
                    .tooltip(tooltip("Send a magic packet to wake this device")),
            );
        }
        let rescanning = self.rescan.as_ref().is_some_and(|(a, _)| *a == addr);
        buttons = buttons
            .child(if rescanning {
                disabled(small("disc-rescan", "Rescanning\u{2026}", theme))
            } else {
                act("disc-rescan", "Rescan".into(), Action::Rescan)
            })
            .child(act(
                "disc-ping",
                if pinging { "Stop ping" } else { "Ping" }.into(),
                Action::Ping,
            ));
        body = body.child(buttons);

        // Continuous ping.
        if let Some(p) = self.ping.as_ref().filter(|p| p.addr == addr) {
            let replies: Vec<u64> = p.results.iter().flatten().copied().collect();
            let last = match p.results.back() {
                Some(Some(us)) => rtt_text(*us),
                Some(None) => "no reply".into(),
                None => "\u{2026}".into(),
            };
            let lost = p.results.iter().filter(|r| r.is_none()).count();
            let avg = (!replies.is_empty())
                .then(|| rtt_text(replies.iter().sum::<u64>() / replies.len() as u64));
            let text = match &p.error {
                Some(e) => e.clone(),
                None => {
                    let loss = if p.results.is_empty() {
                        0
                    } else {
                        lost * 100 / p.results.len()
                    };
                    let mut t = format!("Ping: {last}");
                    if let Some(a) = avg {
                        t.push_str(&format!(" \u{b7} average {a}"));
                    }
                    t.push_str(&format!(" \u{b7} {loss}% lost of {}", p.sent));
                    t
                }
            };
            body = body.child(
                div()
                    .mt(px(6.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_input)
                    .text_size(px(12.0))
                    .font_family(theme.mono_font.clone())
                    .child(text),
            );
        }

        // Notes, kept with the remembered network (or for this session).
        body = body.child(section("Notes"));
        match self.notes_edit.as_ref().filter(|(a, _, _)| *a == addr) {
            Some((_, field, _)) => {
                body =
                    body.child(field.clone()).child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .mt(px(4.0))
                            .child(small("disc-notes-save", "Save notes", theme).on_click(
                                cx.listener(|this, _, _, cx| this.finish_notes(true, cx)),
                            ))
                            .child(small("disc-notes-cancel", "Cancel", theme).on_click(
                                cx.listener(|this, _, _, cx| this.finish_notes(false, cx)),
                            )),
                    );
            }
            None => {
                body = body.child(match &d.user_notes {
                    Some(n) => div()
                        .text_size(px(12.0))
                        .whitespace_normal()
                        .child(n.clone()),
                    None => caption("No notes", theme),
                });
                body = body.child(
                    div().mt(px(4.0)).child(
                        small(
                            "disc-notes-edit",
                            if d.user_notes.is_some() {
                                "Edit notes"
                            } else {
                                "Add notes"
                            },
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.start_notes(addr, cx))),
                    ),
                );
                if self.network.is_none() {
                    body = body.child(caption(
                        "Kept for this session; scan the network this computer is on to keep \
                         them.",
                        theme,
                    ));
                }
            }
        }

        // Its history on the remembered network.
        let rec = self
            .network
            .as_ref()
            .and_then(|(_, _, inv)| self.keys.get(&addr).and_then(|k| inv.get(k)));
        if let Some(rec) = rec {
            body = body.child(section("On this network"));
            body = body
                .child(line("First seen", seen_text(rec.first_seen)))
                .child(line("Last seen", seen_text(rec.last_seen)));
            if rec.ips.len() > 1 {
                let ips: Vec<String> = rec.ips.iter().rev().map(|s| s.ip.to_string()).collect();
                body = body.child(line("Addresses", ips.join(", ")));
            }
            let others: Vec<&str> = rec
                .names
                .iter()
                .rev()
                .map(String::as_str)
                .filter(|n| Some(*n) != rec.name.as_deref())
                .collect();
            if !others.is_empty() {
                body = body.child(line("Other names", others.join(", ")));
            }
            let kinds: Vec<&str> = rec
                .kinds
                .iter()
                .rev()
                .filter_map(|k| DeviceKind::from_key(k))
                .map(DeviceKind::label)
                .collect();
            if kinds.len() > 1 {
                body = body.child(line("Types seen", kinds.join(", ")));
            }
        }

        // What is known.
        body = body.child(section("Names"));
        if d.names.is_empty() {
            body = body.child(caption("No name found", theme));
        }
        for (source, name) in &d.names {
            body = body.child(line(source, name.clone()));
        }
        body = body.child(section("Open ports"));
        if d.open_ports.is_empty() {
            body = body.child(caption(
                if d.ping {
                    "None of the ports tried; it answered ping"
                } else if d.arp_only {
                    "None; it answered only ARP"
                } else {
                    "None of the ports tried"
                },
                theme,
            ));
        }
        for p in &d.open_ports {
            body = body.child(line(
                &p.to_string(),
                service_name(*p).unwrap_or("").to_string(),
            ));
        }
        if !d.services.is_empty() || d.device_model.is_some() || d.os_version.is_some() {
            body = body.child(section("Bonjour services"));
            if let Some(m) = &d.device_model {
                body = body.child(line("Model", m.clone()));
            }
            if let Some(v) = &d.os_version {
                body = body.child(line("OS version", v.clone()));
            }
            for s in &d.services {
                body = body.child(div().text_size(px(12.0)).child(s.clone()));
            }
        }
        if d.upnp_model.is_some() || d.upnp_manufacturer.is_some() || d.upnp_type.is_some() {
            body = body.child(section("UPnP"));
            if let Some(m) = &d.upnp_model {
                body = body.child(line("Model", m.clone()));
            }
            if let Some(m) = &d.upnp_manufacturer {
                body = body.child(line("Manufacturer", m.clone()));
            }
            if let Some(t) = &d.upnp_type {
                body = body.child(line("Type", t.clone()));
            }
        }
        if let Some(w) = &d.workgroup {
            body = body
                .child(section("NetBIOS"))
                .child(line("Workgroup", w.clone()));
        }
        if let Some(s) = &d.sys_descr {
            body = body
                .child(section("SNMP"))
                .child(div().text_size(px(12.0)).child(s.clone()));
        }
        if d.ssh_banner.is_some() || !d.web.is_empty() {
            body = body.child(section("Banners"));
            if let Some(b) = &d.ssh_banner {
                body = body.child(line("SSH", b.clone()));
            }
            for w in &d.web {
                let label = format!("Web {}", w.port);
                if let Some(t) = &w.title {
                    body = body.child(line(&label, format!("\u{201c}{t}\u{201d}")));
                }
                if let Some(r) = &w.realm {
                    body = body.child(line(&label, format!("Login: {r}")));
                }
                if let Some(sv) = &w.server {
                    body = body.child(line(&label, format!("Server: {sv}")));
                }
            }
        }
        body = body
            .child(section("Hardware"))
            .child(line(
                "MAC address",
                match (&d.mac, &d.mac_source) {
                    (Some(m), Some(from)) => format!("{m} ({from})"),
                    (Some(m), None) => m.clone(),
                    // #54: across a router, SNMP or NetBIOS may tell.
                    (None, _) => {
                        "\u{2014} (across a router, only from SNMP, NetBIOS or UPnP)".into()
                    }
                },
            ))
            .child(line(
                "Manufacturer",
                d.vendor.clone().unwrap_or_else(|| "\u{2014}".into()),
            ))
            .child(section("This scan"))
            .child(line(
                "Response",
                d.rtt_us.map(rtt_text).unwrap_or_else(|| "\u{2014}".into()),
            ))
            .children(d.ttl.map(|t| line("Ping TTL", t.to_string())))
            .child(line("First seen", time_text(d.first_seen)))
            .child(line("Last seen", time_text(d.last_seen)));
        body
    }
}

impl DiscoveryView {
    /// The details' type block: icon, type and confidence, OS, what decided
    /// them, and the controls to change the type and the name.
    fn render_kind(
        &self,
        d: &DiscoveredDevice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let addr = d.ip();
        let kind = d.kind();
        let mut info = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(kind_text(d)),
            );
        if let Some(os) = d.guess.os_text() {
            info = info.child(div().text_size(px(12.0)).child(format!("OS: {os}")));
        }
        let why = if d.kind_is_users() {
            (!d.guess.why.is_empty()).then(|| {
                format!(
                    "The scan guessed \u{201c}{}\u{201d} from {}.",
                    d.guess.kind.label(),
                    d.guess.why_text()
                )
            })
        } else if kind == DeviceKind::Unknown {
            Some("Not enough is known to tell what it is.".to_string())
        } else {
            Some(format!("Why: {}", d.guess.why_text()))
        };
        if let Some(w) = why {
            info = info.child(caption(w, theme));
        }
        // What decided the OS, unless the type's "why" already says it.
        if d.guess.os_why.iter().any(|w| !d.guess.why.contains(w)) {
            info = info.child(caption(
                format!("OS from: {}", d.guess.os_why.join(" + ")),
                theme,
            ));
        }
        let mut block = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .mt(px(8.0))
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(theme.bg_input)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(10.0))
                    .child(device_icon(kind, kind_color(d, theme), 22.0))
                    .child(info),
            );

        // Change the type.
        let this = cx.entity().downgrade();
        let guess = d.guess.kind;
        let mut items = vec![{
            let t = this.clone();
            DropdownItem::new(
                format!("Use the guess ({})", guess.label()),
                !d.kind_is_users(),
                move |_, _, cx| {
                    let _ = t.update(cx, |v, cx| v.set_kind(addr, None, cx));
                },
            )
        }];
        for k in DeviceKind::ALL {
            let t = this.clone();
            items.push(DropdownItem::new(
                k.label(),
                d.user_kind == Some(k),
                move |_, _, cx| {
                    let _ = t.update(cx, |v, cx| v.set_kind(addr, Some(k), cx));
                },
            ));
        }
        let (t, dm) = (this.clone(), this.clone());
        let kind_menu = div().w(px(190.0)).child(dropdown(
            "disc-kind",
            kind.label(),
            self.menu == Some(Menu::Kind),
            true,
            items,
            move |_, _, cx| {
                let _ = t.update(cx, |v, cx| {
                    v.menu = (v.menu != Some(Menu::Kind)).then_some(Menu::Kind);
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = dm.update(cx, |v, cx| {
                    if v.menu == Some(Menu::Kind) {
                        v.menu = None;
                        cx.notify();
                    }
                });
            },
            theme,
        ));
        let mut controls = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(caption("Type", theme))
            .child(kind_menu);
        match &self.rename {
            Some((a, field, _)) if *a == addr => {
                let f = field.clone();
                block = block.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().flex_1().min_w_0().child(field.clone()))
                        .child(small("disc-rename-ok", "Save", theme).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let name = f.read(cx).text().to_string();
                                this.finish_rename(addr, Some(name), cx);
                            },
                        )))
                        .child(small("disc-rename-cancel", "Cancel", theme).on_click(
                            cx.listener(move |this, _, _, cx| this.finish_rename(addr, None, cx)),
                        )),
                );
            }
            _ => {
                controls = controls.child(
                    small("disc-rename", "Rename\u{2026}", theme)
                        .tooltip(tooltip(
                            "Give it a name of your own (empty: the name found)",
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| this.start_rename(addr, cx))),
                );
                if d.user_name.is_some() {
                    controls = controls.child(
                        small("disc-rename-clear", "Use name found", theme).on_click(cx.listener(
                            move |this, _, _, cx| this.finish_rename(addr, Some(String::new()), cx),
                        )),
                    );
                }
            }
        }
        block.child(controls)
    }
}

/// Beside the port field: the ports found open.
fn port_hint(d: &DiscoveredDevice) -> String {
    if d.open_ports.is_empty() {
        "Empty: the protocol\u{2019}s usual port.".into()
    } else {
        format!(
            "Open: {}",
            d.open_ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

fn protocol_label(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "SSH",
        Protocol::Telnet => "Telnet",
        Protocol::Serial => "Serial",
        Protocol::Rdp => "RDP",
        Protocol::Vnc => "VNC",
    }
}

impl Render for DiscoveryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        if let Some((_, field, pending)) = &mut self.rename
            && *pending
        {
            *pending = false;
            let handle = field.focus_handle(cx);
            handle.focus(window, cx);
        }
        if let Some((_, field, pending)) = &mut self.notes_edit
            && *pending
        {
            *pending = false;
            let handle = field.focus_handle(cx);
            handle.focus(window, cx);
        }
        // The notes being edited belong to a device no longer listed.
        if self
            .notes_edit
            .as_ref()
            .is_some_and(|(a, _, _)| !self.index.contains_key(a) || self.selected != Some(*a))
        {
            self.notes_edit = None;
        }
        self.refresh_saved(cx);
        let cols = fit_columns(
            &page::shown_columns(&self.prefs.visible(), &self.devices),
            self.list_width.get(),
        );
        // Measures the table as laid out; a new width draws again.
        let measure = {
            let cell = self.list_width.clone();
            let view = cx.entity().downgrade();
            canvas(
                move |bounds, _, cx| {
                    let w = f32::from(bounds.size.width);
                    if (w - cell.get()).abs() >= 1.0 {
                        cell.set(w);
                        cx.defer(move |cx| {
                            let _ = view.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        // The selection went (a removed device): no details.
        if self.selected.is_some_and(|a| !self.index.contains_key(&a)) {
            self.selected = None;
            self.ping = None;
        }
        let header = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_baseline()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(20.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .font_family(theme.display_font.clone())
                    .child("Discovery"),
            )
            .child(caption("Find devices on your networks", &theme))
            .child(div().flex_1())
            .children(self.note.clone().map(|(text, error)| {
                div()
                    .text_size(px(12.0))
                    .max_w(px(520.0))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_color(if error { theme.danger } else { theme.success })
                    .child(text)
            }));

        let list: AnyElement = if self.devices.is_empty() {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .text_color(theme.text_muted)
                .child(if self.running.is_some() {
                    "Looking for devices\u{2026}"
                } else {
                    "Choose what to scan above, then Start scan. What is found stays on this computer."
                })
                .into_any_element()
        } else if self.rows.is_empty() {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .text_color(theme.text_muted)
                .child("No device matches the filter")
                .into_any_element()
        } else {
            let rows = self.rows.clone();
            let theme_c = theme.clone();
            let cols_c = cols.clone();
            uniform_list(
                "disc-devices",
                rows.len(),
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    range
                        .filter_map(|ix| {
                            let d = this.devices.get(*rows.get(ix)?)?.clone();
                            Some(this.render_row(ix, &d, &cols_c, &theme_c, cx))
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .into_any_element()
        };
        let table = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .rounded(theme.radius)
            .bg(theme.bg)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(self.render_toolbar(&theme, cx))
            .relative()
            .child(measure)
            .child(self.render_header(&cols, &theme, cx))
            .child(list)
            .children(self.render_add_bar(&theme, cx));
        let details = self
            .selected
            .and_then(|a| self.device(a).cloned())
            .map(|d| self.render_details(&d, &theme, cx));
        let main = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(200.0))
            .gap(px(12.0))
            .child(table)
            .children(details);
        let menu = self
            .row_menu
            .and_then(|(a, pos)| self.render_row_menu(a, pos, &theme, cx));

        div()
            .id("discovery")
            .key_context("Discovery")
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    let fields_focused = [
                        &this.filter,
                        &this.targets,
                        &this.custom_ports,
                        &this.parallel,
                        &this.community,
                    ]
                    .iter()
                    .any(|f| f.focus_handle(cx).is_focused(window))
                        || this
                            .save_name
                            .as_ref()
                            .is_some_and(|f| f.focus_handle(cx).is_focused(window))
                        || this
                            .rename
                            .as_ref()
                            .is_some_and(|(_, f, _)| f.focus_handle(cx).is_focused(window))
                        || this
                            .notes_edit
                            .as_ref()
                            .is_some_and(|(_, f, _)| f.focus_handle(cx).is_focused(window));
                    if !fields_focused {
                        this.focus.focus(window, cx);
                    }
                }),
            )
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .relative()
            .gap(px(10.0))
            .p(px(16.0))
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .children(crate::chrome::board(&theme, crate::chrome::PAGE_TRACES))
            .child(header)
            .child(self.render_setup(&theme, cx))
            .children(self.render_progress(&theme))
            .children(self.render_network_bar(&theme, cx))
            .child(main)
            .children(menu)
    }
}

// --- Add as host --------------------------------------------------------

/// Emitted by [`AddHostDialog`] once the host is saved.
pub struct HostAdded {
    pub workspace: WorkspaceId,
    pub folder: Option<FolderId>,
    pub host: HostId,
    /// Connect to it now, this way.
    pub connect: Option<ConnectKind>,
    /// "Added “nas” to Home › Network."
    pub text: String,
}

/// Add as host: the name, protocol and folder of the new host.
pub struct AddHostDialog {
    data: Entity<AppData>,
    device: DiscoveredDevice,
    name: Entity<TextField>,
    port: Entity<TextField>,
    protocol: Protocol,
    dest: (WorkspaceId, Option<FolderId>),
    then: Option<ConnectKind>,
    menu_open: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for AddHostDialog {}
impl EventEmitter<HostAdded> for AddHostDialog {}

impl Focusable for AddHostDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl AddHostDialog {
    fn new(
        data: Entity<AppData>,
        device: DiscoveredDevice,
        protocol: Protocol,
        dest: (WorkspaceId, Option<FolderId>),
        then: Option<ConnectKind>,
        cx: &mut Context<Self>,
    ) -> Self {
        let name =
            cx.new(|cx| TextField::new(&device.title(), cx).placeholder(device.ip().to_string()));
        let port = cx.new(|cx| {
            TextField::new("", cx).mono().placeholder(
                protocol
                    .default_port()
                    .map(|p| p.to_string())
                    .unwrap_or_default(),
            )
        });
        let on_field = |this: &mut Self, _, ev: &TextFieldEvent, cx: &mut Context<Self>| match ev {
            TextFieldEvent::Submit => this.add(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {
                this.error = None;
                cx.notify();
            }
        };
        let subs = vec![cx.subscribe(&name, on_field), cx.subscribe(&port, on_field)];
        AddHostDialog {
            data,
            device,
            name,
            port,
            protocol,
            dest,
            then,
            menu_open: false,
            error: None,
            _subs: subs,
        }
    }

    /// Every place a host can go: each unlocked workspace and its folders.
    fn places(&self, cx: &App) -> Vec<((WorkspaceId, Option<FolderId>), String)> {
        let data = self.data.read(cx);
        let mut out = Vec::new();
        for w in data.workspaces() {
            let Some(snap) = data.snapshot(w.id) else {
                continue;
            };
            out.push(((w.id, None), w.name.clone()));
            for (f, path) in folder_choices(snap) {
                out.push(((w.id, Some(f)), format!("{} \u{203a} {path}", w.name)));
            }
        }
        out
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let (ws, folder) = self.dest;
        let Some(snap) = self.data.read(cx).snapshot(ws).cloned() else {
            self.error = Some("The workspace is locked.".into());
            cx.notify();
            return;
        };
        let name = self.name.read(cx).text().to_string();
        let port_text = self.port.read(cx).text().trim().to_string();
        let port = if port_text.is_empty() {
            None
        } else {
            match port_text.parse::<u16>() {
                Ok(p) if p > 0 => Some(p),
                _ => {
                    self.error = Some("The port is a number from 1 to 65535.".into());
                    cx.notify();
                    return;
                }
            }
        };
        let Some(host) =
            host_from_device(&self.device, &name, self.protocol, port, ws, folder, &snap)
        else {
            return;
        };
        let place = self
            .places(cx)
            .into_iter()
            .find(|(p, _)| *p == self.dest)
            .map(|(_, l)| l)
            .unwrap_or_default();
        let r = self.data.update(cx, |d, cx| {
            let r = d.save_hosts(ws, std::slice::from_ref(&host));
            cx.notify();
            r
        });
        match r {
            Ok(()) => {
                cx.emit(HostAdded {
                    workspace: ws,
                    folder,
                    host: host.id,
                    connect: self.then,
                    text: format!("Added \u{201c}{}\u{201d} to {place}.", host.name),
                });
                cx.emit(Dismissed);
            }
            Err(e) => {
                self.error = Some(format!("Could not save the host: {e}"));
                cx.notify();
            }
        }
    }
}

impl Render for AddHostDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let places = self.places(cx);
        let current = places
            .iter()
            .find(|(p, _)| *p == self.dest)
            .map(|(_, l)| l.clone())
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        let items = places
            .into_iter()
            .map(|(p, label)| {
                let t = this.clone();
                DropdownItem::new(label, p == self.dest, move |_, _, cx| {
                    let _ = t.update(cx, |v, cx| {
                        v.dest = p;
                        v.menu_open = false;
                        cx.notify();
                    });
                })
            })
            .collect();
        let (t, d) = (this.clone(), this.clone());
        let place = dropdown(
            "disc-add-place",
            current,
            self.menu_open,
            true,
            items,
            move |_, _, cx| {
                let _ = t.update(cx, |v, cx| {
                    v.menu_open = !v.menu_open;
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = d.update(cx, |v, cx| {
                    v.menu_open = false;
                    cx.notify();
                });
            },
            &theme,
        );
        let mut protos = segments(&theme);
        for (i, p) in [
            Protocol::Ssh,
            Protocol::Telnet,
            Protocol::Rdp,
            Protocol::Vnc,
        ]
        .into_iter()
        .enumerate()
        {
            protos = protos.child(
                segment(
                    ("disc-add-proto", i),
                    protocol_label(p),
                    self.protocol == p,
                    true,
                    &theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.protocol = p;
                    let default = p.default_port().map(|d| d.to_string()).unwrap_or_default();
                    this.port.update(cx, |f, cx| f.set_placeholder(default, cx));
                    cx.notify();
                })),
            );
        }
        let heading = match self.then {
            Some(k) => format!("Connect to {} with {}", self.device.ip(), k.label()),
            None => format!("Add {} as a host", self.device.ip()),
        };
        let mut body = div().flex().flex_col().gap(px(14.0)).p(px(20.0)).child(
            div()
                .text_size(px(16.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(heading),
        );
        if self.then.is_some() {
            body = body.child(
                div()
                    .text_color(theme.text_muted)
                    .child("No saved host has this address yet. Add one, then connect."),
            );
        }
        body = body
            .child(field("Name", self.name.clone(), &theme))
            .child(field("Protocol", protos, &theme))
            .child(field(
                "Port",
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().w(px(110.0)).child(self.port.clone()))
                    .child(caption(port_hint(&self.device), &theme)),
                &theme,
            ))
            .child(field("Folder", place, &theme))
            .children(self.error.clone().map(|e| error_text(e, &theme)));
        let label = if self.then.is_some() {
            "Add and connect"
        } else {
            "Add host"
        };
        let footer = modal_footer(&theme)
            .child(div().flex_1())
            .child(
                button("disc-add-cancel", "Cancel", ButtonKind::Secondary, &theme)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
            )
            .child(
                button("disc-add-ok", label, ButtonKind::Primary, &theme)
                    .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
            );
        backdrop().child(modal_panel(460.0, &theme).child(body).child(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_fallback_never_replaces_a_file() {
        let dir = std::env::temp_dir().join(format!("opnterm-disc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = write_new(&dir, "x.csv", b"1").unwrap();
        let b = write_new(&dir, "x.csv", b"2").unwrap();
        let c = write_new(&dir, "x.csv", b"3").unwrap();
        assert_eq!(a, dir.join("x.csv"));
        assert_eq!(b, dir.join("x-1.csv"));
        assert_eq!(c, dir.join("x-2.csv"));
        assert_eq!(std::fs::read(&a).unwrap(), b"1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn columns_that_do_not_fit_are_left_out_from_the_end() {
        let all = Column::ALL.to_vec();
        assert_eq!(fit_columns(&all, 2000.0), all);
        // Not measured yet: everything.
        assert_eq!(fit_columns(&all, 0.0), all);
        let narrow = fit_columns(&all, 700.0);
        assert!(narrow.contains(&Column::Name) && narrow.contains(&Column::Ip));
        assert!(!narrow.contains(&Column::LastSeen));
        assert_eq!(narrow[..2], all[..2]);
        // Very narrow: the three that always stay.
        assert_eq!(
            fit_columns(&all, 100.0),
            vec![Column::Name, Column::Ip, Column::Status]
        );
    }

    fn iface(name: &str, addr: [u8; 4], prefix: u8) -> Interface {
        let addr = Ipv4Addr::from(addr);
        Interface {
            name: name.into(),
            addr,
            network: Network::new(addr, prefix).unwrap(),
        }
    }

    fn addrs(list: &[[u8; 4]]) -> HashSet<Ipv4Addr> {
        list.iter().map(|a| Ipv4Addr::from(*a)).collect()
    }

    #[test]
    fn only_scans_of_one_attached_network_are_remembered() {
        let ifs = [
            iface("en0", [192, 168, 1, 23], 24),
            iface("en5", [10, 0, 0, 5], 8),
            iface("en6", [10, 1, 2, 5], 24),
        ];
        let home = Network::new(Ipv4Addr::new(192, 168, 1, 0), 24).unwrap();
        // The whole subnet, part of it, one address; loopback is ignored.
        assert_eq!(
            scan_network(&addrs(&[[192, 168, 1, 1], [192, 168, 1, 254]]), &ifs, &[]),
            Ok((home, false))
        );
        assert_eq!(
            scan_network(&addrs(&[[192, 168, 1, 7], [127, 0, 0, 1]]), &ifs, &[]),
            Ok((home, false))
        );
        // The narrowest interface holding the address.
        assert_eq!(
            scan_network(&addrs(&[[10, 1, 2, 9]]), &ifs, &[]),
            Ok((Network::new(Ipv4Addr::new(10, 1, 2, 0), 24).unwrap(), false))
        );
        // Two networks, a network this computer is not on, nothing.
        assert!(scan_network(&addrs(&[[192, 168, 1, 1], [10, 1, 2, 9]]), &ifs, &[]).is_err());
        assert!(scan_network(&addrs(&[[172, 16, 0, 1]]), &ifs, &[]).is_err());
        assert!(scan_network(&addrs(&[[127, 0, 0, 1]]), &ifs, &[]).is_err());
        assert!(scan_network(&HashSet::new(), &ifs, &[]).is_err());
    }

    fn typed(texts: &[&str]) -> Vec<Network> {
        typed_networks(&texts.join(", "))
    }

    #[test]
    fn a_typed_network_elsewhere_is_remembered() {
        let ifs = [iface("en0", [192, 168, 1, 23], 24)];
        let there = Network::new(Ipv4Addr::new(10, 1, 20, 0), 24).unwrap();
        assert_eq!(
            scan_network(
                &addrs(&[[10, 1, 20, 1], [10, 1, 20, 9]]),
                &ifs,
                &typed(&["10.1.20.0/24"])
            ),
            Ok((there, true))
        );
        // Nothing typed covers it: still not remembered.
        assert!(scan_network(&addrs(&[[10, 1, 20, 1]]), &ifs, &typed(&["10.1.30.0/24"])).is_err());
    }

    #[test]
    fn a_range_elsewhere_is_its_24() {
        let ifs = [iface("en0", [192, 168, 1, 23], 24)];
        let there = Network::new(Ipv4Addr::new(10, 1, 20, 0), 24).unwrap();
        assert_eq!(typed(&["10.1.20.1-40"]), vec![there]);
        assert_eq!(typed(&["10.1.20.7"]), vec![there]);
        assert_eq!(typed(&["10.1.20.1-10.1.20.40"]), vec![there]);
        assert_eq!(
            scan_network(&addrs(&[[10, 1, 20, 1]]), &ifs, &typed(&["10.1.20.1-40"])),
            Ok((there, true))
        );
    }

    #[test]
    fn two_networks_at_once_are_not_remembered() {
        let ifs = [iface("en0", [192, 168, 1, 23], 24)];
        let both = typed(&["10.1.20.0/24", "10.1.21.0/24"]);
        assert_eq!(
            scan_network(&addrs(&[[10, 1, 20, 1], [10, 1, 21, 1]]), &ifs, &both),
            Err("Scans of more than one network are not remembered.".into())
        );
        // One attached, one elsewhere.
        assert_eq!(
            scan_network(&addrs(&[[192, 168, 1, 1], [10, 1, 20, 1]]), &ifs, &both),
            Err("Scans of more than one network are not remembered.".into())
        );
    }

    #[test]
    fn the_same_subnet_from_two_places_stays_two() {
        let rows = [NetworkRow {
            id: 1,
            subnet: "10.1.20.0/24".into(),
            gateway_mac: Some("a4:83:e7:01:02:03".into()),
            wifi: None,
            name: None,
            first_seen: 0,
            last_seen: 0,
            devices: 0,
        }];
        let seen = |mac| SeenNetwork {
            subnet: "10.1.20.0/24",
            gateway_mac: Some(mac),
            wifi: None,
        };
        assert_eq!(
            opnterm_discovery::inventory::match_network(&rows, &seen("a4:83:e7:01:02:03")),
            opnterm_discovery::inventory::NetworkMatch::Known(1)
        );
        assert_eq!(
            opnterm_discovery::inventory::match_network(&rows, &seen("02:00:00:00:00:09")),
            opnterm_discovery::inventory::NetworkMatch::New
        );
    }
}
