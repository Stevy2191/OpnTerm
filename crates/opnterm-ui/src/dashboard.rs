// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dashboard tab (Task 5 of the Dashboard plan): summary cards, what
//! needs attention, recent activity, and the host list with fixed columns.
//!
//! The view model is built in `opnterm-state` ([`build_with`]); this view
//! only feeds it and draws it:
//!
//! - New samples come from [`CollectorRunner::subscribe`], in batches; each
//!   batch updates a short per-host history and rebuilds the model once
//!   (500 hosts take well under 10 ms).
//! - The device store is read only when a workspace is unlocked (its last
//!   samples) and when something may have been logged (recent activity),
//!   never while drawing.
//! - The list is a `uniform_list` (only visible rows are drawn) with fixed
//!   column widths: a row without a value draws an empty bar and "—", so
//!   CPU, memory and disk stay aligned whatever a host's status.
//! - Nothing here signs in or asks anything: "Sign in needed" and "Host key
//!   changed" only say so; connecting from the row's menu is the fix.
//! - A host that answers but gives no metrics (a switch or router whose
//!   SSH opens a vendor command line) is drawn as up/down only; the badge
//!   and the name's tooltips say why ([`HostRow::explanation`]).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point,
    Render, ScrollStrategy, StatefulInteractiveElement, Styled, Task, UniformListDecoration,
    UniformListScrollHandle, WeakEntity, Window, anchored, canvas, deferred, div,
    prelude::FluentBuilder, px, relative, uniform_list,
};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::metrics_store::Activity;
use opnterm_core::model::{Inheritable, Protocol};
use opnterm_metrics::HostSample;
use opnterm_state::dashboard::{
    Badge, Coverage, DashboardModel, DashboardPrefs, DashboardView as View, Filter, Grouping,
    HostRow, HostView, Options, Scope, Summary, ViewMenuItem, age_text, build_from_history,
    bytes_text, host_views, push_history, scope_of, seed_history, summary_line, uptime_text,
    view_menu,
};
use opnterm_state::now_ms;
use opnterm_state::sidebar::SidebarScope;
use opnterm_state::{AppData, Layout, Limits, TabKind, Workbench};

use crate::collector_runner::{CollectorRunner, HostUpdate};
use crate::settings::AppSettings;
use crate::sidebar::{SidebarEvent, TunnelMark};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{caption, pill, segment, segments, tooltip};

/// How often ages ("3 min ago") and recent activity are brought up to
/// date while the Dashboard is shown.
const AGE_REFRESH: Duration = Duration::from_secs(15);
/// New samples rebuild the model at most this often.
const REBUILD_EVERY: Duration = Duration::from_millis(300);
/// List choices (sort, density, collapsed groups) are saved this long
/// after the last change.
const SAVE_PREFS_AFTER: Duration = Duration::from_secs(2);
/// Row height, normal and compact (group headers are as tall).
const ROW_H: f32 = 44.0;
const ROW_H_COMPACT: f32 = 26.0;

/// Column widths in points. The name column takes what is left.
mod col {
    pub const DOT: f32 = 18.0;
    pub const NAME_MIN: f32 = 120.0;
    pub const ADDRESS: f32 = 150.0;
    pub const CPU: f32 = 110.0;
    pub const MEMORY: f32 = 150.0;
    pub const DISK: f32 = 160.0;
    pub const FULLEST: f32 = 150.0;
    pub const DOCKER: f32 = 100.0;
    pub const UPTIME: f32 = 90.0;
    pub const BADGE: f32 = 128.0;
    pub const GAP: f32 = 10.0;
}

/// The list's columns: which optional ones fit and how wide each is,
/// decided once per frame for the whole list (never per row) from the
/// list's measured width. Narrow lists first drop Address, Uptime, Docker
/// and Fullest disk, then use narrower columns, then drop Memory; CPU, Disk
/// and the status badge always stay.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Columns {
    /// Hosts are indented under group headers.
    indent: bool,
    fullest: bool,
    address: bool,
    docker: bool,
    uptime: bool,
    memory: bool,
    name_min: f32,
    cpu: f32,
    mem: f32,
    disk: f32,
    badge: f32,
    gap: f32,
}

impl Columns {
    const WIDE: Columns = Columns {
        indent: false,
        fullest: false,
        address: false,
        docker: false,
        uptime: false,
        memory: true,
        name_min: col::NAME_MIN,
        cpu: col::CPU,
        mem: col::MEMORY,
        disk: col::DISK,
        badge: col::BADGE,
        gap: col::GAP,
    };
    const NARROW: Columns = Columns {
        indent: false,
        fullest: false,
        address: false,
        docker: false,
        uptime: false,
        memory: true,
        name_min: 70.0,
        cpu: 64.0,
        mem: 92.0,
        disk: 76.0,
        badge: 96.0,
        gap: 6.0,
    };

    /// Width of the columns always shown, with the row's padding.
    fn base(&self) -> f32 {
        let cells = [col::DOT, self.name_min, self.cpu, self.disk, self.badge];
        let mem = if self.memory {
            self.mem + self.gap
        } else {
            0.0
        };
        cells.iter().sum::<f32>() + mem + (cells.len() - 1) as f32 * self.gap + 26.0
    }

    /// The optional columns left out at this width, in the header's
    /// order (#60): the header says so, and each row's tooltip has their
    /// values.
    fn hidden(&self) -> Vec<&'static str> {
        [
            (!self.address, "Address"),
            (!self.memory, "Memory"),
            (!self.fullest, "Fullest disk"),
            (!self.docker, "Docker"),
            (!self.uptime, "Uptime"),
        ]
        .into_iter()
        .filter_map(|(hidden, name)| hidden.then_some(name))
        .collect()
    }

    /// The values of the hidden columns for one row, a line each.
    fn hidden_values(&self, r: &HostRow) -> String {
        let dash = || "\u{2014}".to_string();
        self.hidden()
            .into_iter()
            .map(|name| {
                let v = match name {
                    "Address" => r.address.clone(),
                    "Memory" => mem_value(r).map_or_else(dash, |v| v.1),
                    "Fullest disk" => fullest_value(r).map_or_else(dash, |v| v.1),
                    "Docker" => r
                        .docker
                        .map_or_else(dash, |(ok, all)| format!("{ok}/{all} healthy")),
                    _ => r.uptime.map_or_else(dash, uptime_text),
                };
                format!("{name}: {v}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn for_width(w: f32) -> Self {
        let mut c = Columns::WIDE;
        if c.base() > w {
            c = Columns::NARROW;
            if c.base() > w {
                c.memory = false;
            }
            return c;
        }
        let mut left = w - c.base();
        let gap = c.gap;
        let mut take = |need: f32| {
            let ok = left >= need + gap;
            if ok {
                left -= need + gap;
            }
            ok
        };
        c.fullest = take(col::FULLEST);
        c.address = take(col::ADDRESS);
        c.uptime = take(col::UPTIME);
        c.docker = take(col::DOCKER);
        c
    }
}

/// One line of the list: a group header or a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Group(usize),
    Row(usize, usize),
}

/// What the Dashboard tells the window besides [`SidebarEvent`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashboardEvent {
    /// The locked state's "Use Touch ID" button was pressed, for this
    /// workspace.
    UseTouchId(WorkspaceId),
}

