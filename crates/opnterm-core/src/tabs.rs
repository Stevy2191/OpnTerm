// SPDX-License-Identifier: GPL-3.0-or-later
//! Tabs and split panes (the apps' and the web client's): which tabs
//! each pane holds, which is active, and the selection snippets go to.

use std::collections::HashMap;

use crate::ids::HostId;
use crate::main_layout::{PANE_MIN_H, PANE_MIN_W, ToolKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaneId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKind {
    Local,
    Host(HostId),
    /// The Files tab (SFTP) of an SSH host.
    Files(HostId),
    /// The tmux session browser of an SSH host.
    Tmux(HostId),
    /// The Services tool of an SSH host (#107): systemd services.
    Services(HostId),
    /// The Docker tool of an SSH host (#106).
    Docker(HostId),
    /// The editor, with one file of a host (#157); a host may have many.
    Editor(HostId),
    /// A new pane's picker (#133): what is picked takes its place.
    Choose,
    /// The Dashboard (one per window).
    Dashboard,
    /// The Metrics page of an SSH host (one per host per window).
    Metrics(HostId),
    /// Network discovery: scan, the devices found and actions on them
    /// (one per window).
    Discovery,
    /// The Nmap page: builds a command and runs it in a terminal (one per
    /// window).
    Nmap,
    /// What runs on the OpnTerm servers for the signed-in
    /// accounts: sessions, tunnels, scheduled snippets (one per window,
    /// #86).
    Server,
    /// The script library of a workspace (one per window, #18).
    Scripts,
    /// The scripts run from this computer and their output (one per
    /// window, #19).
    Runs,
    /// The saved credentials of a workspace: list, detail, install a key
    /// (one per window).
    Credentials,
    /// Settings: the grouped pages, search and About (one per window).
    Settings,
}
impl TabKind {
    /// The host a terminal or tool tab belongs to.
    pub fn host(&self) -> Option<HostId> {
        match self {
            TabKind::Host(h)
            | TabKind::Files(h)
            | TabKind::Tmux(h)
            | TabKind::Services(h)
            | TabKind::Docker(h)
            | TabKind::Metrics(h)
            | TabKind::Editor(h) => Some(*h),
            _ => None,
        }
    }

    /// Whether this is a page of the window (Settings, the Dashboard …)
    /// rather than a terminal or one of a host's tools: it opens over the
    /// whole split.
    pub fn is_page(&self) -> bool {
        matches!(
            self,
            TabKind::Dashboard
                | TabKind::Discovery
                | TabKind::Nmap
                | TabKind::Server
                | TabKind::Scripts
                | TabKind::Runs
                | TabKind::Credentials
                | TabKind::Settings
        )
    }

    /// The tool a host's terminal or tool tab shows. The old tab kinds
    /// (`Files(host)`, `Services(host)`, ...) are kept for saved window
    /// state: they restore as that host's tab with this tool chosen.
    pub fn tool(&self) -> Option<ToolKind> {
        match self {
            TabKind::Host(_) => Some(ToolKind::Terminal),
            TabKind::Files(_) => Some(ToolKind::Files),
            TabKind::Tmux(_) => Some(ToolKind::Tmux),
            TabKind::Services(_) => Some(ToolKind::Services),
            TabKind::Docker(_) => Some(ToolKind::Docker),
            TabKind::Metrics(_) => Some(ToolKind::Metrics),
            _ => None,
        }
    }
}

/// One entry of the tab strip: a host's tab with the tools it has open.
/// A host's terminal tab and its tool tabs (Files, Services, Docker, tmux,
/// Metrics) in a pane show as one entry: its tools switch in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabEntry {
    /// The tab the entry is drawn from (the host's terminal tab when it
    /// has one in the pane, else its first tool tab), and closed through.
    pub lead: TabId,
    /// Every tab of the entry, the lead first, in the pane's order.
    pub members: Vec<TabId>,
    pub host: Option<HostId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabStatus {
    Connecting,
    Connected,
    Disconnected(String),
}
/// The port forwards mark on a tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForwardMark {
    #[default]
    None,
    /// Its forwards are running.
    Running,
    /// One of its forwards could not start; others are running.
    Warning,
    /// Its forwards could not start; none is running.
    Failed,
}

impl ForwardMark {
    /// Some of the tab's forwards are running.
    pub fn running(self) -> bool {
        matches!(self, ForwardMark::Running | ForwardMark::Warning)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub id: TabId,
    pub kind: TabKind,
    pub title: String,
    pub status: TabStatus,
    pub forwards: ForwardMark,
    /// The session runs on the OpnTerm server (server sessions): closing
    /// the tab leaves it running there.
    pub on_server: bool,
    /// Its file has changes that are not saved (an editor).
    pub unsaved: bool,
    /// The name the user gave it, shown instead of the title.
    pub given: Option<String>,
    /// The color the user marked it with.
    pub color: Option<TabColor>,
    /// Which terminal of that title it is, from 1: a second terminal of a
    /// host shows as "web-01 (2)".
    pub nth: u32,
}

/// A color the user can mark a tab with (drawn in the skin's own shade).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabColor {
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl TabColor {
    pub const ALL: [TabColor; 5] = [
        TabColor::Red,
        TabColor::Yellow,
        TabColor::Green,
        TabColor::Blue,
        TabColor::Purple,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TabColor::Red => "Red",
            TabColor::Yellow => "Yellow",
            TabColor::Green => "Green",
            TabColor::Blue => "Blue",
            TabColor::Purple => "Purple",
        }
    }
}

/// How many closed terminals are remembered, to open again.
const MAX_CLOSED: usize = 20;

impl Tab {
    /// The name shown: the user's, else the title with its number.
    pub fn label(&self) -> String {
        match &self.given {
            Some(n) => n.clone(),
            None if self.nth > 1 => format!("{} ({})", self.title, self.nth),
            None => self.title.clone(),
        }
    }

    /// Closing it asks first: it runs port forwards, or its changes would
    /// be lost.
    fn asks_to_close(&self) -> bool {
        self.forwards.running() || self.unsaved
    }

    /// A terminal (a local shell or a host session) that has not ended:
    /// what the shared keyboard types into.
    pub fn is_live_terminal(&self) -> bool {
        matches!(self.kind, TabKind::Local | TabKind::Host(_))
            && !matches!(self.status, TabStatus::Disconnected(_))
    }
}

/// Title of a new pane's picker.
pub const CHOOSE_TAB_TITLE: &str = "New pane";
/// Title of the Dashboard tab.
pub const DASHBOARD_TAB_TITLE: &str = "Dashboard";
/// Title of the Discovery tab.
pub const DISCOVERY_TAB_TITLE: &str = "Discovery";
/// Title of the Nmap tab.
pub const NMAP_TAB_TITLE: &str = "Nmap";
/// Title of the Server tab.
pub const SERVER_TAB_TITLE: &str = "Server";
/// Title of the Scripts tab.
pub const SCRIPTS_TAB_TITLE: &str = "Scripts";
/// Title of the Runs tab.
pub const RUNS_TAB_TITLE: &str = "Runs";
/// Title of the Credentials tab.
pub const CREDENTIALS_TAB_TITLE: &str = "Credentials";
/// Title of the Settings tab.
pub const SETTINGS_TAB_TITLE: &str = "Settings";

/// Title of a new local terminal tab.
pub const LOCAL_TAB_TITLE: &str = if cfg!(target_os = "macos") {
    "zsh \u{2014} This Mac"
} else {
    "This computer"
};

/// Direction of a split: `Horizontal` lays panes side by side (a left, b
/// right: "split right"); `Vertical` stacks them (a top, b bottom: "split down").
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SplitDir {
    Horizontal,
    Vertical,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Layout {
    Pane {
        id: PaneId,
        tabs: Vec<TabId>,
        active: Option<TabId>,
    },
    Split {
        dir: SplitDir,
        ratio: f32,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

/// How the panes were arranged, to put back later ([`Workbench::save_layout`],
/// [`Workbench::restore_layout`]). Tabs are named by their place in the list
/// of saved tabs.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SavedLayout {
    Pane {
        tabs: Vec<usize>,
        active: Option<usize>,
        focused: bool,
    },
    Split {
        dir: SplitDir,
        ratio: f32,
        a: Box<SavedLayout>,
        b: Box<SavedLayout>,
    },
}

/// Most panes a window shows at once.
pub const MAX_PANES: usize = 4;

/// A ready-made arrangement for the open panes (see
/// [`Workbench::apply_preset`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutPreset {
    SideBySide,
    Stacked,
    Grid,
    OneBigRest,
}

impl LayoutPreset {
    pub const ALL: [LayoutPreset; 4] = [
        LayoutPreset::SideBySide,
        LayoutPreset::Stacked,
        LayoutPreset::Grid,
        LayoutPreset::OneBigRest,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LayoutPreset::SideBySide => "Side by side",
            LayoutPreset::Stacked => "Stacked",
            LayoutPreset::Grid => "Grid",
            LayoutPreset::OneBigRest => "One big with the rest stacked",
        }
    }
}