/// The menu of a row (right-click) or of a card's more button.
pub(crate) struct RowMenu {
    pub(crate) host: HostId,
    pub(crate) workspace: WorkspaceId,
    pub(crate) position: Point<Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowAction {
    Terminal,
    Files,
    Metrics,
    MetricsOff,
    MetricsOn,
    CopyAddress,
}

/// Data revision, limits and the unlocked workspaces (by unlock).
type BuiltFrom = (u64, Limits, Vec<(WorkspaceId, u64)>);

/// Whether a Dashboard tab is the active tab of any pane.
fn dashboard_shown(wb: &Workbench) -> bool {
    fn walk(l: &Layout, wb: &Workbench) -> bool {
        match l {
            Layout::Pane { active, .. } => active
                .and_then(|t| wb.tab(t))
                .is_some_and(|t| t.kind == TabKind::Dashboard),
            Layout::Split { a, b, .. } => walk(a, wb) || walk(b, wb),
        }
    }
    walk(wb.layout(), wb)
}

/// The Dashboard tab's view. One per window; it lives as long as the
/// window, so reopening the tab keeps the history.
pub struct DashboardView {
    pub(crate) data: Entity<AppData>,
    focus: FocusHandle,
    pub(crate) filter: Entity<TextField>,
    /// Recent samples per host, oldest first.
    pub(crate) history: HashMap<HostId, Vec<HostSample>>,
    /// Workspaces (by unlock) whose stored samples were read.
    seeded: HashSet<(WorkspaceId, u64)>,
    /// What the host list was built from: data revision, limits and the
    /// unlocked workspaces.
    built_from: Option<BuiltFrom>,
    scope: Scope,
    /// The hosts of every unlocked workspace (the offline rule needs them
    /// all; the scope picks the rows).
    views: Rc<Vec<HostView>>,
    /// The list's choices, saved to the settings a little later.
    pub(crate) prefs: DashboardPrefs,
    save_prefs: Option<Task<()>>,
    /// A Dashboard tab is shown in some pane: rebuilds wait until it is.
    visible: bool,
    /// New samples (or a change) not in the model yet.
    dirty: bool,
    /// The activity list may be out of date.
    activity_dirty: bool,
    last_build: Instant,
    rebuild_task: Option<Task<()>>,
    /// The host list's width at the last layout (0 before the first).
    pub(crate) list_width: Rc<Cell<f32>>,
    activity: Vec<Activity>,
    pub(crate) model: Rc<DashboardModel>,
    items: Rc<Vec<Item>>,
    pub(crate) selected: Option<HostId>,
    /// The View menu is open.
    menu: bool,
    /// When a click outside last closed it: the click on the View button
    /// that did so must not open it again.
    menu_closed_at: Option<Instant>,
    pub(crate) row_menu: Option<RowMenu>,
    scroll: UniformListScrollHandle,
    /// The hosts' tunnels, set by the window (the Tunnels card button).
    pub(crate) tunnels: HashMap<HostId, TunnelMark>,
    /// Touch ID can unlock the shown locked workspace (a keychain item
    /// exists; see `refresh_touch_id`).
    pub(crate) touch_id_available: bool,
    /// The locked workspace `touch_id_available` was last checked for.
    touch_id_for: Option<WorkspaceId>,
    /// Attention first: the whole "Recent activity" list is open.
    pub(crate) show_all_activity: bool,
    _tasks: Vec<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

impl EventEmitter<SidebarEvent> for DashboardView {}
impl EventEmitter<DashboardEvent> for DashboardView {}

impl Focusable for DashboardView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DashboardView {
    pub fn new(
        data: Entity<AppData>,
        workbench: Entity<Workbench>,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter =
            cx.new(|cx| TextField::new("", cx).placeholder("Filter hosts by name or address"));
        let rx = CollectorRunner::subscribe(cx);
        let samples = cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                if this.update(cx, |v, cx| v.on_samples(batch, cx)).is_err() {
                    break;
                }
            }
        });
        let ages = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AGE_REFRESH).await;
                let alive = this.update(cx, |v, cx| {
                    // Connections and transfers are logged elsewhere.
                    v.activity_dirty = true;
                    v.dirty = true;
                    if v.visible {
                        v.refresh(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut subs = vec![
            cx.observe(&data, |v: &mut Self, _, cx| v.data_changed(cx)),
            // Only the limits matter here (cheap to compare).
            cx.observe_global::<AppSettings>(|v: &mut Self, cx| v.data_changed(cx)),
            // Settings turned a Touch ID item off.
            cx.observe_global::<crate::settings::TouchIdChanged>(|v: &mut Self, cx| {
                v.refresh_touch_id(true, cx)
            }),
            cx.observe(&workbench, |v: &mut Self, wb, cx| {
                let shown = dashboard_shown(wb.read(cx));
                if shown != v.visible {
                    v.visible = shown;
                    if shown {
                        v.refresh(cx);
                    }
                }
            }),
            cx.subscribe(&filter, |v: &mut Self, f, e: &TextFieldEvent, cx| match e {
                TextFieldEvent::Cancel => f.update(cx, |f, cx| f.set_text("", cx)),
                _ => v.rebuild(cx),
            }),
        ];
        // Watched networks' alerts are listed under Needs attention (#30).
        if let Some(w) = cx
            .try_global::<crate::network_watch::WatchHandle>()
            .cloned()
        {
            subs.push(cx.observe(&w.0, |_, _, cx| cx.notify()));
        }
        let visible = dashboard_shown(workbench.read(cx));
        let mut v = DashboardView {
            data,
            focus: cx.focus_handle(),
            filter,
            history: HashMap::new(),
            seeded: HashSet::new(),
            built_from: None,
            scope: Scope::default(),
            views: Rc::new(Vec::new()),
            prefs: AppSettings::get(cx).dashboard,
            save_prefs: None,
            visible,
            dirty: true,
            activity_dirty: true,
            last_build: Instant::now(),
            rebuild_task: None,
            list_width: Rc::new(Cell::new(0.0)),
            activity: Vec::new(),
            model: Rc::new(DashboardModel::default()),
            items: Rc::new(Vec::new()),
            selected: None,
            menu: false,
            menu_closed_at: None,
            row_menu: None,
            scroll: UniformListScrollHandle::new(),
            tunnels: HashMap::new(),
            touch_id_available: false,
            touch_id_for: None,
            show_all_activity: false,
            _tasks: vec![samples, ages],
            _subs: subs,
        };
        v.data_changed(cx);
        v
    }

    /// The hosts' tunnels, for the Tunnels button of a card.
    pub fn set_tunnels(&mut self, tunnels: HashMap<HostId, TunnelMark>, cx: &mut Context<Self>) {
        if self.tunnels != tunnels {
            self.tunnels = tunnels;
            cx.notify();
        }
    }

    /// Whether the locked state offers "Use Touch ID".
    pub fn set_touch_id_available(&mut self, available: bool, cx: &mut Context<Self>) {
        if self.touch_id_available != available {
            self.touch_id_available = available;
            cx.notify();
        }
    }

    /// Looks for a Touch ID item of the locked workspace shown. Only when
    /// that workspace changed, unless `force` (an unlock attempt may have
    /// forgotten the item). Reading the keychain never prompts.
    pub fn refresh_touch_id(&mut self, force: bool, cx: &mut Context<Self>) {
        let ws = self.locked_workspace(cx).map(|(w, _, _)| w);
        if !force && ws == self.touch_id_for {
            return;
        }
        self.touch_id_for = ws;
        let on =
            cfg!(target_os = "macos") && ws.is_some_and(|w| opnterm_vault::biometric::has(w.0));
        self.set_touch_id_available(on, cx);
    }

    /// Focuses the filter field (⌘F on the Dashboard).
    pub fn focus_filter(&self, window: &mut Window, cx: &mut App) {
        self.filter.update(cx, |f, cx| f.focus(window, cx));
    }

    /// The data, the unlocked workspaces or the limits changed: rebuild the
    /// host list, read the stored samples of newly unlocked workspaces and
    /// the recent activity.
    fn data_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_touch_id(false, cx);
        let settings = AppSettings::get(cx);
        let d = self.data.read(cx);
        let unlocked: Vec<(WorkspaceId, u64)> = d
            .workspaces()
            .iter()
            .filter_map(|w| d.unlock_generation(w.id).map(|g| (w.id, g)))
            .collect();
        let key = (d.revision(), settings.dashboard.limits, unlocked.clone());
        if self.built_from.as_ref() == Some(&key) {
            return;
        }
        {
            self.built_from = Some(key);
            self.prefs.limits = settings.dashboard.limits;
            // The account switcher is gone: the Dashboard covers every
            // workspace (the saved scope stays in the settings file).
            self.scope = scope_of(d, SidebarScope::All);
            let everything = Scope {
                name: String::new(),
                workspaces: unlocked.iter().map(|(w, _)| *w).collect(),
            };
            self.views = Rc::new(host_views(d, &everything));
            // Locked workspaces: forget their samples; they are read again
            // from the device at the next unlock.
            self.seeded.retain(|s| unlocked.contains(s));
            let mut live: HashSet<HostId> = HashSet::new();
            for (ws, _) in &unlocked {
                if let Some(s) = d.snapshot(*ws) {
                    live.extend(s.hosts.iter().map(|h| h.id));
                }
            }
            self.history.retain(|h, _| live.contains(h));
            for (ws, generation) in &unlocked {
                if !self.seeded.insert((*ws, *generation)) {
                    continue;
                }
                if let Ok(stored) = d.store().samples::<HostSample>(*ws) {
                    for s in stored {
                        if live.contains(&s.host) {
                            seed_history(self.history.entry(s.host).or_default(), s);
                        }
                    }
                }
            }
            // What the collector already has (newer than the store).
            for h in &live {
                if let Some(s) = CollectorRunner::latest(*h, cx) {
                    push_history(self.history.entry(*h).or_default(), s);
                }
            }
            self.activity_dirty = true;
        }
        self.dirty = true;
        self.refresh(cx);
    }

    /// Brings the model up to date now, if the Dashboard is shown.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        if self.activity_dirty {
            self.reload_activity(cx);
        }
        if self.dirty {
            self.rebuild(cx);
        }
    }

    /// Rebuilds soon: at most every [`REBUILD_EVERY`], and only while the
    /// Dashboard is shown (it rebuilds when it is shown again).
    fn request_rebuild(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        if !self.visible || self.rebuild_task.is_some() {
            return;
        }
        let wait = REBUILD_EVERY.saturating_sub(self.last_build.elapsed());
        self.rebuild_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |v, cx| {
                v.rebuild_task = None;
                v.refresh(cx);
            });
        }));
    }

    fn on_samples(&mut self, batch: Vec<HostUpdate>, cx: &mut Context<Self>) {
        let mut changed = false;
        for u in batch {
            let h = self.history.entry(u.sample.host).or_default();
            if h.last().is_none_or(|l| l.status != u.sample.status) {
                changed = true;
            }
            push_history(h, u.sample);
        }
        // An up/down change may have been logged.
        if changed {
            self.activity_dirty = true;
        }
        self.request_rebuild(cx);
    }

    /// Reads the scope's recent activity from the device store (when shown:
    /// on open, after a change and every few seconds; never while drawing).
    fn reload_activity(&mut self, cx: &App) {
        self.activity_dirty = false;
        self.activity = self
            .data
            .read(cx)
            .store()
            .recent_activity_in(
                &self.scope.workspaces,
                opnterm_state::dashboard::ACTIVITY_SHOWN,
            )
            .unwrap_or_default();
    }

    fn options(&self, cx: &App) -> Options {
        let p = self.prefs.clone();
        let mut o = Options::from_limits(p.limits);
        o.sort = p.sort;
        o.grouping = p.grouping;
        o.filter = Filter {
            text: self.filter.read(cx).text().to_string(),
            attention_only: p.attention_only,
        };
        o.folds = p.folds;
        o
    }

    /// Rebuilds the model from what is held (no store reads).
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.dirty = false;
        self.last_build = Instant::now();
        let opts = self.options(cx);
        let model = build_from_history(
            &self.scope,
            &self.views,
            &self.history,
            &self.activity,
            now_ms(),
            &opts,
        );
        let mut items = Vec::with_capacity(model.hosts.len() + model.groups.len());
        let headers = opts.grouping != Grouping::None;
        for (gi, g) in model.groups.iter().enumerate() {
            if headers {
                items.push(Item::Group(gi));
            }
            if !g.collapsed || !headers {
                items.extend((0..g.rows.len()).map(|ri| Item::Row(gi, ri)));
            }
        }
        self.model = Rc::new(model);
        self.items = Rc::new(items);
        cx.notify();
    }

    /// Changes a list choice: applied at once, saved (without touching
    /// the theme) a little after the last change.
    pub(crate) fn set_prefs(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut DashboardPrefs),
    ) {
        self.menu = false;
        f(&mut self.prefs);
        self.rebuild(cx);
        self.save_prefs = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_PREFS_AFTER).await;
            let _ = this.update(cx, |v, cx| {
                let p = v.prefs.clone();
                AppSettings::update_quietly(cx, |s| {
                    let d = &mut s.dashboard;
                    d.compact = p.compact;
                    d.grouping = p.grouping;
                    d.sort = p.sort;
                    d.attention_only = p.attention_only;
                    d.folds = p.folds;
                    d.view = p.view;
                });
            });
        }));
    }

    pub(crate) fn toggle_group(&mut self, key: String, cx: &mut Context<Self>) {
        self.set_prefs(cx, |p| p.folds.toggle(&key));
    }

    /// "Collapse all" (`true`) or "Expand all": every group shown now.
    fn set_all_groups(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let keys = model.groups.iter().map(|g| g.key.as_str());
        self.set_prefs(cx, |p| p.folds.set_all(keys, collapsed));
    }

    /// Selects a host's row and scrolls to it (its group is opened).
    pub(crate) fn reveal(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.selected = Some(host);
        let group = self
            .model
            .groups
            .iter()
            .find(|g| g.rows.iter().any(|r| r.host == host));
        if let Some(g) = group
            && g.collapsed
        {
            let key = g.key.clone();
            self.toggle_group(key, cx);
        }
        let ix = self.items.iter().position(|it| match it {
            Item::Row(g, r) => self.model.groups[*g].rows[*r].host == host,
            Item::Group(_) => false,
        });
        if let Some(ix) = ix {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn row_action(&mut self, action: RowAction, cx: &mut Context<Self>) {
        let Some(menu) = self.row_menu.take() else {
            return;
        };
        match action {
            RowAction::Terminal => cx.emit(SidebarEvent::OpenHost(menu.workspace, menu.host)),
            RowAction::Files => cx.emit(SidebarEvent::OpenFiles(menu.workspace, menu.host)),
            RowAction::Metrics => cx.emit(SidebarEvent::OpenMetrics(menu.workspace, menu.host)),
            RowAction::MetricsOff | RowAction::MetricsOn => {
                let on = action == RowAction::MetricsOn;
                let host = self
                    .data
                    .read(cx)
                    .snapshot(menu.workspace)
                    .and_then(|s| s.hosts.iter().find(|h| h.id == menu.host).cloned());
                if let Some(mut h) = host {
                    h.settings.metrics = Inheritable::Value(on);
                    let r = self.data.update(cx, |d, cx| {
                        let r = d.save_host(&h);
                        cx.notify();
                        r
                    });
                    match r {
                        Ok(()) => crate::level2_dialogs::push_host_scope(&self.data, &h, cx),
                        Err(e) => eprintln!("OpnTerm: could not save the host: {e}"),
                    }
                }
            }
            RowAction::CopyAddress => {
                if let Some(h) = self.views.iter().find(|v| v.host == menu.host) {
                    cx.write_to_clipboard(ClipboardItem::new_string(h.address.clone()));
                }
            }
        }
        cx.notify();
    }
}

// --- Drawing ------------------------------------------------------------

pub(crate) fn status_color(b: Badge, theme: &Theme) -> Hsla {
    match b {
        Badge::Online | Badge::Reachable => theme.success,
        Badge::Down => theme.danger,
        Badge::SignIn | Badge::HostKeyChanged => theme.warning,
        Badge::NotSupported => theme.success.opacity(0.6),
        Badge::NotChecked | Badge::Unknown | Badge::LastKnown => theme.text_muted,
    }
}

pub(crate) fn level_color(pct: f32, theme: &Theme) -> Hsla {
    if pct >= 95.0 {
        theme.danger
    } else if pct >= 90.0 {
        theme.warning
    } else {
        theme.accent
    }
}

/// A bar with its text: above it (normal rows) or beside it (compact).
/// `None` draws an empty track and "—".
fn meter(value: Option<(f32, String)>, width: f32, compact: bool, theme: &Theme) -> gpui::Div {
    let track = div()
        .h(px(if compact { 4.0 } else { 5.0 }))
        .rounded_full()
        .bg(theme.bg_input)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden();
    let (track, text) = match value {
        Some((pct, text)) => (
            track.child(
                div()
                    .h_full()
                    .w(relative((pct / 100.0).clamp(0.0, 1.0)))
                    .bg(level_color(pct, theme)),
            ),
            div().text_color(theme.text).child(text),
        ),
        None => (track, div().text_color(theme.text_muted).child("\u{2014}")),
    };
    let text = text
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .text_size(px(11.5));
    let cell = div().w(px(width)).flex_shrink_0().min_w_0();
    if compact {
        cell.flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(track.w(px(40.0)).flex_shrink_0())
            .child(text.flex_1().min_w_0())
    } else {
        cell.flex()
            .flex_col()
            .justify_center()
            .gap(px(3.0))
            .child(text)
            .child(track.w_full())
    }
}

/// A fixed-width text cell, "—" when empty.
fn text_cell(text: Option<String>, width: f32, theme: &Theme) -> gpui::Div {
    let d = div()
        .w(px(width))
        .flex_shrink_0()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(12.0));
    match text {
        Some(t) => d.text_color(theme.text).child(t),
        None => d.text_color(theme.text_muted).child("\u{2014}"),
    }
}