/// Why the Grid layout is off with two panes.
pub const GRID_NEEDS: &str = "Grid needs three panes or more";

impl LayoutPreset {
    /// Whether it does anything with `panes` panes: two in a grid are the
    /// same as side by side (#151).
    pub fn fits(self, panes: usize) -> bool {
        self != LayoutPreset::Grid || panes > 2
    }
}

type PaneParts = (PaneId, Vec<TabId>, Option<TabId>);

fn leaf(p: PaneParts) -> Layout {
    Layout::Pane {
        id: p.0,
        tabs: p.1,
        active: p.2,
    }
}

/// Panes in reading order, with their tabs.
fn collect_panes(l: &Layout, out: &mut Vec<PaneParts>) {
    match l {
        Layout::Pane { id, tabs, active } => out.push((*id, tabs.clone(), *active)),
        Layout::Split { a, b, .. } => {
            collect_panes(a, out);
            collect_panes(b, out);
        }
    }
}

/// `panes` as a chain of equal splits along `dir`.
fn chain(dir: SplitDir, mut panes: Vec<PaneParts>) -> Layout {
    let first = panes.remove(0);
    if panes.is_empty() {
        return leaf(first);
    }
    let ratio = 1.0 / (panes.len() + 1) as f32;
    Layout::Split {
        dir,
        ratio,
        a: Box::new(leaf(first)),
        b: Box::new(chain(dir, panes)),
    }
}

fn split_of(dir: SplitDir, ratio: f32, a: Layout, b: Layout) -> Layout {
    Layout::Split {
        dir,
        ratio,
        a: Box::new(a),
        b: Box::new(b),
    }
}

fn count_leaves(l: &Layout) -> usize {
    match l {
        Layout::Pane { .. } => 1,
        Layout::Split { a, b, .. } => count_leaves(a) + count_leaves(b),
    }
}

/// `saved` with the open tabs in place of their numbers, each at most once
/// (`left`: those not placed yet).
fn rebuilt(
    saved: &SavedLayout,
    tabs: &[Option<TabId>],
    left: &mut Vec<TabId>,
    next: &mut u64,
    focused: &mut Option<PaneId>,
) -> Option<Layout> {
    match saved {
        SavedLayout::Pane {
            tabs: mine,
            active,
            focused: here,
        } => {
            let tab = |i: &usize| tabs.get(*i).copied().flatten();
            let mut got = Vec::new();
            for t in mine.iter().filter_map(tab) {
                if let Some(at) = left.iter().position(|x| *x == t) {
                    left.remove(at);
                    got.push(t);
                }
            }
            let last = *got.last()?;
            let active = active
                .as_ref()
                .and_then(tab)
                .filter(|t| got.contains(t))
                .unwrap_or(last);
            let id = PaneId(*next);
            *next += 1;
            if *here {
                *focused = Some(id);
            }
            Some(leaf((id, got, Some(active))))
        }
        SavedLayout::Split { dir, ratio, a, b } => {
            let a = rebuilt(a, tabs, left, next, focused);
            let b = rebuilt(b, tabs, left, next, focused);
            match (a, b) {
                (Some(a), Some(b)) => {
                    let ratio = if ratio.is_finite() { *ratio } else { 0.5 };
                    Some(split_of(*dir, ratio.clamp(0.1, 0.9), a, b))
                }
                (a, b) => a.or(b),
            }
        }
    }
}

/// Which way to go from a pane ([`Workbench::focus_side`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// What the strip over the panes says while the shared keyboard is on
/// ([`Workbench::shared_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedNote {
    /// Typing goes to this many panes.
    On(usize),
    /// Only one pane of the group shows its terminal: typing goes there
    /// alone until another does too.
    Waiting,
    /// The focused pane's terminal is not in the group.
    NotThisPane,
}

impl SharedNote {
    pub fn text(self) -> String {
        match self {
            SharedNote::On(n) => {
                format!("Shared keyboard is on \u{b7} typing goes to {n} panes")
            }
            SharedNote::Waiting => {
                "Shared keyboard is waiting \u{b7} no other shared pane shows its terminal".into()
            }
            SharedNote::NotThisPane => {
                "This pane is not shared \u{b7} what you type here stays here".into()
            }
        }
    }
}

pub struct Workbench {
    layout: Layout,
    tabs: HashMap<TabId, Tab>,
    focused: PaneId,
    next_tab: u64,
    next_pane: u64,
    /// Whether the shared keyboard is on: keys typed in a pane of the
    /// group reach every pane of the group.
    shared: bool,
    /// The panes in the shared keyboard group (empty while it is off).
    shared_group: Vec<PaneId>,
    /// Tabs whose alert fired while they were not in front.
    attention: Vec<TabId>,
    /// Tabs with running forwards or unsaved changes the user asked to
    /// close; the window asks first (see [`Workbench::request_close`]).
    close_requests: Vec<TabId>,
    /// The terminals closed since [`Workbench::take_closed`], the latest
    /// last.
    closed: Vec<Tab>,
    /// The pane made to fill the window ([`Workbench::toggle_full`]).
    full: Option<PaneId>,
    /// Pages put beside other panes on purpose: they do not fill the window.
    beside: Vec<TabId>,
    /// Tabs by when they were last shown, the latest last.
    used: Vec<TabId>,
    /// The size of the panes' area in px, once drawn.
    area: Option<(f32, f32)>,
}

/// A pane's place, in parts of the whole area.
#[derive(Clone, Copy)]
struct Place {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Place {
    const WHOLE: Place = Place {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
}

fn place_panes(l: &Layout, r: Place, out: &mut Vec<(PaneId, Place)>) {
    match l {
        Layout::Pane { id, .. } => out.push((*id, r)),
        Layout::Split { dir, ratio, a, b } => {
            let (mut ra, mut rb) = (r, r);
            match dir {
                SplitDir::Horizontal => {
                    ra.w = r.w * ratio;
                    rb.x = r.x + ra.w;
                    rb.w = r.w - ra.w;
                }
                SplitDir::Vertical => {
                    ra.h = r.h * ratio;
                    rb.y = r.y + ra.h;
                    rb.h = r.h - ra.h;
                }
            }
            place_panes(a, ra, out);
            place_panes(b, rb, out);
        }
    }
}

/// How much two stretches (start, length) have in common.
fn overlap(a: f32, a_len: f32, b: f32, b_len: f32) -> f32 {
    (a + a_len).min(b + b_len) - a.max(b)
}

/// The split whose second side starts with the pane `after`: its
/// direction, ratio and sides. Every split has its own such pane.
fn divider(
    l: &mut Layout,
    after: PaneId,
) -> Option<(SplitDir, &mut f32, &mut Layout, &mut Layout)> {
    let Layout::Split { dir, ratio, a, b } = l else {
        return None;
    };
    if first_pane(b) == after {
        return Some((*dir, ratio, a, b));
    }
    if find_pane(a, after) {
        divider(a, after)
    } else {
        divider(b, after)
    }
}

/// The least px `l` needs along `dir`.
fn min_extent(l: &Layout, dir: SplitDir) -> f32 {
    match l {
        Layout::Pane { .. } => match dir {
            SplitDir::Horizontal => PANE_MIN_W,
            SplitDir::Vertical => PANE_MIN_H,
        },
        Layout::Split { dir: d, a, b, .. } => {
            let (a, b) = (min_extent(a, dir), min_extent(b, dir));
            if *d == dir { a + b } else { a.max(b) }
        }
    }
}

fn find_pane(l: &Layout, id: PaneId) -> bool {
    match l {
        Layout::Pane { id: i, .. } => *i == id,
        Layout::Split { a, b, .. } => find_pane(a, id) || find_pane(b, id),
    }
}

fn pane_mut(l: &mut Layout, id: PaneId) -> Option<(&mut Vec<TabId>, &mut Option<TabId>)> {
    match l {
        Layout::Pane {
            id: i,
            tabs,
            active,
        } => (*i == id).then_some((tabs, active)),
        Layout::Split { a, b, .. } => pane_mut(a, id).or_else(|| pane_mut(b, id)),
    }
}

fn pane_with_tab(l: &Layout, tab: TabId) -> Option<PaneId> {
    match l {
        Layout::Pane { id, tabs, .. } => tabs.contains(&tab).then_some(*id),
        Layout::Split { a, b, .. } => pane_with_tab(a, tab).or_else(|| pane_with_tab(b, tab)),
    }
}

/// The first (left or top) pane of `l`.
pub fn first_pane(l: &Layout) -> PaneId {
    match l {
        Layout::Pane { id, .. } => *id,
        Layout::Split { a, .. } => first_pane(a),
    }
}

/// Removes pane `id`, collapsing its parent split. Returns the first pane of
/// the surviving sibling. Never removes a root pane.
fn remove_pane(l: &mut Layout, id: PaneId) -> Option<PaneId> {
    let Layout::Split { a, b, .. } = l else {
        return None;
    };
    let a_is = matches!(**a, Layout::Pane { id: i, .. } if i == id);
    let b_is = matches!(**b, Layout::Pane { id: i, .. } if i == id);
    if a_is || b_is {
        let placeholder = Layout::Pane {
            id,
            tabs: Vec::new(),
            active: None,
        };
        let keep = if a_is {
            std::mem::replace(&mut **b, placeholder)
        } else {
            std::mem::replace(&mut **a, placeholder)
        };
        let focus = first_pane(&keep);
        *l = keep;
        return Some(focus);
    }
    remove_pane(a, id).or_else(|| remove_pane(b, id))
}

/// Replaces pane `id` with a split of the old pane (a) and `new` (b).
fn split_pane(l: &mut Layout, id: PaneId, dir: SplitDir, new: Layout) -> bool {
    split_pane_at(l, id, dir, new, false)
}

/// Splits pane `id` into it and `new`; `new` goes first (left/top) when
/// `before`, else after it (right/below).
fn split_pane_at(l: &mut Layout, id: PaneId, dir: SplitDir, new: Layout, before: bool) -> bool {
    match l {
        Layout::Pane { id: i, .. } if *i == id => {
            let old = std::mem::replace(
                l,
                Layout::Pane {
                    id,
                    tabs: Vec::new(),
                    active: None,
                },
            );
            let (a, b) = if before { (new, old) } else { (old, new) };
            *l = Layout::Split {
                dir,
                ratio: 0.5,
                a: Box::new(a),
                b: Box::new(b),
            };
            true
        }
        Layout::Pane { .. } => false,
        Layout::Split { a, b, .. } => {
            split_pane_at(a, id, dir, new.clone(), before) || split_pane_at(b, id, dir, new, before)
        }
    }
}

impl Workbench {
    pub fn new() -> Self {
        let pane = PaneId(1);
        Self {
            layout: Layout::Pane {
                id: pane,
                tabs: Vec::new(),
                active: None,
            },
            tabs: HashMap::new(),
            focused: pane,
            next_tab: 1,
            next_pane: 2,
            shared: false,
            shared_group: Vec::new(),
            attention: Vec::new(),
            close_requests: Vec::new(),
            closed: Vec::new(),
            full: None,
            beside: Vec::new(),
            used: Vec::new(),
            area: None,
        }
    }

    fn new_tab(&mut self, kind: TabKind, title: String) -> TabId {
        let id = TabId(self.next_tab);
        self.next_tab += 1;
        let nth = self.free_number(kind, &title);
        self.tabs.insert(
            id,
            Tab {
                id,
                kind,
                title,
                status: TabStatus::Connecting,
                forwards: ForwardMark::None,
                on_server: false,
                unsaved: false,
                given: None,
                color: None,
                nth,
            },
        );
        id
    }

    /// The lowest number no open terminal of that title has.
    fn free_number(&self, kind: TabKind, title: &str) -> u32 {
        if !matches!(kind, TabKind::Local | TabKind::Host(_)) {
            return 1;
        }
        let taken = |n: u32| {
            self.tabs.values().any(|t| {
                matches!(t.kind, TabKind::Local | TabKind::Host(_))
                    && t.title == title
                    && t.nth == n
            })
        };
        (1..).find(|n| !taken(*n)).unwrap_or(1)
    }

    /// Names a tab; an empty name goes back to its own title.
    pub fn rename(&mut self, id: TabId, name: &str) {
        if let Some(t) = self.tabs.get_mut(&id) {
            let name = name.trim();
            t.given = (!name.is_empty() && name != t.title).then(|| name.to_string());
        }
    }

    pub fn set_color(&mut self, id: TabId, color: Option<TabColor>) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.color = color;
        }
    }

    /// The terminals closed since the last call, the latest last.
    pub fn take_closed(&mut self) -> Vec<Tab> {
        std::mem::take(&mut self.closed)
    }

    /// Opens a tab in the focused pane and activates it.
    pub fn open(&mut self, kind: TabKind, title: String) -> TabId {
        let id = self.new_tab(kind, title);
        if let Some((tabs, active)) = pane_mut(&mut self.layout, self.focused) {
            tabs.push(id);
            *active = Some(id);
        }
        self.note_used(id);
        id
    }