fn cpu_value(r: &HostRow) -> Option<(f32, String)> {
    r.cpu.map(|c| (c, format!("{c:.0} %")))
}

fn mem_value(r: &HostRow) -> Option<(f32, String)> {
    r.mem.filter(|(_, t)| *t > 0).map(|(u, t)| {
        let pct = (u as f64 * 100.0 / t as f64) as f32;
        // "3.1 / 8.0 GiB"
        let used = bytes_text(u);
        let total = bytes_text(t);
        let unit_used = used.rsplit(' ').next().unwrap_or("");
        let unit_total = total.rsplit(' ').next().unwrap_or("");
        let text = if unit_used == unit_total {
            format!("{} / {}", used.trim_end_matches(unit_used).trim(), total)
        } else {
            format!("{used} / {total}")
        };
        (pct, text)
    })
}

/// All the host's filesystems together: "58 % of 210 GiB".
fn disk_value(r: &HostRow) -> Option<(f32, String)> {
    let (_, total) = r.disk_total?;
    let p = r.disk_percent()?;
    Some((f32::from(p), format!("{p} % of {}", size_text(total))))
}

/// A disk size, short: "7.8 TiB", "550 GiB", "8.5 GiB".
fn size_text(kib: u64) -> String {
    let gib = kib as f64 / (1024.0 * 1024.0);
    let (v, unit) = if gib >= 1024.0 {
        (gib / 1024.0, "TiB")
    } else {
        (gib, "GiB")
    };
    if v >= 10.0 {
        format!("{v:.0} {unit}")
    } else {
        format!("{v:.1} {unit}")
    }
}