    /// Shows the Dashboard: activates the open one, or opens it in the
    /// focused pane (there is one per window).
    pub fn open_dashboard(&mut self) -> TabId {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Dashboard)
            .map(|t| t.id)
        {
            self.activate(id);
            return id;
        }
        let id = self.open(TabKind::Dashboard, DASHBOARD_TAB_TITLE.to_string());
        self.set_status(id, TabStatus::Connected);
        id
    }

    /// Shows the Discovery tab: activates the open one, or opens it in the
    /// focused pane (one per window). Returns the tab and whether it was
    /// opened now.
    pub fn open_discovery(&mut self) -> (TabId, bool) {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Discovery)
            .map(|t| t.id)
        {
            self.activate(id);
            return (id, false);
        }
        let id = self.open(TabKind::Discovery, DISCOVERY_TAB_TITLE.to_string());
        self.set_status(id, TabStatus::Connected);
        (id, true)
    }

    /// Shows the Nmap tab: activates the open one, or opens it in the
    /// focused pane (one per window). Returns the tab and whether it was
    /// opened now.
    pub fn open_nmap(&mut self) -> (TabId, bool) {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Nmap)
            .map(|t| t.id)
        {
            self.activate(id);
            return (id, false);
        }
        let id = self.open(TabKind::Nmap, NMAP_TAB_TITLE.to_string());
        self.set_status(id, TabStatus::Connected);
        (id, true)
    }

    /// Shows the Scripts tab (#18): activates the open one, or opens it in
    /// the focused pane (one per window). Returns the tab and whether it
    /// was opened now.
    pub fn open_scripts(&mut self) -> (TabId, bool) {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Scripts)
            .map(|t| t.id)
        {
            self.activate(id);
            return (id, false);
        }
        let id = self.open(TabKind::Scripts, SCRIPTS_TAB_TITLE.to_string());
        self.set_status(id, TabStatus::Connected);
        (id, true)
    }

    /// Shows the Runs tab (#19): activates the open one, or opens it in the
    /// focused pane (one per window). Returns the tab and whether it was
    /// opened now.
    pub fn open_runs(&mut self) -> (TabId, bool) {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Runs)
            .map(|t| t.id)
        {
            self.activate(id);
            return (id, false);
        }
        let id = self.open(TabKind::Runs, RUNS_TAB_TITLE.to_string());
        self.set_status(id, TabStatus::Connected);
        (id, true)
    }

    /// Shows the Credentials tab: activates the open one, or opens it in
    /// the focused pane (one per window). Returns the tab and whether it
    /// was opened now.
    pub fn open_credentials(&mut self) -> (TabId, bool) {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Credentials)
            .map(|t| t.id)
        {
            self.activate(id);
            return (id, false);
        }
        let id = self.open(TabKind::Credentials, CREDENTIALS_TAB_TITLE.to_string());
        self.set_status(id, TabStatus::Connected);
        (id, true)
    }

    /// Shows the Settings tab: activates the open one, or opens it in the
    /// focused pane (one per window). Returns the tab and whether it was
    /// opened now.
    pub fn open_settings(&mut self) -> (TabId, bool) {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Settings)
            .map(|t| t.id)
        {
            self.activate(id);
            return (id, false);
        }
        let id = self.open(TabKind::Settings, SETTINGS_TAB_TITLE.to_string());
        self.set_status(id, TabStatus::Connected);
        (id, true)
    }

    /// Shows the Server tab: activates the open one, or opens it in the
    /// focused pane (one per window). Returns the tab and whether it was
    /// opened now.
    pub fn open_server(&mut self) -> (TabId, bool) {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Server)
            .map(|t| t.id)
        {
            self.activate(id);
            return (id, false);
        }
        let id = self.open(TabKind::Server, SERVER_TAB_TITLE.to_string());
        self.set_status(id, TabStatus::Connected);
        (id, true)
    }

    /// Shows the Metrics page of `host`: activates its open tab, or opens
    /// one titled `title` in the focused pane (one per host per window).
    /// Returns the tab and whether it was opened now.
    pub fn open_metrics(&mut self, host: HostId, title: String) -> (TabId, bool) {
        if let Some(id) = self
            .tabs
            .values()
            .find(|t| t.kind == TabKind::Metrics(host))
            .map(|t| t.id)
        {
            self.activate(id);
            return (id, false);
        }
        let id = self.open(TabKind::Metrics(host), title);
        self.set_status(id, TabStatus::Connected);
        (id, true)
    }

    /// The strip's entries of `pane`: one per tab, except that the tool
    /// tabs of a host join its terminal tab (or, with no terminal tab in
    /// the pane, its first tool tab).
    pub fn entries(&self, pane: PaneId) -> Vec<TabEntry> {
        let Some((ids, _)) = self.pane(pane) else {
            return Vec::new();
        };
        let kind = |t: TabId| self.tabs.get(&t).map(|t| t.kind);
        let is_tool = |k: TabKind| k.tool().is_some_and(|t| t != ToolKind::Terminal);
        // The lead of each host that has tool tabs here.
        let lead_of = |h: HostId| -> Option<TabId> {
            // The oldest one, so tabs can be put in any order.
            ids.iter()
                .copied()
                .filter(|t| kind(*t) == Some(TabKind::Host(h)))
                .min_by_key(|t| t.0)
                .or_else(|| {
                    ids.iter()
                        .copied()
                        .find(|t| kind(*t).is_some_and(|k| is_tool(k) && k.host() == Some(h)))
                })
        };
        let mut out: Vec<TabEntry> = Vec::new();
        for t in ids.iter().copied() {
            let Some(k) = kind(t) else { continue };
            if is_tool(k) {
                let h = k.host().expect("a tool tab has a host");
                if lead_of(h) != Some(t) {
                    continue;
                }
            }
            let host = k.host();
            let mut members = vec![t];
            if let Some(h) = host {
                // Only the first terminal tab of a host takes its tools.
                if lead_of(h) == Some(t) {
                    members.extend(ids.iter().copied().filter(|m| {
                        *m != t && kind(*m).is_some_and(|k| is_tool(k) && k.host() == Some(h))
                    }));
                }
            }
            out.push(TabEntry {
                lead: t,
                members,
                host,
            });
        }
        out
    }

    /// The entry (of the pane `tab` is in) that holds `tab`.
    pub fn entry_of(&self, tab: TabId) -> Option<TabEntry> {
        let pane = self.pane_of(tab)?;
        self.entries(pane)
            .into_iter()
            .find(|e| e.members.contains(&tab))
    }

    /// The open tab of `host` that shows `tool`, preferring `pane` (the
    /// last one when a host has several, as Files may).
    pub fn tool_tab(&self, host: HostId, tool: ToolKind, pane: Option<PaneId>) -> Option<TabId> {
        let of_tool = |t: &&Tab| t.kind.host() == Some(host) && t.kind.tool() == Some(tool);
        let mut found: Vec<TabId> = self.tabs.values().filter(of_tool).map(|t| t.id).collect();
        found.sort_by_key(|t| t.0);
        if let Some(p) = pane
            && let Some(t) = found
                .iter()
                .rev()
                .find(|t| self.pane_of(**t) == Some(p))
                .copied()
        {
            return Some(t);
        }
        found.last().copied()
    }

    /// Closes an entry: asks first when its lead has running forwards (see
    /// [`Self::request_close`]; then nothing is closed until the window
    /// confirms with [`Self::close_entry`]), else its tool tabs and then its
    /// lead. Returns whether it closed.
    pub fn request_close_entry(&mut self, lead: TabId) -> bool {
        let Some(entry) = self.entry_of(lead) else {
            return self.request_close(lead);
        };
        if self.tabs.get(&entry.lead).is_some_and(Tab::asks_to_close) {
            return self.request_close(entry.lead);
        }
        self.close_entry(entry.lead);
        true
    }

    /// Closes the other tabs of the row `lead` is in, or (`right`) only
    /// those after it. Tabs that ask first are kept until the user says.
    pub fn request_close_others(&mut self, lead: TabId, right: bool) {
        let Some(pane) = self.pane_of(lead) else {
            return;
        };
        let entries = self.entries(pane);
        let Some(at) = entries.iter().position(|e| e.members.contains(&lead)) else {
            return;
        };
        for (i, e) in entries.iter().enumerate() {
            if i > at || (i < at && !right) {
                self.request_close_entry(e.lead);
            }
        }
        self.activate_entry(lead);
    }

    /// The tab `tab` (with its host's tools) dropped on the tab `on`: takes
    /// its place in the row, the others moving over. From another pane it
    /// goes before `on`.
    pub fn drop_on(&mut self, tab: TabId, on: TabId) {
        let (Some(from), Some(to)) = (self.pane_of(tab), self.pane_of(on)) else {
            return;
        };
        let (Some(moving), Some(target)) = (self.entry_of(tab), self.entry_of(on)) else {
            return;
        };
        if moving == target {
            return;
        }
        let place = |w: &Self, e: &TabEntry| {
            let (ids, _) = w.pane(to).expect("pane exists");
            ids.iter().position(|t| *t == e.lead)
        };
        let after = from == to && place(self, &moving) < place(self, &target);
        if from != to {
            self.move_entry(tab, to);
        }
        let Some((tabs, _)) = pane_mut(&mut self.layout, to) else {
            return;
        };
        tabs.retain(|t| !moving.members.contains(t));
        let at = tabs
            .iter()
            .position(|t| *t == target.lead)
            .map_or(tabs.len(), |i| i + usize::from(after));
        tabs.splice(at..at, moving.members);
    }

    /// Closes `lead` with the tool tabs it holds (no question asked).
    pub fn close_entry(&mut self, lead: TabId) {
        if let Some(entry) = self.entry_of(lead)
            && entry.lead == lead
        {
            for m in entry.members.iter().filter(|m| **m != lead) {
                self.close(*m);
            }
        }
        self.close(lead);
    }

    /// Whether `tab` is the active tab of some pane, and no other pane
    /// fills the window (shown).
    pub fn is_shown(&self, tab: TabId) -> bool {
        fn walk(l: &Layout, tab: TabId) -> bool {
            match l {
                Layout::Pane { active, .. } => *active == Some(tab),
                Layout::Split { a, b, .. } => walk(a, tab) || walk(b, tab),
            }
        }
        walk(&self.layout, tab)
            && self
                .full_pane()
                .is_none_or(|p| self.pane_of(tab) == Some(p))
    }

    /// Closes a tab. Closing a pane's last tab removes the pane (unless it is
    /// the only pane).
    pub fn close(&mut self, tab: TabId) {
        let Some(pane) = pane_with_tab(&self.layout, tab) else {
            return;
        };
        // Behind a page is what the pane showed before it.
        let before = self.is_page(tab).then(|| {
            let (tabs, _) = self.pane(pane).expect("pane exists");
            self.last_used(tabs.iter().copied().filter(|t| *t != tab))
        });
        if let Some(t) = self.tabs.remove(&tab)
            && matches!(t.kind, TabKind::Local | TabKind::Host(_))
        {
            self.closed.push(t);
            if self.closed.len() > MAX_CLOSED {
                self.closed.remove(0);
            }
        }
        self.used.retain(|t| *t != tab);
        self.beside.retain(|t| *t != tab);
        self.close_requests.retain(|t| *t != tab);
        self.attention.retain(|t| *t != tab);
        let (tabs, active) = pane_mut(&mut self.layout, pane).expect("pane exists");
        let idx = tabs.iter().position(|t| *t == tab).expect("tab in pane");
        tabs.remove(idx);
        if *active == Some(tab) {
            *active = before
                .flatten()
                .or_else(|| tabs.get(idx).or_else(|| tabs.last()).copied());
        }
        if tabs.is_empty() {
            self.drop_pane(pane);
        }
    }

    fn drop_pane(&mut self, pane: PaneId) {
        self.shared_group.retain(|p| *p != pane);
        if self.shared_group.len() < 2 {
            self.shared = false;
            self.shared_group.clear();
        }
        if let Some(next) = remove_pane(&mut self.layout, pane)
            && self.focused == pane
        {
            self.focused = next;
            self.full = None;
        }
        if self.pane_count() < 2 {
            self.full = None;
            self.beside.clear();
        }
    }

    /// Makes the tab active in its pane and focuses that pane.
    pub fn activate(&mut self, tab: TabId) {
        self.attention.retain(|t| *t != tab);
        if let Some(pane) = pane_with_tab(&self.layout, tab) {
            self.set_focused(pane);
            if let Some((_, active)) = pane_mut(&mut self.layout, pane) {
                *active = Some(tab);
            }
            self.note_used(tab);
        }
    }

    /// Moves a tab to `to_pane` at `index` (clamped). The tab becomes active
    /// there. A source pane left empty is removed.
    pub fn move_tab(&mut self, tab: TabId, to_pane: PaneId, index: usize) {
        let Some(from) = pane_with_tab(&self.layout, tab) else {
            return;
        };
        if !find_pane(&self.layout, to_pane) {
            return;
        }
        let (tabs, active) = pane_mut(&mut self.layout, from).expect("pane exists");
        let idx = tabs.iter().position(|t| *t == tab).expect("tab in pane");
        tabs.remove(idx);
        if *active == Some(tab) {
            *active = tabs.get(idx).or_else(|| tabs.last()).copied();
        }
        let emptied = tabs.is_empty();
        let (dst, dst_active) = pane_mut(&mut self.layout, to_pane).expect("dest exists");
        dst.insert(index.min(dst.len()), tab);
        *dst_active = Some(tab);
        if emptied && from != to_pane {
            self.drop_pane(from);
        }
    }

    /// Splits `pane` with a tab to choose in ([`TabKind::Choose`]) in the
    /// new pane, which is focused; the new pane goes before `pane`
    /// (left/top) when `before`. No room, or no such pane: `None`.
    pub fn split_choose(&mut self, pane: PaneId, dir: SplitDir, before: bool) -> Option<TabId> {
        if !self.has_room(pane, dir) {
            return None;
        }
        let id = PaneId(self.next_pane);
        self.next_pane += 1;
        let tab = self.new_tab(TabKind::Choose, CHOOSE_TAB_TITLE.to_string());
        let new = leaf((id, vec![tab], Some(tab)));
        split_pane_at(&mut self.layout, pane, dir, new, before);
        self.split_off(id, pane);
        Some(tab)
    }

    /// Opens a tab in the place of the picker `choose` (in the focused pane
    /// when that is gone).
    pub fn open_in_place(&mut self, choose: TabId, kind: TabKind, title: String) -> TabId {
        if let Some(pane) = self.pane_of(choose) {
            self.set_focused(pane);
        }
        let tab = self.open(kind, title);
        self.close(choose);
        tab
    }

    /// Moves the open tab `tab` (with its host's tools) to the place of the
    /// picker `choose`.
    pub fn move_in_place(&mut self, choose: TabId, tab: TabId) {
        if let Some(pane) = self.pane_of(choose) {
            self.move_entry(tab, pane);
        }
        self.close(choose);
        self.activate(tab);
    }

    /// Closes the picker `choose` and goes back to `back`.
    pub fn close_choose(&mut self, choose: TabId, back: Option<TabId>) {
        self.close(choose);
        if let Some(t) = back {
            self.activate(t);
        }
    }

    /// Splits `pane`; the new pane goes after it (right/below), holds a new
    /// Local tab, and is focused. Unknown pane: no-op, returns focused pane.
    /// At [`MAX_PANES`] it does nothing and returns the focused pane.
    pub fn split(&mut self, pane: PaneId, dir: SplitDir) -> PaneId {
        self.split_with(pane, dir, TabKind::Local, LOCAL_TAB_TITLE.to_string())
            .map_or(self.focused, |(p, _)| p)
    }

    /// Splits `pane` like [`split`](Self::split), with a new tab of `kind`
    /// in the new pane (the web client opens the same host again there).
    /// Unknown pane, or already [`MAX_PANES`] panes: `None`, nothing changes.
    pub fn split_with(
        &mut self,
        pane: PaneId,
        dir: SplitDir,
        kind: TabKind,
        title: String,
    ) -> Option<(PaneId, TabId)> {
        if !self.can_split() || !find_pane(&self.layout, pane) {
            return None;
        }
        let new_id = PaneId(self.next_pane);
        self.next_pane += 1;
        let tab = self.new_tab(kind, title);
        let new = Layout::Pane {
            id: new_id,
            tabs: vec![tab],
            active: Some(tab),
        };
        split_pane(&mut self.layout, pane, dir, new);
        self.split_off(new_id, pane);
        Some((new_id, tab))
    }

    /// Moves the entry holding `tab` (the tab and, if it leads, its host's
    /// tool tabs) into the pane `to`; the moved tab becomes active there and
    /// `to` is focused. A pane left empty is removed. Unknown tab or pane,
    /// or the entry is already in `to`: nothing changes.
    pub fn move_entry(&mut self, tab: TabId, to: PaneId) {
        let Some(entry) = self.entry_of(tab) else {
            return;
        };
        if !find_pane(&self.layout, to) || self.pane_of(tab) == Some(to) {
            return;
        }
        for m in &entry.members {
            let len = self.pane(to).map_or(0, |(t, _)| t.len());
            self.move_tab(*m, to, len);
        }
        self.put_beside(tab);
        self.activate(tab);
    }

    /// Moves the entry holding `tab` into a new pane split off `target`
    /// (before it, left/top, when `before`) and focuses that pane. Needs
    /// room for another pane, unless moving the entry empties its own pane
    /// (another pane than `target`), which is then removed. The entry must
    /// not be the only one of `target`. Returns the new pane, or `None`
    /// when nothing changed.
    pub fn split_moving(
        &mut self,
        tab: TabId,
        target: PaneId,
        dir: SplitDir,
        before: bool,
    ) -> Option<PaneId> {
        let entry = self.entry_of(tab)?;
        let from = self.pane_of(tab)?;
        if !find_pane(&self.layout, target) {
            return None;
        }
        let from_len = self.pane(from).map_or(0, |(t, _)| t.len());
        let empties_from = from_len == entry.members.len();
        if from == target && empties_from {
            return None;
        }
        if !self.can_split() && !empties_from {
            return None;
        }
        let new_id = PaneId(self.next_pane);
        self.next_pane += 1;
        let new = Layout::Pane {
            id: new_id,
            tabs: Vec::new(),
            active: None,
        };
        split_pane_at(&mut self.layout, target, dir, new, before);
        self.join_group(new_id, target);
        for m in &entry.members {
            let len = self.pane(new_id).map_or(0, |(t, _)| t.len());
            self.move_tab(*m, new_id, len);
        }
        self.put_beside(tab);
        self.activate(tab);
        Some(new_id)
    }

    /// Focuses the pane `new`, split off `from` (whose page, if it shows
    /// one, is beside it now).
    fn split_off(&mut self, new: PaneId, from: PaneId) {
        self.join_group(new, from);
        if let Some(t) = self.pane(from).and_then(|(_, active)| active) {
            self.put_beside(t);
        }
        let shown = self.pane(new).and_then(|(_, active)| active);
        self.set_focused(new);
        if let Some(t) = shown {
            self.note_used(t);
        }
    }

    /// The pane `new`, split off `from`, shares the keyboard if `from` does.
    fn join_group(&mut self, new: PaneId, from: PaneId) {
        if self.shared_group.contains(&from) {
            self.shared_group.push(new);
        }
    }

    /// The arrangement of `tabs` (tabs not in it are left out).
    pub fn save_layout(&self, tabs: &[TabId]) -> SavedLayout {
        let at = |t: &TabId| tabs.iter().position(|x| x == t);
        self.saved(&self.layout, &at)
    }

    fn saved(&self, l: &Layout, at: &dyn Fn(&TabId) -> Option<usize>) -> SavedLayout {
        match l {
            Layout::Pane { id, tabs, active } => SavedLayout::Pane {
                tabs: tabs.iter().filter_map(at).collect(),
                active: active.as_ref().and_then(at),
                focused: *id == self.focused,
            },
            Layout::Split { dir, ratio, a, b } => SavedLayout::Split {
                dir: *dir,
                ratio: *ratio,
                a: Box::new(self.saved(a, at)),
                b: Box::new(self.saved(b, at)),
            },
        }
    }

    /// Arranges the open tabs as `saved` says. `tabs[i]` is the open tab
    /// for its tab `i`, `None` when that one could not be opened. A pane
    /// left without tabs is dropped; open tabs it does not name join the
    /// first pane. One with nothing to put back, or more panes than a
    /// window holds, changes nothing.
    pub fn restore_layout(&mut self, saved: &SavedLayout, tabs: &[Option<TabId>]) {
        let mut left: Vec<TabId> = tabs
            .iter()
            .flatten()
            .copied()
            .filter(|t| self.tabs.contains_key(t))
            .collect();
        let mut next = self.next_pane;
        let mut focused = None;
        let Some(mut layout) = rebuilt(saved, tabs, &mut left, &mut next, &mut focused) else {
            return;
        };
        if count_leaves(&layout) > MAX_PANES {
            return;
        }
        let mut panes = Vec::new();
        collect_panes(&self.layout, &mut panes);
        let others: Vec<TabId> = panes
            .into_iter()
            .flat_map(|(_, tabs, _)| tabs)
            .filter(|t| pane_with_tab(&layout, *t).is_none())
            .collect();
        let first = first_pane(&layout);
        if let Some((tabs, _)) = pane_mut(&mut layout, first) {
            tabs.splice(0..0, others);
        }
        self.next_pane = next;
        self.focused = focused.unwrap_or(first);
        self.layout = layout;
        self.full = None;
        // Pages that were beside other panes stay there.
        let shown: Vec<TabId> = self
            .pane_ids()
            .iter()
            .filter_map(|p| self.pane(*p)?.1)
            .collect();
        if shown.len() > 1 {
            shown.into_iter().for_each(|t| self.put_beside(t));
        }
        self.shared = false;
        self.shared_group.clear();
    }

    /// The divider before the pane `after` (the first of its right or
    /// bottom side) dragged to `at` px of the `total` px it moves in. It
    /// stops where a pane would get smaller than [`PANE_MIN_W`] by
    /// [`PANE_MIN_H`].
    pub fn drag_divider(&mut self, after: PaneId, at: f32, total: f32) {
        if !(at.is_finite() && total > 0.0) {
            return;
        }
        if let Some((dir, ratio, a, b)) = divider(&mut self.layout, after) {
            let (min_a, min_b) = (min_extent(a, dir), min_extent(b, dir));
            *ratio = if min_a + min_b > total {
                min_a / (min_a + min_b)
            } else {
                (at / total).clamp(min_a / total, 1.0 - min_b / total)
            };
        }
    }

    /// Makes the two sides of the divider before `after` equal.
    pub fn even_divider(&mut self, after: PaneId) {
        if let Some((_, ratio, _, _)) = divider(&mut self.layout, after) {
            *ratio = 0.5;
        }
    }

    /// Tells how large the panes' area is, in px (see [`Self::has_room`]).
    pub fn set_area(&mut self, w: f32, h: f32) {
        self.area = Some((w, h));
    }

    /// Whether `pane` can be split: another pane fits, and both halves are
    /// large enough (as far as the area is known).
    pub fn has_room(&self, pane: PaneId, dir: SplitDir) -> bool {
        let Some((_, place)) = self.places().into_iter().find(|(p, _)| *p == pane) else {
            return false;
        };
        let wide = self.area.is_none_or(|(w, h)| match dir {
            SplitDir::Horizontal => place.w * w >= 2.0 * PANE_MIN_W,
            SplitDir::Vertical => place.h * h >= 2.0 * PANE_MIN_H,
        });
        wide && self.can_split()
    }

    /// Where each pane is, as parts of the whole.
    fn places(&self) -> Vec<(PaneId, Place)> {
        let mut out = Vec::new();
        place_panes(&self.layout, Place::WHOLE, &mut out);
        out
    }

    /// Focuses the pane on that side of the focused one (the one that
    /// shares the most of the edge). False when there is none.
    pub fn focus_side(&mut self, side: Side) -> bool {
        let places = self.places();
        let Some((_, me)) = places.iter().find(|(p, _)| *p == self.focused) else {
            return false;
        };
        let mut best: Option<(PaneId, f32)> = None;
        for (p, o) in &places {
            let (gap, shared) = match side {
                Side::Left => (me.x - (o.x + o.w), overlap(me.y, me.h, o.y, o.h)),
                Side::Right => (o.x - (me.x + me.w), overlap(me.y, me.h, o.y, o.h)),
                Side::Up => (me.y - (o.y + o.h), overlap(me.x, me.w, o.x, o.w)),
                Side::Down => (o.y - (me.y + me.h), overlap(me.x, me.w, o.x, o.w)),
            };
            // Only panes that touch; equal shares go to the first.
            if gap.abs() < 1e-3 && shared > 1e-3 && best.is_none_or(|(_, s)| shared > s + 1e-3) {
                best = Some((*p, shared));
            }
        }
        match best {
            Some((p, _)) => {
                self.focus(p);
                true
            }
            None => false,
        }
    }

    /// Makes the focused pane fill the window, or puts the split back.
    pub fn toggle_full(&mut self) {
        self.full = match self.full {
            None if self.pane_count() > 1 => Some(self.focused),
            _ => None,
        };
    }

    /// The pane that is drawn alone, over the others: the one the user
    /// made fill the window, or the focused one while it shows a page
    /// (Settings, say) that was not put beside a terminal on purpose.
    pub fn full_pane(&self) -> Option<PaneId> {
        if self.pane_count() < 2 {
            return None;
        }
        (self.full == Some(self.focused) || self.page_is_full()).then_some(self.focused)
    }

    /// Whether a page fills the window over the split.
    pub fn page_is_full(&self) -> bool {
        self.pane_count() > 1
            && self
                .active_tab()
                .is_some_and(|t| self.is_page(t) && !self.beside.contains(&t))
    }

    fn is_page(&self, tab: TabId) -> bool {
        self.tabs.get(&tab).is_some_and(|t| t.kind.is_page())
    }

    /// Leaves the page `tab` where it is, beside the other panes.
    fn put_beside(&mut self, tab: TabId) {
        if self.is_page(tab) && !self.beside.contains(&tab) {
            self.beside.push(tab);
        }
    }

    /// The tab of `among` used last.
    fn last_used(&self, among: impl Iterator<Item = TabId>) -> Option<TabId> {
        among.max_by_key(|t| self.used.iter().position(|u| u == t))
    }

    fn note_used(&mut self, tab: TabId) {
        self.used.retain(|t| *t != tab);
        self.used.push(tab);
    }

    /// Moves the focus to `pane`. A page that filled the window makes way
    /// for the tab its pane showed before; with none, it stays there.
    fn set_focused(&mut self, pane: PaneId) {
        if pane == self.focused {
            return;
        }
        if let Some(page) = self.active_tab().filter(|_| self.page_is_full()) {
            match self.behind_page() {
                Some(t) => {
                    if let Some((_, active)) = pane_mut(&mut self.layout, self.focused) {
                        *active = Some(t);
                    }
                }
                None => self.put_beside(page),
            }
        }
        self.full = None;
        self.focused = pane;
    }

    /// Shows the `n`th tab (from 1) of the focused pane's row. False when
    /// there is none.
    pub fn activate_nth(&mut self, n: usize) -> bool {
        let entries = self.entries(self.focused);
        let entry = n.checked_sub(1).and_then(|i| entries.get(i));
        entry.is_some_and(|e| {
            self.show_entry(e);
            true
        })
    }

    /// What the window's tab row says over a split, where each pane shows
    /// its own tabs (#135): the focused pane's tab (behind a page that
    /// fills the window) and the number of panes. `None` with one pane.
    pub fn split_title(&self) -> Option<String> {
        let n = self.pane_count();
        if n < 2 {
            return None;
        }
        let tab = self
            .behind_page()
            .or_else(|| self.active_tab())
            .and_then(|t| self.tabs.get(&t));
        Some(match tab {
            Some(t) => {
                let name = t.given.as_ref().unwrap_or(&t.title);
                format!("{name} \u{b7} {n} panes")
            }
            None => format!("{n} panes"),
        })
    }

    /// What the focused pane showed before the page that fills the window.
    fn behind_page(&self) -> Option<TabId> {
        self.active_tab().filter(|_| self.page_is_full())?;
        let (tabs, _) = self.pane(self.focused)?;
        self.last_used(tabs.iter().copied().filter(|t| !self.is_page(*t)))
    }

    /// Back to the split from the page that fills the window (which stays
    /// open). A page with nothing behind it goes beside the other panes.
    pub fn show_split(&mut self) {
        if let Some(page) = self.active_tab().filter(|_| self.page_is_full()) {
            match self.behind_page() {
                Some(t) => self.activate(t),
                None => self.put_beside(page),
            }
        }
    }

    /// Shows the tab of a pane's row that `tab` belongs to, with the tool
    /// it showed last, and focuses that pane.
    pub fn activate_entry(&mut self, tab: TabId) {
        if let Some(e) = self.entry_of(tab) {
            self.show_entry(&e);
        }
    }

    /// Shows a tab of the row, with the tool it showed last.
    fn show_entry(&mut self, e: &TabEntry) {
        if let Some(t) = self.last_used(e.members.iter().copied()) {
            self.activate(t);
        }
    }

    /// How many panes are open.
    pub fn pane_count(&self) -> usize {
        count_leaves(&self.layout)
    }

    /// Whether another pane fits (fewer than [`MAX_PANES`]).
    pub fn can_split(&self) -> bool {
        self.pane_count() < MAX_PANES
    }

    /// Rearranges the open panes into `preset`. Every pane keeps its tabs and
    /// id, and focus stays on the same pane. One pane: nothing changes.
    /// `OneBigRest` puts the focused pane on the left.
    pub fn apply_preset(&mut self, preset: LayoutPreset) {
        if let Some(layout) = self.preset_layout(preset) {
            self.layout = layout;
            self.full = None;
        }
    }

    /// The preset the panes are arranged in, if any (`None` with one pane,
    /// or after a split made by hand that matches none). Grid with two
    /// panes looks like Side by side and is reported as that.
    pub fn current_preset(&self) -> Option<LayoutPreset> {
        LayoutPreset::ALL
            .into_iter()
            .find(|p| self.preset_layout(*p).as_ref() == Some(&self.layout))
    }

    /// The layout `preset` makes of the open panes; `None` with one pane.
    fn preset_layout(&self, preset: LayoutPreset) -> Option<Layout> {
        let mut panes = Vec::new();
        collect_panes(&self.layout, &mut panes);
        if panes.len() < 2 {
            return None;
        }
        Some(match preset {
            LayoutPreset::SideBySide => chain(SplitDir::Horizontal, panes),
            LayoutPreset::Stacked => chain(SplitDir::Vertical, panes),
            LayoutPreset::Grid => {
                if panes.len() == 2 {
                    chain(SplitDir::Horizontal, panes)
                } else {
                    // Two per row; with three panes the second row has one.
                    let second = panes.split_off(2);
                    split_of(
                        SplitDir::Vertical,
                        0.5,
                        chain(SplitDir::Horizontal, panes),
                        chain(SplitDir::Horizontal, second),
                    )
                }
            }
            LayoutPreset::OneBigRest => {
                let at = panes.iter().position(|p| p.0 == self.focused).unwrap_or(0);
                let big = panes.remove(at);
                split_of(
                    SplitDir::Horizontal,
                    0.6,
                    leaf(big),
                    chain(SplitDir::Vertical, panes),
                )
            }
        })
    }

    /// The pane holding `tab`.
    pub fn pane_of(&self, tab: TabId) -> Option<PaneId> {
        pane_with_tab(&self.layout, tab)
    }

    pub fn focus(&mut self, pane: PaneId) {
        if find_pane(&self.layout, pane) {
            self.set_focused(pane);
        }
    }

    pub fn focused(&self) -> PaneId {
        self.focused
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.get(&id)
    }

    /// Every open tab, in no particular order.
    pub fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.values()
    }

    /// The tabs and active tab of `pane`, if it exists.
    pub fn pane(&self, pane: PaneId) -> Option<(&[TabId], Option<TabId>)> {
        fn find(l: &Layout, id: PaneId) -> Option<(&[TabId], Option<TabId>)> {
            match l {
                Layout::Pane {
                    id: i,
                    tabs,
                    active,
                } => (*i == id).then_some((tabs.as_slice(), *active)),
                Layout::Split { a, b, .. } => find(a, id).or_else(|| find(b, id)),
            }
        }
        find(&self.layout, pane)
    }

    /// The active tab of the focused pane.
    pub fn active_tab(&self) -> Option<TabId> {
        self.pane(self.focused).and_then(|(_, active)| active)
    }

    /// Goes to the next (`forward`) or previous tab of the focused pane's
    /// row, wrapping around: a host with its tools is one tab, and shows
    /// the tool it showed last. No-op on an empty pane.
    pub fn cycle(&mut self, forward: bool) {
        let entries = self.entries(self.focused);
        let n = entries.len();
        if n < 2 {
            return;
        }
        let cur = self
            .active_tab()
            .and_then(|a| entries.iter().position(|e| e.members.contains(&a)))
            .unwrap_or(0);
        let step = if forward { 1 } else { n - 1 };
        self.show_entry(&entries[(cur + step) % n]);
    }

    /// Closes the active tab of the focused pane, if any.
    pub fn close_active(&mut self) {
        if let Some(t) = self.active_tab() {
            self.close(t);
        }
    }

    /// What the user closing a tab does: a tab whose port forwards are
    /// running, or with unsaved changes, is not closed but remembered, for
    /// the window to confirm first. Returns whether it closed.
    pub fn request_close(&mut self, tab: TabId) -> bool {
        match self.tabs.get(&tab) {
            None => false,
            Some(t) if t.asks_to_close() => {
                if !self.close_requests.contains(&tab) {
                    self.close_requests.push(tab);
                }
                false
            }
            Some(_) => {
                self.close(tab);
                true
            }
        }
    }

    /// [`Self::request_close`] for the active tab of the focused pane.
    pub fn request_close_active(&mut self) {
        if let Some(t) = self.active_tab() {
            self.request_close(t);
        }
    }

    /// The tab waiting for the user to confirm its close, once.
    pub fn take_close_request(&mut self) -> Option<TabId> {
        (!self.close_requests.is_empty()).then(|| self.close_requests.remove(0))
    }

    pub fn set_forwards(&mut self, id: TabId, mark: ForwardMark) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.forwards = mark;
        }
    }

    /// Marks an editor tab with changes that are not saved; returns whether
    /// that is new.
    pub fn set_unsaved(&mut self, id: TabId, on: bool) -> bool {
        self.tabs
            .get_mut(&id)
            .is_some_and(|t| std::mem::replace(&mut t.unsaved, on) != on)
    }

    /// Marks a tab whose session runs on the OpnTerm server.
    pub fn set_on_server(&mut self, id: TabId, on: bool) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.on_server = on;
        }
    }

    /// Marks a tab whose alert fired (cleared when it is activated).
    pub fn set_attention(&mut self, tab: TabId, on: bool) {
        self.attention.retain(|t| *t != tab);
        if on && self.tabs.contains_key(&tab) {
            self.attention.push(tab);
        }
    }

    pub fn needs_attention(&self, tab: TabId) -> bool {
        self.attention.contains(&tab)
    }

    /// Every pane id, in layout order.
    pub fn pane_ids(&self) -> Vec<PaneId> {
        let mut parts = Vec::new();
        collect_panes(&self.layout, &mut parts);
        parts.into_iter().map(|(id, _, _)| id).collect()
    }

    /// The panes whose active tab is a terminal (per `is_terminal`), in
    /// layout order.
    pub fn terminal_panes_shown(&self, is_terminal: &dyn Fn(TabId) -> bool) -> Vec<PaneId> {
        self.pane_ids()
            .into_iter()
            .filter(|p| {
                self.pane(*p)
                    .and_then(|(_, active)| active)
                    .is_some_and(is_terminal)
            })
            .collect()
    }

    /// Whether the shared keyboard can be used: two or more panes show a
    /// terminal.
    pub fn shared_available(&self, is_terminal: &dyn Fn(TabId) -> bool) -> bool {
        self.terminal_panes_shown(is_terminal).len() >= 2
    }

    /// Turns the shared keyboard on with every pane that shows a terminal
    /// (per `is_terminal`) in the group, or off with an empty group. Fewer
    /// than two such panes: stays off.
    pub fn set_shared(&mut self, on: bool, is_terminal: &dyn Fn(TabId) -> bool) {
        self.shared_group.clear();
        self.shared = false;
        if !on {
            return;
        }
        self.shared_group = self.terminal_panes_shown(is_terminal);
        self.shared = self.shared_group.len() >= 2;
        if !self.shared {
            self.shared_group.clear();
        }
    }

    pub fn shared_on(&self) -> bool {
        self.shared
    }

    /// How many panes of the shared keyboard group show a live terminal
    /// ([`Tab::is_live_terminal`]): the panes typing reaches.
    pub fn shared_live_count(&self) -> usize {
        self.shared_panes()
            .into_iter()
            .filter(|p| {
                self.pane(*p)
                    .and_then(|(_, active)| active)
                    .and_then(|t| self.tab(t))
                    .is_some_and(Tab::is_live_terminal)
            })
            .count()
    }

    /// What to say about the shared keyboard; `None` while it is off.
    pub fn shared_note(&self) -> Option<SharedNote> {
        if !self.shared {
            return None;
        }
        let terminal = self
            .active_tab()
            .and_then(|t| self.tab(t))
            .is_some_and(Tab::is_live_terminal);
        Some(if terminal && !self.shared_group.contains(&self.focused) {
            SharedNote::NotThisPane
        } else {
            match self.shared_live_count() {
                n @ 2.. => SharedNote::On(n),
                _ => SharedNote::Waiting,
            }
        })
    }

    /// Whether sharing is on with fewer than two panes of the group holding
    /// a live terminal (sessions ended). One behind another tab of its pane
    /// (Files, say) counts: sharing waits for it.
    pub fn sharing_is_over(&self) -> bool {
        let holds = |p: &PaneId| {
            self.pane(*p).is_some_and(|(tabs, _)| {
                tabs.iter()
                    .any(|t| self.tab(*t).is_some_and(Tab::is_live_terminal))
            })
        };
        self.shared && self.shared_group.iter().filter(|p| holds(p)).count() < 2
    }

    /// Turns sharing off once it is over ([`Self::sharing_is_over`]). True
    /// when it did.
    pub fn end_sharing_if_alone(&mut self) -> bool {
        if self.sharing_is_over() {
            self.set_shared(false, &|_| false);
            return true;
        }
        false
    }

    /// Adds `pane` to the shared group, or removes it. While sharing is
    /// off, or for an unknown pane, nothing changes. Leaving fewer than two
    /// panes turns sharing off.
    pub fn toggle_shared_pane(&mut self, pane: PaneId) {
        if !self.shared || !find_pane(&self.layout, pane) {
            return;
        }
        if let Some(i) = self.shared_group.iter().position(|p| *p == pane) {
            self.shared_group.remove(i);
        } else {
            self.shared_group.push(pane);
        }
        if self.shared_group.len() < 2 {
            self.shared = false;
            self.shared_group.clear();
        }
    }

    /// The panes in the shared keyboard group, in layout order. Empty while
    /// sharing is off.
    pub fn shared_panes(&self) -> Vec<PaneId> {
        if !self.shared {
            return Vec::new();
        }
        let mut panes = self.pane_ids();
        panes.retain(|p| self.shared_group.contains(p));
        panes
    }

    /// Where a key typed in `from` goes: just `[from]`, unless sharing is on
    /// and `from`'s pane is in the group; then the active tab of every pane
    /// in the group, in layout order.
    pub fn input_targets(&self, from: TabId) -> Vec<TabId> {
        let in_group = self.shared
            && self
                .pane_of(from)
                .is_some_and(|p| self.shared_group.contains(&p));
        if !in_group {
            return vec![from];
        }
        self.shared_panes()
            .into_iter()
            .filter_map(|p| self.pane(p).and_then(|(_, active)| active))
            .collect()
    }

    pub fn set_status(&mut self, id: TabId, status: TabStatus) {
        if let Some(t) = self.tabs.get_mut(&id) {
            t.status = status;
        }
    }
}

impl Default for Workbench {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_with_opens_a_tab_of_that_kind_beside() {
        let mut wb = Workbench::new();
        let host = HostId(uuid::Uuid::from_u128(7));
        let first = wb.open(TabKind::Host(host), "web".into());
        let pane = wb.pane_of(first).unwrap();
        let (new_pane, tab) = wb
            .split_with(pane, SplitDir::Vertical, TabKind::Host(host), "web".into())
            .unwrap();
        assert_ne!(new_pane, pane);
        assert_eq!(wb.focused(), new_pane);
        assert_eq!(wb.active_tab(), Some(tab));
        assert_eq!(wb.tab(tab).unwrap().kind, TabKind::Host(host));
        assert_eq!(wb.pane_of(tab), Some(new_pane));
        assert!(matches!(
            wb.layout(),
            Layout::Split {
                dir: SplitDir::Vertical,
                ..
            }
        ));
        assert_eq!(
            wb.split_with(PaneId(99), SplitDir::Horizontal, TabKind::Local, "x".into()),
            None
        );
        // Closing the new tab removes its pane.
        wb.close(tab);
        assert!(matches!(wb.layout(), Layout::Pane { .. }));
        assert_eq!(wb.focused(), pane);
    }

    fn host(n: u128) -> HostId {
        HostId(uuid::Uuid::from_u128(n))
    }