/// The fullest filesystem: "92 % /srv/backup".
fn fullest_value(r: &HostRow) -> Option<(f32, String)> {
    r.disk_worst
        .as_ref()
        .map(|(m, p)| (f32::from(*p), format!("{p} % {m}")))
}

/// The list's column header.
fn header_row(cols: Columns, theme: &Theme) -> gpui::Div {
    let h = |label: &'static str, w: f32| {
        div()
            .w(px(w))
            .flex_shrink_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(label)
    };
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(cols.gap))
        .px(px(12.0))
        .py(px(5.0))
        .text_size(px(11.0))
        .text_color(theme.text_muted)
        .border_b_1()
        .border_color(theme.border)
        .child(div().w(px(col::DOT)).flex_shrink_0())
        .child(
            div()
                .flex_1()
                .min_w(px(cols.name_min))
                .overflow_hidden()
                .child("Host"),
        )
        .when(cols.address, |d| d.child(h("Address", col::ADDRESS)))
        .child(h("CPU", cols.cpu))
        .when(cols.memory, |d| d.child(h("Memory", cols.mem)))
        .child(h("Disk", cols.disk))
        .when(cols.fullest, |d| d.child(h("Fullest disk", col::FULLEST)))
        .when(cols.docker, |d| d.child(h("Docker", col::DOCKER)))
        .when(cols.uptime, |d| d.child(h("Uptime", col::UPTIME)))
        .child(h("Status", cols.badge))
        .children(hidden_marker(cols, theme))
}