    fn row(wb: &Workbench) -> Vec<TabId> {
        wb.entries(wb.focused()).iter().map(|e| e.lead).collect()
    }

    #[test]
    fn terminals_of_one_host_are_numbered_and_can_be_named() {
        let mut wb = Workbench::new();
        let a = wb.open(TabKind::Host(host(1)), "web".into());
        let b = wb.open(TabKind::Host(host(1)), "web".into());
        let label = |wb: &Workbench, t| wb.tab(t).unwrap().label();
        assert_eq!(
            (label(&wb, a), label(&wb, b)),
            ("web".into(), "web (2)".into())
        );
        // A number stays with its tab; a freed one is used again.
        wb.close(a);
        assert_eq!(label(&wb, b), "web (2)");
        let c = wb.open(TabKind::Host(host(1)), "web".into());
        assert_eq!(label(&wb, c), "web");
        wb.rename(b, "  patching ");
        assert_eq!(label(&wb, b), "patching");
        wb.rename(b, " ");
        assert_eq!(label(&wb, b), "web (2)");
        // Tools are not numbered.
        let f = wb.open(TabKind::Files(host(1)), "web".into());
        assert_eq!(label(&wb, f), "web");
    }

    #[test]
    fn a_tab_dropped_on_another_takes_its_place() {
        let mut wb = Workbench::new();
        let a = wb.open(TabKind::Host(host(1)), "a".into());
        let files = wb.open(TabKind::Files(host(1)), "a".into());
        let b = wb.open(TabKind::Local, "b".into());
        let c = wb.open(TabKind::Local, "c".into());
        wb.drop_on(a, c);
        assert_eq!(row(&wb), [b, c, a]);
        wb.drop_on(a, b);
        assert_eq!(row(&wb), [a, b, c]);
        assert_eq!(wb.entry_of(a).unwrap().members, [a, files]);
        assert_eq!(wb.active_tab(), Some(c));
        wb.drop_on(b, b);
        assert_eq!(row(&wb), [a, b, c]);
        // From another pane it joins that pane.
        let pane = wb.focused();
        wb.split_moving(c, pane, SplitDir::Horizontal, false);
        wb.drop_on(c, b);
        assert_eq!(wb.pane_count(), 1);
        assert_eq!(row(&wb), [a, c, b]);
    }

    #[test]
    fn the_first_terminal_keeps_its_tools_when_moved() {
        let mut wb = Workbench::new();
        let a = wb.open(TabKind::Host(host(1)), "a".into());
        let files = wb.open(TabKind::Files(host(1)), "a".into());
        let again = wb.open(TabKind::Host(host(1)), "a".into());
        wb.drop_on(again, a);
        assert_eq!(row(&wb), [again, a]);
        assert_eq!(wb.entry_of(files).unwrap().lead, a);
    }

    #[test]
    fn close_others_keeps_the_ones_that_ask() {
        let mut wb = Workbench::new();
        let a = wb.open(TabKind::Local, "a".into());
        let b = wb.open(TabKind::Host(host(1)), "b".into());
        let c = wb.open(TabKind::Local, "c".into());
        let d = wb.open(TabKind::Host(host(2)), "d".into());
        wb.set_forwards(a, ForwardMark::Running);
        wb.set_forwards(d, ForwardMark::Running);
        wb.request_close_others(c, true);
        assert_eq!(row(&wb), [a, b, c, d]);
        assert_eq!(wb.take_close_request(), Some(d));
        wb.request_close_others(c, false);
        assert_eq!(row(&wb), [a, c, d]);
        assert_eq!(wb.active_tab(), Some(c));
        assert_eq!(wb.take_close_request(), Some(a));
        assert_eq!(wb.take_close_request(), Some(d));
        assert_eq!(wb.take_close_request(), None);
        let closed: Vec<TabId> = wb.take_closed().iter().map(|t| t.id).collect();
        assert_eq!(closed, [b]);
        assert!(wb.take_closed().is_empty());
    }