/// "+3" at the header's end when columns are left out (#60), naming them.
fn hidden_marker(cols: Columns, theme: &Theme) -> Option<gpui::Stateful<gpui::Div>> {
    let hidden = cols.hidden();
    if hidden.is_empty() {
        return None;
    }
    Some(
        div()
            .id("dash-hidden-cols")
            .flex_shrink_0()
            .px(px(5.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text_muted)
            .child(format!("+{}", hidden.len()))
            .tooltip(tooltip(format!(
                "Hidden at this width: {}. Point at a host to see them, or make the window \
                 wider.",
                hidden.join(", ")
            ))),
    )
}

pub(crate) fn group_header(
    model: &DashboardModel,
    gi: usize,
    height: f32,
    view: WeakEntity<DashboardView>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let g = &model.groups[gi];
    // Down hosts and those needing attention in red, so collapsing a
    // group hides nothing wrong in it.
    let mut counts = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .gap(px(4.0))
        .whitespace_nowrap()
        .text_size(px(11.0))
        .text_color(theme.text_muted);
    for (i, (text, problem)) in opnterm_state::dashboard::group_counts(g)
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            counts = counts.child("\u{b7}");
        }
        counts = counts.child(if problem {
            div()
                .text_color(theme.danger)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(text)
        } else {
            div().child(text)
        });
    }
    let key = g.key.clone();
    // A group reads as a heading, not a host: an accent bar and folder on
    // the left, the folder's name in the accent colour, the counts muted,
    // and its hosts indented below it.
    div()
        .id(("dash-group", gi))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .h(px(height))
        .w_full()
        .relative()
        .px(px(12.0))
        .bg(theme.bg_panel)
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(12.0))
        .cursor_pointer()
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(3.0))
                .bg(theme.accent),
        )
        .child(
            div()
                .w(px(col::DOT))
                .flex_shrink_0()
                .text_color(theme.text_muted)
                .child(if g.collapsed { "\u{25b8}" } else { "\u{25be}" }),
        )
        .child(crate::sidebar::folder_glyph(crate::chrome::folder_color(theme)).flex_shrink_0())
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(crate::chrome::folder_color(theme))
                .child(g.title.clone()),
        )
        .child(counts)
        .on_click(move |_, _, cx| {
            let key = key.clone();
            let _ = view.update(cx, |v, cx| v.toggle_group(key, cx));
        })
}

/// Keeps the header of the group at the top of the list in view.
struct StickyHeader {
    items: Rc<Vec<Item>>,
    model: Rc<DashboardModel>,
    height: f32,
    view: WeakEntity<DashboardView>,
    theme: Theme,
}

impl UniformListDecoration for StickyHeader {
    fn compute(
        &self,
        visible_range: Range<usize>,
        bounds: Bounds<Pixels>,
        scroll_offset: Point<Pixels>,
        _item_height: Pixels,
        _item_count: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        // The group of the topmost visible line.
        let gi = self.items.get(visible_range.start).map(|it| match it {
            Item::Group(g) | Item::Row(g, _) => *g,
        });
        let Some(gi) = gi.filter(|_| scroll_offset.y < px(0.0)) else {
            return div().into_any_element();
        };
        div()
            .w(bounds.size.width)
            .mt(-scroll_offset.y)
            .child(
                group_header(&self.model, gi, self.height, self.view.clone(), &self.theme)
                    .occlude(),
            )
            .into_any_element()
    }
}

/// The View button's text: "View: Blocks \u{b7} Group by folder", "View: Group
/// by folder \u{b7} Sort by status", "View" for Attention first (it has no
/// list to group or sort), then a \u{25be}.
fn view_label(p: &DashboardPrefs) -> String {
    let group = format!("Group by {}", p.grouping.label().to_lowercase());
    let sort = format!("Sort by {}", p.sort.label().to_lowercase());
    match p.view {
        View::Blocks => format!("View: Blocks \u{b7} {group} \u{25be}"),
        View::List => format!("View: {group} \u{b7} {sort} \u{25be}"),
        View::Attention => "View \u{25be}".to_string(),
    }
}

/// A View menu entry's section heading (`None` for the plain entries at
/// the end) and its label.
fn menu_entry(item: ViewMenuItem) -> (Option<&'static str>, String) {
    match item {
        ViewMenuItem::View(v) => (Some("View"), v.label().to_string()),
        ViewMenuItem::Group(g) => (Some("Group by"), g.label().to_string()),
        ViewMenuItem::Sort(s) => (Some("Sort by"), s.label().to_string()),
        ViewMenuItem::Compact(_) => (None, "Compact rows".to_string()),
        ViewMenuItem::StartCollapsed(_) => (None, "Start groups collapsed".to_string()),
        ViewMenuItem::CollapseAll => (None, "Collapse all".to_string()),
        ViewMenuItem::ExpandAll => (None, "Expand all".to_string()),
        ViewMenuItem::Columns => (None, "Columns\u{2026}".to_string()),
    }
}

/// What the list shows at this width, for the "Columns\u{2026}" entry:
/// "CPU, Memory, Disk +3" (the always-shown ones, then how many more fit).
fn columns_summary(c: Columns) -> String {
    let mut names = vec!["CPU"];
    if c.memory {
        names.push("Memory");
    }
    names.push("Disk");
    let more = [c.address, c.fullest, c.docker, c.uptime]
        .into_iter()
        .filter(|on| *on)
        .count();
    let mut out = names.join(", ");
    if more > 0 {
        out.push_str(&format!(" +{more}"));
    }
    out
}

/// The one line under the title: [`summary_line`], with the count of hosts
/// online as "\u{2014}" while this computer is offline (it shows the last
/// known state, which the offline note says).
fn summary_text(s: &Summary, since: Option<Duration>) -> String {
    let line = summary_line(s, since);
    if !s.offline {
        return line;
    }
    let head = format!("{} / {}", s.online, s.total);
    match line.strip_prefix(&head) {
        Some(rest) => format!("\u{2014} / {}{rest}", s.total),
        None => line,
    }
}