    #[test]
    fn split_moving_takes_the_host_tools_along() {
        let mut wb = Workbench::new();
        let other = wb.open(TabKind::Local, "zsh".into());
        let term = wb.open(TabKind::Host(host(1)), "Prox A".into());
        let files = wb.open(TabKind::Files(host(1)), "Prox A Files".into());
        let pane = wb.focused();
        let new = wb
            .split_moving(term, pane, SplitDir::Horizontal, true)
            .unwrap();
        assert_eq!(wb.pane_of(term), Some(new));
        assert_eq!(wb.pane_of(files), Some(new));
        assert_eq!(wb.pane_of(other), Some(pane));
        assert_eq!(wb.active_tab(), Some(term));
        // `before`: the new pane is on the left.
        match wb.layout() {
            Layout::Split { a, .. } => {
                assert!(matches!(**a, Layout::Pane { id, .. } if id == new))
            }
            l => panic!("{l:?}"),
        }
        // The only entry of a pane cannot be split off it.
        assert_eq!(wb.split_moving(term, new, SplitDir::Vertical, false), None);
    }

    #[test]
    fn split_moving_from_another_pane_reuses_its_slot_at_the_limit() {
        let mut wb = Workbench::new();
        let first = wb.open(TabKind::Local, "1".into());
        let p1 = wb.focused();
        for _ in 0..3 {
            wb.split(wb.focused(), SplitDir::Horizontal);
        }
        assert_eq!(wb.pane_count(), MAX_PANES);
        let lone = wb.active_tab().unwrap();
        let from = wb.focused();
        // Moving a pane's only entry next to another pane: the count stays.
        let new = wb
            .split_moving(lone, p1, SplitDir::Vertical, false)
            .unwrap();
        assert_eq!(wb.pane_count(), MAX_PANES);
        assert!(!wb.pane_ids().contains(&from));
        assert_eq!(wb.pane_of(lone), Some(new));
        // A pane with two entries at the limit: no room.
        wb.open(TabKind::Local, "2".into());
        assert_eq!(wb.split_moving(first, p1, SplitDir::Vertical, false), None);
    }

    #[test]
    fn move_entry_moves_into_another_pane() {
        let mut wb = Workbench::new();
        let a = wb.open(TabKind::Host(host(1)), "A".into());
        let p1 = wb.focused();
        let p2 = wb.split(p1, SplitDir::Horizontal);
        let local = wb.active_tab().unwrap();
        wb.move_entry(a, p2);
        assert_eq!(wb.pane_of(a), Some(p2));
        assert_eq!(wb.pane_count(), 1, "the emptied pane is removed");
        assert_eq!(wb.focused(), p2);
        assert_eq!(wb.pane(p2).unwrap().0, &[local, a]);
    }
}