impl DashboardView {
    fn render_row(
        &self,
        ix: usize,
        row: &HostRow,
        cols: Columns,
        compact: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let height = if compact { ROW_H_COMPACT } else { ROW_H };
        let selected = self.selected == Some(row.host);
        let (host, ws) = (row.host, row.workspace);
        let name = div()
            .id(("dash-name", ix))
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(row.name.clone())
            .tooltip(tooltip(match row.explanation() {
                Some(why) => format!("{}\n{why}", row.name),
                None => row.name.clone(),
            }));
        let age = row
            .age
            .map(|a| pill(age_text(a), theme.text_muted, theme).flex_shrink_0());
        // The same machine in other workspaces of the scope (#59).
        let also = (!row.also_in.is_empty()).then(|| {
            let text = format!("also in {}", row.also_in.join(", "));
            div()
                .id(("dash-also", ix))
                .flex_shrink_0()
                .child(pill(text.clone(), theme.text_muted, theme))
                .tooltip(tooltip(format!(
                    "The same machine (address, port, user and route) is in {} too; it is shown, counted and checked once.",
                    row.also_in.join(", ")
                )))
        });
        let address = div()
            .id(("dash-addr", ix))
            .w(px(col::ADDRESS))
            .flex_shrink_0()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .font_family(theme.mono_font.clone())
            .child(row.address.clone())
            .tooltip(tooltip(row.address.clone()));
        let docker = row.docker.map(|(ok, all)| format!("{ok}/{all} healthy"));
        let badge_color = status_color(row.badge, theme);
        // The values of the columns left out at this width (#60).
        let hidden = (!cols.hidden().is_empty())
            .then(|| format!("{}\n{}", row.name, cols.hidden_values(row)));
        div()
            .id(("dash-row", ix))
            .when_some(hidden, |d, text| d.tooltip(tooltip(text)))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(cols.gap))
            .h(px(height))
            .w_full()
            .px(px(12.0))
            .border_b_1()
            .border_color(theme.border.opacity(0.5))
            .when(selected, |d| d.bg(theme.accent_soft))
            .hover(|s| s.bg(theme.bg_panel))
            .child(
                div()
                    .w(px(col::DOT))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(crate::chrome::status_dot(badge_color, 8.0, theme)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w(px(cols.name_min))
                    .overflow_hidden()
                    // Hosts sit under their group's title.
                    .when(cols.indent, |d| d.pl(px(18.0)))
                    .child(name)
                    .children(age)
                    .children(also),
            )
            .when(cols.address, |d| d.child(address))
            .child(meter(cpu_value(row), cols.cpu, compact, theme))
            .when(cols.memory, |d| {
                d.child(meter(mem_value(row), cols.mem, compact, theme))
            })
            .child(meter(disk_value(row), cols.disk, compact, theme))
            .when(cols.fullest, |d| {
                d.child(meter(fullest_value(row), col::FULLEST, compact, theme))
            })
            .when(cols.docker, |d| {
                d.child(text_cell(docker, col::DOCKER, theme))
            })
            .when(cols.uptime, |d| {
                d.child(text_cell(row.uptime.map(uptime_text), col::UPTIME, theme))
            })
            .child(
                div()
                    .id(("dash-badge", ix))
                    .w(px(cols.badge))
                    .flex_shrink_0()
                    .flex()
                    .child(pill(row.badge.text(), badge_color, theme))
                    // Why a host is up/down only, or what a sign-in
                    // problem needs: a quiet note, no text from the host.
                    .when_some(row.explanation(), |d, why| d.tooltip(tooltip(why))),
            )
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                this.selected = Some(host);
                this.row_menu = None;
                if e.click_count() >= 2 {
                    cx.emit(SidebarEvent::OpenHost(ws, host));
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    this.selected = Some(host);
                    this.row_menu = Some(RowMenu {
                        host,
                        workspace: ws,
                        position: e.position,
                    });
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn render_row_menu(&self, menu: &RowMenu, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let d = self.data.read(cx);
        let host = d
            .snapshot(menu.workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == menu.host));
        let ssh = host.is_some_and(|h| h.protocol == Protocol::Ssh);
        let own_off = host.is_some_and(|h| h.settings.metrics == Inheritable::Value(false));
        let coverage = self
            .views
            .iter()
            .find(|v| v.host == menu.host)
            .map(|v| v.coverage);
        let mut items = vec![(RowAction::Terminal, "Open terminal")];
        if ssh {
            items.push((RowAction::Files, "Open files"));
            if coverage == Some(Coverage::Metrics) {
                items.push((RowAction::Metrics, "Open metrics"));
                items.push((RowAction::MetricsOff, "Turn metrics off for this host"));
            } else if own_off {
                items.push((RowAction::MetricsOn, "Turn metrics on for this host"));
            }
        }
        items.push((RowAction::CopyAddress, "Copy address"));
        let mut list = div()
            .id("dash-row-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(200.0))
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
        for (i, (action, label)) in items.into_iter().enumerate() {
            list = list.child(
                div()
                    .id(("dash-menu-item", i))
                    .flex()
                    .items_center()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.accent_soft))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.row_action(action, cx))),
            );
        }
        deferred(
            anchored()
                .position(menu.position)
                .snap_to_window()
                .child(list),
        )
        .with_priority(1)
        .into_any_element()
    }

    pub(crate) fn panel(title: &str, theme: &Theme) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(theme.radius)
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(crate::chrome::section_header(title, theme)),
            )
    }

    fn attention_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let m = &self.model;
        let mut body = div()
            .id("dash-attention")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let watch = cx
            .try_global::<crate::network_watch::WatchHandle>()
            .cloned();
        let alerts = watch
            .as_ref()
            .map(|w| w.0.read(cx).open_alerts())
            .unwrap_or_default();
        if m.attention.is_empty() && alerts.is_empty() {
            let text = if m.summary.offline {
                "Offline \u{2014} showing last known values"
            } else if m.no_hosts {
                "Nothing to watch yet"
            } else {
                "All good"
            };
            body = body.child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .text_color(theme.text_muted)
                    .child(text),
            );
        }
        for (i, a) in m.attention.iter().enumerate() {
            let host = a.host;
            let color = if a.critical {
                theme.danger
            } else {
                theme.warning
            };
            body = body.child(
                div()
                    .id(("dash-att", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.bg_input))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(color)
                            .child(if a.critical { "\u{25cf}" } else { "\u{25b2}" }),
                    )
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(a.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(theme.text_muted)
                            .child(a.text.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.reveal(host, cx))),
            );
        }
        for (i, a) in alerts.into_iter().enumerate() {
            let Some(watch) = watch.clone() else {
                break;
            };
            let small = |id: (&'static str, usize), label: &'static str| {
                crate::widgets::button(id, label, crate::widgets::ButtonKind::Secondary, theme)
                    .h(px(22.0))
                    .px(px(8.0))
                    .text_size(px(11.0))
            };
            let can_know = matches!(
                a.event.kind,
                opnterm_discovery::watch::EventKind::New
                    | opnterm_discovery::watch::EventKind::Unknown
            );
            let (net, key, at) = (a.network, a.event.key.clone(), a.event.at);
            let (w1, w2, k1) = (watch.clone(), watch, key.clone());
            body = body.child(
                div()
                    .id(("dash-watch", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .h(px(28.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.warning)
                            .child("\u{25b2}"),
                    )
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(a.network_name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(theme.text_muted)
                            .child(a.event.text()),
                    )
                    .when(can_know, |d| {
                        d.child(small(("dash-watch-known", i), "Mark as known").on_click(
                            move |_, _, cx| {
                                w1.0.update(cx, |w, cx| w.mark_known(net, &k1, cx));
                            },
                        ))
                    })
                    .child(small(("dash-watch-dismiss", i), "Dismiss").on_click(
                        move |_, _, cx| {
                            w2.0.update(cx, |w, cx| w.dismiss(net, &key, at, cx));
                        },
                    )),
            );
        }
        Self::panel("Needs attention", theme).flex_1().child(body)
    }

    pub(crate) fn activity_panel(&self, theme: &Theme) -> gpui::Div {
        let mut body = div()
            .id("dash-activity")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if self.model.activity.is_empty() {
            body = body.child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .text_color(theme.text_muted)
                    .child("No activity on this device yet"),
            );
        }
        for a in &self.model.activity {
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .h(px(26.0))
                    .child(
                        div()
                            .w(px(90.0))
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .whitespace_nowrap()
                            .child(a.when.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(a.text.clone()),
                    ),
            );
        }
        Self::panel("Recent activity", theme).flex_1().child(body)
    }

    /// The toolbar of the Blocks and List views: the filter box, the
    /// All / Needs attention chips, the List and Blocks toggles and the View
    /// menu's button.
    fn toolbar(&self, p: &DashboardPrefs, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let s = &self.model.summary;
        let chips = segments(theme)
            .child(
                segment(
                    "dash-all",
                    format!("All {}", s.total),
                    !p.attention_only,
                    true,
                    theme,
                )
                .on_click(cx.listener(|v, _, _, cx| v.set_prefs(cx, |p| p.attention_only = false))),
            )
            .child(
                segment(
                    "dash-attn",
                    format!("Needs attention {}", s.attention),
                    p.attention_only,
                    true,
                    theme,
                )
                .on_click(cx.listener(|v, _, _, cx| v.set_prefs(cx, |p| p.attention_only = true))),
            );
        let layout = segments(theme)
            .child(
                segment("dash-list", "\u{2630}", p.view == View::List, true, theme)
                    .tooltip(tooltip("List view"))
                    .on_click(cx.listener(|v, _, _, cx| v.set_prefs(cx, |p| p.view = View::List))),
            )
            .child(
                segment(
                    "dash-blocks-toggle",
                    "\u{25a6}",
                    p.view == View::Blocks,
                    true,
                    theme,
                )
                .tooltip(tooltip("Blocks view"))
                .on_click(cx.listener(|v, _, _, cx| v.set_prefs(cx, |p| p.view = View::Blocks))),
            );
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap(px(10.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(260.0)).child(self.filter.clone()))
            .child(chips)
            .child(div().flex_1())
            .child(layout)
            .child(self.view_button(theme, cx))
    }

    /// The "View: \u{2026}" button and, when open, the View menu under it.
    pub(crate) fn view_button(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menu;
        let button = div()
            .id("dash-view")
            .flex()
            .flex_row()
            .items_center()
            .h(px(30.0))
            .px(px(12.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(if open { theme.accent } else { theme.border })
            .text_size(px(12.0))
            .text_color(theme.text)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|s| s.bg(theme.bg_input))
            .child(view_label(&self.prefs))
            .on_click(cx.listener(|v, _, _, cx| {
                // A click on this button while the menu is open first
                // counts as a click outside it, which closed it.
                let just_closed = v
                    .menu_closed_at
                    .take()
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(400));
                if !just_closed {
                    v.menu = !v.menu;
                }
                cx.notify();
            }));
        let mut wrap = div().relative().flex_shrink_0().child(button);
        if open {
            wrap = wrap.child(
                div().absolute().top(px(34.0)).left_0().child(
                    deferred(
                        anchored()
                            .snap_to_window()
                            .child(self.view_menu_list(theme, cx)),
                    )
                    .with_priority(1),
                ),
            );
        }
        wrap.into_any_element()
    }

    /// The View menu: the views, Group by, Sort by, then the list's choices
    /// ([`view_menu`]); a tick marks what is chosen now.
    fn view_menu_list(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let mut list = div()
            .id("dash-view-menu")
            .occlude()
            .flex()
            .flex_col()
            .w(px(260.0))
            .max_h(px(520.0))
            .overflow_y_scroll()
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(px(12.5))
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                if v.menu {
                    v.menu = false;
                    v.menu_closed_at = Some(Instant::now());
                    cx.notify();
                }
            }));
        let columns = Columns::for_width(self.list_width.get().max(1.0));
        let mut section: Option<&'static str> = None;
        for (i, (item, checked)) in view_menu(&self.prefs).into_iter().enumerate() {
            let (heading, label) = menu_entry(item);
            if heading != section {
                section = heading;
                list = list.child(match heading {
                    Some(h) => div()
                        .px(px(8.0))
                        .pt(px(8.0))
                        .pb(px(2.0))
                        .text_size(px(10.5))
                        .text_color(theme.text_muted)
                        .child(h),
                    None => div().h(px(1.0)).my(px(4.0)).bg(theme.border),
                });
            }
            let detail = (item == ViewMenuItem::Columns).then(|| columns_summary(columns));
            list = list.child(
                div()
                    .id(("dash-view-item", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(checked, |d| d.bg(theme.accent_soft))
                    .hover(|s| s.bg(theme.bg_input))
                    .child(
                        div()
                            .w(px(14.0))
                            .flex_shrink_0()
                            .text_color(theme.accent)
                            .child(if checked { "\u{2713}" } else { "" }),
                    )
                    .child(div().flex_1().min_w_0().child(label))
                    .children(detail.map(|d| {
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(d)
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |v, _, _, cx| v.apply_menu_item(item, cx))),
            );
        }
        list
    }

    /// What choosing a View menu entry does.
    fn apply_menu_item(&mut self, item: ViewMenuItem, cx: &mut Context<Self>) {
        match item {
            ViewMenuItem::View(v) => self.set_prefs(cx, |p| p.view = v),
            ViewMenuItem::Group(g) => self.set_prefs(cx, |p| p.grouping = g),
            ViewMenuItem::Sort(s) => self.set_prefs(cx, |p| p.sort = s),
            ViewMenuItem::Compact(on) => self.set_prefs(cx, |p| p.compact = on),
            ViewMenuItem::StartCollapsed(on) => {
                self.set_prefs(cx, |p| p.folds.start_collapsed = on)
            }
            ViewMenuItem::CollapseAll => self.set_all_groups(true, cx),
            ViewMenuItem::ExpandAll => self.set_all_groups(false, cx),
            // The list's columns follow its width (the entry says which
            // are shown); there is nothing to choose.
            ViewMenuItem::Columns => {
                self.menu = false;
                cx.notify();
            }
        }
    }

    /// While no workspace is unlocked: the workspace the picker shows, to
    /// unlock. `None` when one is unlocked, or there is no workspace.
    fn locked_workspace(&self, cx: &App) -> Option<(WorkspaceId, String, String)> {
        let d = self.data.read(cx);
        if d.any_unlocked() {
            return None;
        }
        let choices = opnterm_state::workspace_choices(d);
        let shown =
            opnterm_state::shown_workspace(&d.views(), AppSettings::get(cx).sidebar_workspace);
        let c = shown
            .and_then(|id| choices.iter().find(|c| c.id == id))
            .or(choices.first())?;
        Some((c.id, c.name.clone(), c.place.clone()))
    }

    /// No host in view: a starting point, as on the web page.
    pub(crate) fn no_hosts_panel(&self, theme: &Theme) -> AnyElement {
        let start = |id: &'static str, label: &str, kind, action: Box<dyn gpui::Action>| {
            crate::widgets::button(id, label.to_string(), kind, theme)
                .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .p(px(24.0))
            .child(div().text_color(theme.text_muted).child("No hosts yet"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(start(
                        "dash-new-host",
                        "New host",
                        crate::widgets::ButtonKind::Primary,
                        Box::new(crate::NewHostHere),
                    ))
                    .child(start(
                        "dash-import-ssh",
                        "Import SSH config\u{2026}",
                        crate::widgets::ButtonKind::Secondary,
                        Box::new(crate::ImportSshConfigHere),
                    ))
                    .child(start(
                        "dash-discover",
                        "Scan network\u{2026}",
                        crate::widgets::ButtonKind::Secondary,
                        Box::new(crate::OpenDiscovery),
                    )),
            )
            .into_any_element()
    }

    fn host_list(
        &self,
        p: &DashboardPrefs,
        cols: Columns,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = &self.model;
        let empty = |text: &str| {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .text_color(theme.text_muted)
                .child(text.to_string())
                .into_any_element()
        };
        if m.no_hosts {
            return self.no_hosts_panel(theme);
        }
        if self.items.is_empty() {
            return empty("No host matches the filter");
        }
        let compact = p.compact;
        let height = if compact { ROW_H_COMPACT } else { ROW_H };
        let items = self.items.clone();
        let model = self.model.clone();
        let theme_c = theme.clone();
        let weak = cx.entity().downgrade();
        let list = uniform_list(
            "dash-hosts",
            items.len(),
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                range
                    .map(|ix| match items[ix] {
                        Item::Group(g) => group_header(&model, g, height, weak.clone(), &theme_c)
                            .into_any_element(),
                        Item::Row(g, r) => {
                            let row = model.groups[g].rows[r].clone();
                            this.render_row(ix, &row, cols, compact, &theme_c, cx)
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();
        let list = if p.grouping != Grouping::None {
            list.with_decoration(StickyHeader {
                items: self.items.clone(),
                model: self.model.clone(),
                height,
                view: cx.entity().downgrade(),
                theme: theme.clone(),
            })
        } else {
            list
        };
        list.into_any_element()
    }
}

impl Render for DashboardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let p = self.prefs.clone();
        // The columns that fit the list's width as last laid out (a split
        // pane is narrower than the window); before the first layout, a
        // guess from the window.
        let measured = self.list_width.get();
        let width = if measured > 0.0 {
            measured
        } else {
            // The host drawer covers the panes rather than narrowing them.
            let rail = opnterm_core::main_layout::RAIL;
            f32::from(window.viewport_size().width) - rail - 40.0
        };
        let cols = Columns {
            indent: p.grouping != Grouping::None,
            ..Columns::for_width(width)
        };
        // Measures the list as laid out; a new width draws again.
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
        let m = self.model.clone();
        let s = &m.summary;

        let locked = self.locked_workspace(cx);
        let content: Vec<AnyElement> = if let Some((ws, name, place)) = locked {
            vec![self.locked_panel(ws, &name, &place, &theme, cx)]
        } else {
            let offline_note = s.offline.then(|| {
                div()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(theme.radius)
                    .bg(theme.accent_soft)
                    .border_1()
                    .border_color(theme.border)
                    .child("Offline \u{2014} showing last known values")
                    .into_any_element()
            });
            let note = m.all_metrics_off.then(|| {
                caption(
                    "Metrics are off for every host in view: only up/down is checked. Turn \u{201c}Collect metrics\u{201d} on in a host\u{2019}s or folder\u{2019}s settings.",
                    &theme,
                )
            });
            let panel = Self::panel_plain(&theme)
                .relative()
                .flex_1()
                .min_h(px(160.0))
                .child(measure);
            if p.view == View::Attention {
                // Its own title row, and the activity in a line: nothing
                // else around it.
                let mut out: Vec<AnyElement> = offline_note.into_iter().collect();
                out.push(
                    panel
                        .child(self.attention_body(width, &theme, cx))
                        .into_any_element(),
                );
                out
            } else {
                let date = chrono::Local::now().format("%A, %-d %B %Y").to_string();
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
                            .child("Dashboard"),
                    )
                    .child(caption(date, &theme))
                    .child(div().flex_1())
                    .child(caption(m.scope.clone(), &theme));
                let since = s
                    .last_update_ms
                    .map(|t| Duration::from_millis((now_ms() - t).max(0) as u64));
                let summary = div()
                    .flex_shrink_0()
                    .text_size(px(13.0))
                    .child(summary_text(s, since));
                let body = if p.view == View::List {
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .child(header_row(cols, &theme))
                        .child(self.host_list(&p, cols, &theme, cx))
                        .into_any_element()
                } else {
                    self.blocks_body(width, &theme, cx)
                };
                let list = panel
                    .child(self.toolbar(&p, &theme, cx))
                    .children(note.map(|n| div().px(px(12.0)).py(px(4.0)).child(n)))
                    .child(body);
                let columns = div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .h(px(150.0))
                    .gap(px(12.0))
                    .child(self.attention_panel(&theme, cx))
                    .child(self.activity_panel(&theme));
                let mut out = vec![header.into_any_element(), summary.into_any_element()];
                out.extend(offline_note);
                out.push(list.into_any_element());
                out.push(columns.into_any_element());
                out
            }
        };

        let menu = self
            .row_menu
            .as_ref()
            .map(|menu| self.render_row_menu(menu, &theme, cx));

        div()
            .id("dashboard")
            .key_context("Dashboard")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &crate::FocusDashboardFilter, window, cx| {
                    this.focus_filter(window, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.filter.focus_handle(cx).is_focused(window) {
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
            .gap(px(12.0))
            .p(px(16.0))
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            // A circuit board's traces in the margins (Copper Circuit).
            .children(crate::chrome::board(&theme, crate::chrome::PAGE_TRACES))
            .children(content)
            .children(menu)
    }
}

impl DashboardView {
    pub(crate) fn panel_plain(theme: &Theme) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .rounded(theme.radius)
            .bg(theme.bg)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_state::dashboard::HostSort;

    #[test]
    fn columns_fit_the_list() {
        // A wide list gets the optional columns.
        let wide = Columns::for_width(1300.0);
        assert!(wide.fullest && wide.address && wide.uptime && wide.docker && wide.memory);
        // A split pane drops them first, then narrows, never clipping the
        // always-shown columns.
        for w in [1000.0, 700.0, 480.0, 420.0] {
            let c = Columns::for_width(w);
            assert!(c.base() <= w, "{w}: {c:?}");
        }
        let half = Columns::for_width(480.0);
        assert!(!half.fullest && !half.address && !half.uptime && !half.docker);
        assert!(half.memory);
    }

    #[test]
    fn hidden_columns_are_named() {
        // Nothing hidden when everything fits.
        assert!(Columns::for_width(1300.0).hidden().is_empty());
        // A narrow list names what it dropped, in the header's order (#60).
        assert_eq!(
            Columns::for_width(480.0).hidden(),
            ["Address", "Fullest disk", "Docker", "Uptime"]
        );
        let tiny = Columns::for_width(300.0);
        assert_eq!(tiny.hidden().first(), Some(&"Address"));
        assert!(tiny.hidden().contains(&"Memory"));
    }

    #[test]
    fn the_view_button_says_what_is_shown() {
        let mut p = DashboardPrefs::default();
        assert_eq!(
            view_label(&p),
            "View: Blocks \u{b7} Group by folder \u{25be}"
        );
        p.view = View::List;
        p.sort = HostSort::Status;
        assert_eq!(
            view_label(&p),
            "View: Group by folder \u{b7} Sort by status \u{25be}"
        );
        p.view = View::Attention;
        assert_eq!(view_label(&p), "View \u{25be}");
    }

    #[test]
    fn the_view_menu_uses_the_agreed_words() {
        let labels: Vec<String> = view_menu(&DashboardPrefs::default())
            .into_iter()
            .map(|(i, _)| menu_entry(i).1)
            .collect();
        for want in [
            "Blocks",
            "List",
            "Attention first",
            "Compact rows",
            "Start groups collapsed",
            "Collapse all",
            "Expand all",
            "Columns\u{2026}",
        ] {
            assert!(labels.iter().any(|l| l == want), "{want}: {labels:?}");
        }
        assert_eq!(
            menu_entry(ViewMenuItem::Group(Grouping::None)).0,
            Some("Group by")
        );
        assert_eq!(
            menu_entry(ViewMenuItem::Sort(HostSort::Name)).0,
            Some("Sort by")
        );
        assert_eq!(menu_entry(ViewMenuItem::Compact(true)).0, None);
    }

    #[test]
    fn the_columns_entry_counts_what_fits() {
        assert_eq!(
            columns_summary(Columns::for_width(1300.0)),
            "CPU, Memory, Disk +4"
        );
        assert_eq!(
            columns_summary(Columns::for_width(480.0)),
            "CPU, Memory, Disk"
        );
        assert_eq!(columns_summary(Columns::for_width(300.0)), "CPU, Disk");
    }

    #[test]
    fn the_summary_line_shows_a_dash_while_offline() {
        let mut s = Summary {
            online: 14,
            total: 16,
            attention: 4,
            ..Default::default()
        };
        assert_eq!(
            summary_text(&s, Some(Duration::from_secs(12))),
            "14 / 16 hosts online \u{b7} 4 need attention \u{b7} 12 s since last update"
        );
        s.online = 0;
        s.offline = true;
        assert!(summary_text(&s, None).starts_with("\u{2014} / 16 hosts online"));
    }
}
