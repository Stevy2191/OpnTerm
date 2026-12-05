// SPDX-License-Identifier: GPL-3.0-or-later
//! The Metrics tab of an SSH host (Task 2 of the host metrics plan): live
//! CPU, memory and disk panels, network interfaces, system information,
//! uptime and recent SSH logins, with graphs for the live view and the
//! last hour to seven days.
//!
//! The view model is in `opnterm-state` ([`opnterm_state::metrics_page`]);
//! this view only feeds it and draws it:
//!
//! - **Live figures** come from the [`CollectorRunner`]: while the tab is
//!   shown it holds a [`DetailWatch`], so the host's detail runs every 5 s
//!   on the collector's kept connection. Hidden or closed, it lets go and
//!   the runs stop. Nothing here signs in or asks anything.
//! - **History** (1H to 7D) is read from the device store only when a
//!   panel shows that range and the last read is older than the range's
//!   [`Range::reread_after_ms`] (30 s for 1H, longer for longer ranges),
//!   on an update or a timer, never while drawing. The reads are indexed
//!   and at most a few thousand rows.
//! - **The server's history** (level 2 monitoring) fills the holes of the
//!   device's: for a server workspace, the server's samples of the host
//!   are fetched once for the longest range shown, then only what is new
//!   ([`ServerHistory`]), in memory only, and drawn only where the store
//!   has nothing near ([`fill_gaps`]).
//! - **Offline:** the host's latest stored detail is shown with its age,
//!   and the history from the store.
//! - **Fixed layout:** every panel has a fixed height and scrolls inside;
//!   narrow tabs stack the panels; missing values show "—".
//!
//! Login records are shown, never logged.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, Focusable, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, PathBuilder, Pixels, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Task, Window, canvas, div, point,
    prelude::FluentBuilder, px, relative, size,
};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::inherit::ResolvedCredential;
use opnterm_core::metrics_history::HistoryReader;
use opnterm_metrics::containers::{container_lines, container_text, docker_summary};
use opnterm_metrics::{DockerState, HistoryPoint, HostDetail, ProbeError};
use opnterm_state::dashboard::{Badge, uptime_text};
use opnterm_state::metrics_page::rate_text;
use opnterm_state::metrics_page::{
    DetailBlock, GRAPH_BUCKETS, Graph, LoginsView, Range, STALE_AFTER_MS, Scale, ServerHistory,
    core_columns, core_layout, cpu_figure, disk_read_figure, disk_write_figure, fill_gaps,
    fs_percent, kib_text, logins_view, mem_figure, net_in_figure, net_out_figure, pick_filesystem,
    points_graph, server_points, size_text, update_age_text,
};
use opnterm_state::{AppData, TabId, Workbench, connect_plan, now_ms};

use crate::collector_runner::{CollectorRunner, DetailPage, DetailWatch};
use crate::offload::offload;
use crate::settings::AppSettings;
use crate::theme::Theme;
use crate::widgets::{DropdownItem, caption, dropdown, pill, tooltip};

/// How often ages and history are brought up to date while shown.
const TICK: Duration = Duration::from_secs(5);
const GAP: f32 = 12.0;
/// Heights of the panels.
const BIG_H: f32 = 390.0;
const NET_H: f32 = 320.0;
const UPTIME_H: f32 = 124.0;
const LOGINS_H: f32 = 300.0;
const GRAPH_H: f32 = 84.0;
const MINI_GRAPH_H: f32 = 26.0;

/// Every panel's element id (each keeps its scroll position).
const PANEL_IDS: [&str; 8] = [
    "mx-cpu",
    "mx-mem",
    "mx-disk",
    "mx-net",
    "mx-logins",
    "mx-docker",
    "mx-uptime",
    "mx-system",
];

/// The panels with a range picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    Cpu = 0,
    Mem = 1,
    Disk = 2,
    Net = 3,
}

/// History read from the store for one range.
struct Cached {
    read_at: i64,
    points: Rc<Vec<HistoryPoint>>,
}

/// The graphs, built on updates (never while drawing).
#[derive(Default)]
struct Model {
    cpu: Graph,
    mem: Graph,
    disk: Graph,
    net: Graph,
    ifaces: HashMap<String, Graph>,
    devices: HashMap<String, Graph>,
}

/// The host as the data has it.
#[derive(Clone, Debug, Default, PartialEq)]
struct HostInfo {
    name: String,
    /// "user@address", or the address.
    target: String,
    /// The host is in an unlocked workspace (with this unlock).
    unlock: Option<u64>,
}

/// One Metrics tab.
pub struct MetricsView {
    data: Entity<AppData>,
    workbench: Entity<Workbench>,
    tab: TabId,
    workspace: WorkspaceId,
    host: HostId,
    focus: FocusHandle,
    /// Held while the tab is shown: the host's detail runs.
    watch: Option<DetailWatch>,
    info: HostInfo,
    page: DetailPage,
    /// The latest detail stored on this device, read once per unlock.
    stored: Option<(i64, Arc<HostDetail>)>,
    /// The unlock the stored detail and the history cache belong to; a
    /// read that finishes for another one is dropped.
    stored_for: Option<u64>,
    /// Reads the store off the UI thread (its own read-only connection).
    reader: Option<HistoryReader>,
    ranges: [Range; 4],
    cache: HashMap<Range, Cached>,
    /// Ranges being read now (never two reads of one range at once).
    reading: HashSet<Range>,
    /// The server's history of the host (this unlock's).
    server: ServerHistory,
    /// Each panel's scroll position, to let the wheel reach the page when
    /// the panel cannot scroll further.
    scrolls: HashMap<&'static str, ScrollHandle>,
    /// The window is visible (not minimized or hidden): polling needs it.
    window_visible: bool,
    model: Rc<Model>,
    /// The filesystem picked in the disk panel (by mount).
    fs_pick: Option<String>,
    fs_open: bool,
    /// The page's width at the last layout (0 before the first).
    width: Rc<Cell<f32>>,
    _tasks: Vec<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

impl Focusable for MetricsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MetricsView {
    pub fn new(
        data: Entity<AppData>,
        workbench: Entity<Workbench>,
        tab: TabId,
        workspace: WorkspaceId,
        host: HostId,
        cx: &mut Context<Self>,
    ) -> Self {
        let rx = CollectorRunner::subscribe_detail(cx);
        let updates = cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut mine = first == host;
                while let Ok(more) = rx.try_recv() {
                    mine |= more == host;
                }
                if !mine {
                    continue;
                }
                if this.update(cx, |v, cx| v.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let ticks = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let alive = this.update(cx, |v, cx| {
                    if v.watch.is_some() {
                        v.refresh(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let subs = vec![
            cx.observe(&workbench, |v: &mut Self, _, cx| v.follow_visibility(cx)),
            cx.observe(&data, |v: &mut Self, _, cx| {
                v.data_changed(cx);
            }),
        ];
        let mut v = MetricsView {
            data,
            workbench,
            tab,
            workspace,
            host,
            focus: cx.focus_handle(),
            watch: None,
            info: HostInfo::default(),
            page: DetailPage::default(),
            stored: None,
            stored_for: None,
            reader: None,
            ranges: [Range::Live; 4],
            cache: HashMap::new(),
            reading: HashSet::new(),
            server: ServerHistory::default(),
            scrolls: HashMap::new(),
            window_visible: true,
            model: Rc::new(Model::default()),
            fs_pick: None,
            fs_open: false,
            width: Rc::new(Cell::new(0.0)),
            _tasks: vec![updates, ticks],
            _subs: subs,
        };
        v.data_changed(cx);
        v.follow_visibility(cx);
        v
    }

    /// Holds the watch while the tab is shown, lets go when it is not.
    fn follow_visibility(&mut self, cx: &mut Context<Self>) {
        let shown = self.window_visible && self.workbench.read(cx).is_shown(self.tab);
        if shown == self.watch.is_some() {
            return;
        }
        self.watch = shown.then(|| CollectorRunner::watch_detail(self.host, cx));
        if shown {
            self.refresh(cx);
        }
    }

    /// The window was minimized or hidden (polling stops), or shown again
    /// (it resumes).
    pub fn set_window_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.window_visible != visible {
            self.window_visible = visible;
            self.follow_visibility(cx);
        }
    }

    /// The host's name and target, and its stored detail once per unlock.
    fn data_changed(&mut self, cx: &mut Context<Self>) {
        let d = self.data.read(cx);
        let unlock = d.unlock_generation(self.workspace);
        let info = d
            .workspace(self.workspace)
            .zip(d.snapshot(self.workspace))
            .and_then(|(ws, snap)| {
                let h = snap.hosts.iter().find(|h| h.id == self.host)?;
                let plan = connect_plan(h, snap, ws);
                let user = match &plan.settings.credential.value {
                    ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => {
                        Some(c.username.clone()).filter(|u| !u.is_empty())
                    }
                    _ => None,
                };
                let address = match h.port {
                    Some(p) if p != 22 => format!("{}:{p}", h.address),
                    _ => h.address.clone(),
                };
                Some(HostInfo {
                    name: h.name.clone(),
                    target: match user {
                        Some(u) => format!("{u}@{address}"),
                        None => address,
                    },
                    unlock,
                })
            });
        let info = info.unwrap_or_else(|| HostInfo {
            // Locked: the name is not readable; keep the last one.
            name: self.info.name.clone(),
            target: self.info.target.clone(),
            unlock: None,
        });
        if unlock != self.stored_for {
            self.stored_for = unlock;
            self.cache.clear();
            self.reading.clear();
            self.server = ServerHistory::default();
            self.stored = None;
            self.reader = unlock.and_then(|_| d.store().history_reader());
            if let Some(reader) = self.reader.clone() {
                let (ws, host) = (self.workspace, self.host);
                let rx = offload(cx, move || reader.host_detail::<HostDetail>(ws, host));
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some((at, det)))) = rx.recv().await else {
                        return;
                    };
                    let _ = this.update(cx, |v, cx| {
                        // Locked or unlocked again meanwhile: not ours.
                        if v.stored_for == unlock {
                            v.stored = Some((at, Arc::new(det)));
                            v.refresh(cx);
                        }
                    });
                })
                .detach();
            }
        }
        if info != self.info {
            self.info = info;
            cx.notify();
        }
        self.refresh(cx);
    }

    /// Takes the runner's state, reads history that is due and rebuilds
    /// the graphs.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.page = CollectorRunner::detail_page(self.host, cx);
        let now = now_ms();
        self.read_history(now, cx);
        self.rebuild(now);
        cx.notify();
    }

    /// Reads each shown range's history off the UI thread when it was
    /// never read or its last read is older than the range allows (small,
    /// indexed reads), one read per range at a time. The result is taken
    /// only if the workspace is still unlocked by the same unlock.
    fn read_history(&mut self, now: i64, cx: &mut Context<Self>) {
        self.fetch_server(now, cx);
        let (Some(reader), Some(unlock)) = (self.reader.clone(), self.info.unlock) else {
            return;
        };
        for r in self.ranges {
            if r == Range::Live || self.reading.contains(&r) {
                continue;
            }
            let fresh = self
                .cache
                .get(&r)
                .is_some_and(|c| now - c.read_at < r.reread_after_ms());
            if fresh {
                continue;
            }
            self.reading.insert(r);
            let (from, to) = r.window(now);
            let (ws, host, reader) = (self.workspace, self.host, reader.clone());
            let rx = offload(cx, move || reader.history(ws, host, from, to));
            cx.spawn(async move |this, cx| {
                let points = rx.recv().await.ok().and_then(Result::ok);
                let _ = this.update(cx, |v, cx| {
                    if v.stored_for != Some(unlock) {
                        return;
                    }
                    v.reading.remove(&r);
                    // A failed read is tried again at the next update.
                    if let Some(points) = points {
                        v.cache.insert(
                            r,
                            Cached {
                                read_at: now,
                                points: Rc::new(points),
                            },
                        );
                        v.rebuild(now_ms());
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Fetches the server's history of the host when due (see
    /// [`ServerHistory::due`]), for the history ranges shown. The result
    /// is taken only if the workspace is still unlocked by the same
    /// unlock.
    fn fetch_server(&mut self, now: i64, cx: &mut Context<Self>) {
        let Some(unlock) = self.info.unlock else {
            return;
        };
        let shown: Vec<Range> = self
            .ranges
            .into_iter()
            .filter(|r| *r != Range::Live)
            .collect();
        let (Some(from), Some(every)) = (
            shown.iter().map(|r| r.window(now).0).min(),
            shown.iter().map(|r| r.reread_after_ms()).min(),
        ) else {
            return;
        };
        let Some(since) = self.server.due(from, every, now) else {
            return;
        };
        let host = self.host.0;
        let call = crate::server_sessions::session_call(
            &self.data,
            self.workspace,
            cx,
            move |client, shared| async move {
                let v = opnterm_sync::level2::server_metrics_history(&client, &shared, host, since)
                    .await
                    .ok()?;
                let h: opnterm_metrics::api::MetricsHistory = serde_json::from_value(v).ok()?;
                Some((server_points(&h.samples), h.samples.last().map(|s| s.at_ms)))
            },
        );
        let Some(rx) = call else {
            // Not a server workspace, or not signed in.
            self.server.unavailable(now);
            return;
        };
        self.server.start();
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await.ok().flatten();
            let _ = this.update(cx, |v, cx| {
                if v.stored_for != Some(unlock) {
                    return;
                }
                let now = now_ms();
                v.server.finish(since, result, now);
                v.rebuild(now);
                cx.notify();
            });
        })
        .detach();
    }

    /// The points of range `r` at `now`: the live ring, or the stored
    /// history with its holes filled from the server's.
    fn points(&self, r: Range, live: &[HistoryPoint], now: i64) -> Rc<Vec<HistoryPoint>> {
        if r == Range::Live {
            return Rc::new(live.to_vec());
        }
        let local = self.cache.get(&r).map(|c| c.points.clone());
        let server = self.server.points();
        let (from, to) = r.window(now);
        let server = &server
            [server.partition_point(|p| p.at_ms < from)..server.partition_point(|p| p.at_ms < to)];
        match local {
            Some(local) if server.is_empty() => local,
            local => Rc::new(fill_gaps(
                local.as_deref().map_or(&[], |l| l.as_slice()),
                server,
                r.fill_near_ms(),
            )),
        }
    }

    fn rebuild(&mut self, now: i64) {
        let live = self.page.ring.history();
        let g = |p: Panel, figures: &[opnterm_state::metrics_page::Figure], scale| {
            let r = self.ranges[p as usize];
            points_graph(&self.points(r, &live, now), figures, now, r, scale)
        };
        let mut model = Model {
            cpu: g(Panel::Cpu, &[cpu_figure], Scale::Percent),
            mem: g(Panel::Mem, &[mem_figure], Scale::Percent),
            disk: g(
                Panel::Disk,
                &[disk_read_figure, disk_write_figure],
                Scale::Rate,
            ),
            net: g(Panel::Net, &[net_in_figure, net_out_figure], Scale::Rate),
            ..Model::default()
        };
        if let Some((_, d)) = self.shown() {
            for i in &d.interfaces {
                model
                    .ifaces
                    .insert(i.name.clone(), self.page.ring.iface_graph(&i.name, now));
            }
            for b in &d.block_devices {
                model
                    .devices
                    .insert(b.name.clone(), self.page.ring.device_graph(&b.name, now));
            }
        }
        self.model = Rc::new(model);
    }

    /// The detail shown: this unlock's latest, else the stored one.
    fn shown(&self) -> Option<(i64, Arc<HostDetail>)> {
        self.page.latest.clone().or_else(|| self.stored.clone())
    }

    fn set_range(&mut self, p: Panel, r: Range, cx: &mut Context<Self>) {
        if self.ranges[p as usize] == r {
            return;
        }
        self.ranges[p as usize] = r;
        let now = now_ms();
        self.read_history(now, cx);
        self.rebuild(now);
        cx.notify();
    }

    fn refresh_now(&mut self, cx: &mut Context<Self>) {
        CollectorRunner::refresh_detail(self.host, cx);
        // History too.
        self.cache.clear();
        self.server.expire();
        self.refresh(cx);
    }
}

// --- Drawing ------------------------------------------------------------

const DASH: &str = "\u{2014}";

fn opt(v: Option<String>) -> String {
    v.unwrap_or_else(|| DASH.to_string())
}

fn level_color(pct: f32, theme: &Theme) -> Hsla {
    if pct >= 95.0 {
        theme.danger
    } else if pct >= 90.0 {
        theme.warning
    } else {
        theme.accent
    }
}

/// A thin bar, `None` an empty track.
fn bar(pct: Option<f32>, theme: &Theme) -> gpui::Div {
    let track = div()
        .h(px(5.0))
        .w_full()
        .rounded_full()
        .bg(theme.bg_input)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden();
    match pct {
        Some(p) => track.child(
            div()
                .h_full()
                .w(relative((p / 100.0).clamp(0.0, 1.0)))
                .bg(level_color(p, theme)),
        ),
        None => track,
    }
}

/// The colours of a graph's series: the accent, then success.
fn series_colors(theme: &Theme) -> [Hsla; 2] {
    [theme.accent, theme.success]
}

/// A graph in the style of the status bar's traffic: lines in the series'
/// colours over faint quarter lines, the first series filled below. Gaps
/// stay gaps; a lone point is a dot.
fn graph_canvas(graph: &Graph, height: f32, theme: &Theme) -> AnyElement {
    let g = graph.clone();
    let colors = series_colors(theme);
    let grid = theme.border.opacity(0.6);
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let (x0, y0) = (b.origin.x, b.origin.y);
            let (w, h) = (b.size.width, b.size.height);
            for q in 1..4 {
                let y = y0 + h * (q as f32 / 4.0);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(x0, y), size(w, px(1.0))),
                    grid,
                ));
            }
            let max = if g.max > 0.0 { g.max } else { 1.0 };
            let at = |i: usize, v: f64| {
                let x = x0 + w * ((i as f32 + 0.5) / GRAPH_BUCKETS as f32);
                let f = (v / max).clamp(0.0, 1.0) as f32;
                point(x, y0 + h - h * f)
            };
            for (si, series) in g.series.iter().enumerate() {
                let color = colors[si.min(colors.len() - 1)];
                for run in series {
                    if run.len() == 1 {
                        let p = at(run[0].0, run[0].1);
                        window.paint_quad(gpui::fill(
                            Bounds::new(
                                point(p.x - px(1.5), p.y - px(1.5)),
                                size(px(3.0), px(3.0)),
                            ),
                            color,
                        ));
                        continue;
                    }
                    if si == 0 {
                        let mut f = PathBuilder::fill();
                        let first = at(run[0].0, run[0].1);
                        f.move_to(point(first.x, y0 + h));
                        for (i, v) in run {
                            f.line_to(at(*i, *v));
                        }
                        let last = at(run[run.len() - 1].0, run[run.len() - 1].1);
                        f.line_to(point(last.x, y0 + h));
                        f.close();
                        if let Ok(path) = f.build() {
                            window.paint_path(path, color.opacity(0.15));
                        }
                    }
                    let mut p = PathBuilder::stroke(px(1.5));
                    p.move_to(at(run[0].0, run[0].1));
                    for (i, v) in &run[1..] {
                        p.line_to(at(*i, *v));
                    }
                    if let Ok(path) = p.build() {
                        window.paint_path(path, color);
                    }
                }
            }
        },
    )
    .w_full()
    .h(px(height))
    .into_any_element()
}

/// A graph with its top value and, when empty, why.
fn graph_box(graph: &Graph, scale: Scale, range: Range, theme: &Theme) -> gpui::Div {
    let top = match scale {
        Scale::Percent => "100 %".to_string(),
        Scale::Rate => rate_text(graph.max),
    };
    div()
        .relative()
        .flex_shrink_0()
        .w_full()
        .h(px(GRAPH_H))
        .rounded(px(4.0))
        .bg(theme.bg_input)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .child(graph_canvas(graph, GRAPH_H - 2.0, theme))
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .right(px(4.0))
                .text_size(px(10.0))
                .text_color(theme.text_muted)
                .child(top),
        )
        .when(graph.is_empty(), |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(if range == Range::Live {
                        "Waiting for live figures"
                    } else {
                        "No history for this range"
                    }),
            )
        })
}

/// A small live graph for one disk or interface.
fn mini_graph(graph: Option<&Graph>, theme: &Theme) -> gpui::Div {
    let g = graph.cloned().unwrap_or_default();
    div()
        .flex_shrink_0()
        .w(px(110.0))
        .h(px(MINI_GRAPH_H))
        .rounded(px(3.0))
        .bg(theme.bg_input)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .child(graph_canvas(&g, MINI_GRAPH_H - 2.0, theme))
}

/// A big figure ("42 %") with lines beside it.
fn big_figure(value: Option<String>, lines: Vec<String>, color: Hsla, theme: &Theme) -> gpui::Div {
    let mut side = div().flex().flex_col().min_w_0().gap(px(2.0));
    for l in lines {
        side = side.child(
            div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(l),
        );
    }
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(14.0))
        .child(
            div()
                .flex_shrink_0()
                .min_w(px(84.0))
                .text_size(px(30.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .font_family(theme.display_font.clone())
                .text_color(if value.is_some() {
                    color
                } else {
                    theme.text_muted
                })
                .child(opt(value)),
        )
        .child(side)
}

/// A label and value row; "—" when empty.
fn detail_row(label: &str, value: Option<String>, theme: &Theme) -> gpui::Div {
    let missing = value.is_none();
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .gap(px(12.0))
        .py(px(3.0))
        .border_b_1()
        .border_color(theme.border.opacity(0.4))
        .text_size(px(12.0))
        .child(
            div()
                .w(px(120.0))
                .flex_shrink_0()
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(if missing {
                    theme.text_muted
                } else {
                    theme.text
                })
                .child(opt(value)),
        )
}

fn sub_heading(text: &str, theme: &Theme) -> gpui::Div {
    div()
        .flex_shrink_0()
        .pt(px(8.0))
        .pb(px(2.0))
        .text_size(px(11.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(text.to_uppercase())
}

/// "↓ 1.2 MB/s  ↑ 40 KB/s", with the series' colours.
fn rates(a: Option<u64>, b: Option<u64>, labels: [&str; 2], theme: &Theme) -> gpui::Div {
    let [ca, cb] = series_colors(theme);
    let t = |v: Option<u64>| v.map_or_else(|| DASH.to_string(), |v| rate_text(v as f64));
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .gap(px(10.0))
        .text_size(px(11.5))
        .whitespace_nowrap()
        .child(
            div()
                .text_color(ca)
                .child(format!("{} {}", labels[0], t(a))),
        )
        .child(
            div()
                .text_color(cb)
                .child(format!("{} {}", labels[1], t(b))),
        )
}

fn mono(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .font_family(theme.mono_font.clone())
        .text_size(px(11.5))
        .child(text.into())
}

impl MetricsView {
    /// A panel: its title (and range picker) on top, the body scrolling
    /// inside a fixed height.
    #[allow(clippy::too_many_arguments)]
    fn panel(
        &self,
        id: &'static str,
        title: &str,
        range: Option<Panel>,
        height: f32,
        body: gpui::Div,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut head = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0))
            .h(px(34.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(theme.border)
            .child(crate::chrome::section_header(title, theme))
            .child(div().flex_1());
        if let Some(p) = range {
            head = head.child(self.range_picker(p, theme, cx));
        }
        // Made once per panel in `render`.
        let scroll = self.scrolls.get(id).cloned().unwrap_or_default();
        let handle = scroll.clone();
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .h(px(height))
            .min_w_0()
            .rounded(theme.radius)
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(head)
            .child(
                div()
                    .id(id)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    // The wheel over a panel scrolls the panel while it can
                    // move that way; at its end the page scrolls.
                    .on_scroll(move |e: &gpui::ScrollEvent, window, cx| {
                        let dy = e.delta.pixel_delta(window.line_height()).y;
                        let (y, max) = (handle.offset().y, handle.max_offset().y);
                        let can = if dy < px(0.0) { -y < max } else { y < px(0.0) };
                        if can {
                            cx.stop_propagation();
                        }
                    })
                    .child(body.flex().flex_col().gap(px(8.0)).p(px(12.0))),
            )
    }

    fn range_picker(&self, p: Panel, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let current = self.ranges[p as usize];
        let mut row = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .p(px(2.0))
            .gap(px(1.0))
            .rounded(px(6.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(theme.border);
        for r in Range::ALL {
            let selected = r == current;
            row = row.child(
                div()
                    .id(SharedString::from(format!(
                        "range-{}-{}",
                        p as u8,
                        r.label()
                    )))
                    .px(px(6.0))
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme.accent_soft).text_color(theme.text))
                    .when(!selected, |d| {
                        d.text_color(theme.text_muted)
                            .hover(|s| s.text_color(theme.text))
                    })
                    .child(r.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.set_range(p, r, cx))),
            );
        }
        row
    }

    fn cpu_body(&self, d: Option<&HostDetail>, width: f32, theme: &Theme) -> gpui::Div {
        let cpu = d.and_then(|d| d.cpu.as_ref());
        let busy = cpu.and_then(|c| c.total).map(|t| t.busy);
        let cores = cpu.and_then(|c| c.cores);
        let load = d.and_then(|d| d.system.load);
        let mut body = div().child(big_figure(
            busy.map(|b| format!("{b:.0} %")),
            vec![
                format!(
                    "{} cores",
                    cores.map_or_else(|| DASH.to_string(), |c| c.to_string())
                ),
                match load {
                    Some([a, b, c]) => format!("Load {a:.2} \u{b7} {b:.2} \u{b7} {c:.2}"),
                    None => format!("Load {DASH}"),
                },
            ],
            busy.map_or(theme.text, |b| level_color(b, theme)),
            theme,
        ));
        body = body.child(graph_box(
            &self.model.cpu,
            Scale::Percent,
            self.ranges[Panel::Cpu as usize],
            theme,
        ));
        let split = cpu.and_then(|c| c.total).map_or_else(
            || format!("user {DASH} \u{b7} system {DASH} \u{b7} iowait {DASH} \u{b7} steal {DASH}"),
            |t| {
                format!(
                    "user {:.0} % \u{b7} system {:.0} % \u{b7} iowait {:.0} % \u{b7} steal {:.0} % \u{b7} irq {:.0} %",
                    t.user, t.system, t.iowait, t.steal, t.irq
                )
            },
        );
        body = body.child(caption(split, theme));
        body = body.child(sub_heading("Per core", theme));
        let per_core = cpu.map(|c| c.per_core.clone()).unwrap_or_default();
        if per_core.is_empty() {
            return body.child(caption(DASH, theme));
        }
        let cols = core_columns(per_core.len(), width - 24.0);
        let mut grid = div().flex().flex_row().gap(px(14.0));
        for column in core_layout(per_core.len(), cols) {
            let mut c = div().flex().flex_col().flex_1().min_w_0().gap(px(5.0));
            for i in column {
                let v = per_core[i];
                c = c.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            mono(format!("cpu{i}"), theme)
                                .w(px(42.0))
                                .flex_shrink_0()
                                .text_color(theme.text_muted),
                        )
                        .child(div().flex_1().min_w_0().child(bar(Some(v), theme)))
                        .child(
                            div()
                                .w(px(36.0))
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .child(format!("{v:.0} %")),
                        ),
                );
            }
            grid = grid.child(c);
        }
        body.child(grid)
    }

    fn mem_body(&self, d: Option<&HostDetail>, theme: &Theme) -> gpui::Div {
        let m = d.and_then(|d| d.mem.as_ref());
        let pct = m
            .filter(|m| m.total_kib > 0)
            .map(|m| (m.used_kib as f64 * 100.0 / m.total_kib as f64) as f32);
        let k = |v: Option<u64>| v.map(kib_text);
        let mut body = div().child(big_figure(
            pct.map(|p| format!("{p:.0} %")),
            vec![
                format!(
                    "{} of {}",
                    opt(m.map(|m| kib_text(m.used_kib))),
                    opt(m.map(|m| kib_text(m.total_kib)))
                ),
                format!("{} available", opt(m.and_then(|m| k(m.available_kib)))),
            ],
            pct.map_or(theme.text, |p| level_color(p, theme)),
            theme,
        ));
        body = body.child(graph_box(
            &self.model.mem,
            Scale::Percent,
            self.ranges[Panel::Mem as usize],
            theme,
        ));
        let cache = m.and_then(|m| {
            m.cached_kib
                .map(|c| c.saturating_add(m.buffers_kib.unwrap_or(0)))
        });
        body = body.child(caption(
            format!(
                "Cache {} \u{b7} Swap {} of {}",
                opt(k(cache)),
                opt(m.map(|m| kib_text(m.swap_used_kib))),
                opt(m.map(|m| kib_text(m.swap_total_kib))),
            ),
            theme,
        ));
        body = body.child(sub_heading("Details", theme));
        let rows: [(&str, Option<u64>); 13] = [
            ("Total", m.map(|m| m.total_kib)),
            ("Used", m.map(|m| m.used_kib)),
            ("Available", m.and_then(|m| m.available_kib)),
            ("Free", m.and_then(|m| m.free_kib)),
            ("Buffers", m.and_then(|m| m.buffers_kib)),
            ("Cached", m.and_then(|m| m.cached_kib)),
            ("Shared", m.and_then(|m| m.shmem_kib)),
            ("Slab", m.and_then(|m| m.slab_kib)),
            ("Swap used", m.map(|m| m.swap_used_kib)),
            ("Swap cached", m.and_then(|m| m.swap_cached_kib)),
            ("Committed", m.and_then(|m| m.committed_kib)),
            ("Commit limit", m.and_then(|m| m.commit_limit_kib)),
            ("Dirty", m.and_then(|m| m.dirty_kib)),
        ];
        for (label, v) in rows {
            body = body.child(detail_row(label, k(v), theme));
        }
        body
    }

    fn disk_body(
        &self,
        d: Option<&HostDetail>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let fs = d.map(|d| d.filesystems.as_slice()).unwrap_or_default();
        let pick = pick_filesystem(fs, self.fs_pick.as_deref()).map(|i| &fs[i]);
        let mut body = div();
        if !fs.is_empty() {
            let view = cx.entity().downgrade();
            let items = fs
                .iter()
                .map(|f| {
                    let mount = f.mount.clone();
                    let view = view.clone();
                    let label = format!(
                        "{}  {}  {}",
                        f.mount,
                        f.fs_type.clone().unwrap_or_default(),
                        fs_percent(f).map_or_else(|| DASH.to_string(), |p| format!("{p:.0} %"))
                    );
                    DropdownItem::new(
                        label,
                        pick.is_some_and(|p| p.mount == f.mount),
                        move |_, _, cx| {
                            let mount = mount.clone();
                            let _ = view.update(cx, |v, cx| {
                                v.fs_pick = Some(mount);
                                v.fs_open = false;
                                cx.notify();
                            });
                        },
                    )
                })
                .collect();
            let (v1, v2) = (view.clone(), view);
            body = body.child(dropdown(
                "metrics-fs",
                pick.map_or_else(String::new, |p| match &p.fs_type {
                    Some(t) => format!("{}  ({t}, {})", p.mount, p.source),
                    None => format!("{}  ({})", p.mount, p.source),
                }),
                self.fs_open,
                true,
                items,
                move |_, _, cx| {
                    let _ = v1.update(cx, |v, cx| {
                        v.fs_open = !v.fs_open;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = v2.update(cx, |v, cx| {
                        v.fs_open = false;
                        cx.notify();
                    });
                },
                theme,
            ));
        }
        let pct = pick.and_then(fs_percent);
        body = body.child(big_figure(
            pct.map(|p| format!("{p:.0} %")),
            vec![
                format!(
                    "{} of {}",
                    opt(pick.map(|f| kib_text(f.used_kib))),
                    opt(pick.map(|f| kib_text(f.total_kib)))
                ),
                format!("{} available", opt(pick.map(|f| kib_text(f.avail_kib)))),
            ],
            pct.map_or(theme.text, |p| level_color(p, theme)),
            theme,
        ));
        let (r, w) = d.map_or((None, None), |d| {
            let p = d.history_point(0);
            (p.disk_read_bps, p.disk_write_bps)
        });
        body = body
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(caption("Throughput, all disks", theme))
                    .child(div().flex_1())
                    .child(rates(r, w, ["R", "W"], theme)),
            )
            .child(graph_box(
                &self.model.disk,
                Scale::Rate,
                self.ranges[Panel::Disk as usize],
                theme,
            ));
        body = body.child(sub_heading("Physical disks", theme));
        let devices = d.map(|d| d.block_devices.as_slice()).unwrap_or_default();
        if devices.is_empty() {
            return body.child(caption(
                "None readable (a container, or /sys/block is not available).",
                theme,
            ));
        }
        for dev in devices {
            let kind = match dev.rotational {
                Some(true) => "HDD",
                Some(false) => "SSD",
                None => DASH,
            };
            let title = match &dev.model {
                Some(m) => format!("{}  {m}", dev.name),
                None => dev.name.clone(),
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap(px(3.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(theme.border.opacity(0.4))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                mono(title, theme)
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis(),
                            )
                            .child(pill(kind, theme.text_muted, theme))
                            .when(dev.removable == Some(true), |d| {
                                d.child(pill("removable", theme.text_muted, theme))
                            })
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .child(opt(dev.size_bytes.map(size_text))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(rates(dev.read_bps, dev.write_bps, ["R", "W"], theme))
                                    .child(caption(
                                        format!(
                                            "busy {} \u{b7} latency {}",
                                            opt(dev.busy_percent.map(|b| format!("{b:.0} %"))),
                                            opt(dev.latency_ms.map(|l| format!("{l:.1} ms")))
                                        ),
                                        theme,
                                    )),
                            )
                            .child(mini_graph(self.model.devices.get(&dev.name), theme)),
                    ),
            );
        }
        body
    }

    /// The uptime as of now: the reading's uptime plus the time since it
    /// was taken (`at`), and when the host started.
    fn uptime_body(&self, d: Option<&HostDetail>, at: i64, now: i64, theme: &Theme) -> gpui::Div {
        let read = d.and_then(|d| d.system.uptime_secs);
        let up = read.map(|u| u.saturating_add(((now - at).max(0) / 1000) as u64));
        let since = read.and_then(|u| {
            let at = at / 1000 - u as i64;
            chrono::DateTime::from_timestamp(at, 0).map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("since %-d %b %Y, %H:%M")
                    .to_string()
            })
        });
        div()
            .child(
                div()
                    .text_size(px(26.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .font_family(theme.display_font.clone())
                    .text_color(if up.is_some() {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(opt(up.map(uptime_text))),
            )
            .children(since.map(|s| caption(s, theme)))
    }

    fn system_body(&self, d: Option<&HostDetail>, theme: &Theme) -> gpui::Div {
        let s = d.map(|d| &d.system);
        let cpu = d.and_then(|d| d.cpu.as_ref()).and_then(|c| c.model.clone());
        div()
            .child(detail_row(
                "Hostname",
                s.and_then(|s| s.hostname.clone()),
                theme,
            ))
            .child(detail_row("OS", s.and_then(|s| s.os_pretty.clone()), theme))
            .child(detail_row(
                "Kernel",
                s.and_then(|s| s.kernel.clone()),
                theme,
            ))
            .child(detail_row(
                "Architecture",
                s.and_then(|s| s.arch.clone()),
                theme,
            ))
            .child(detail_row("CPU", cpu, theme))
            .child(detail_row(
                "Virtualization",
                d.map(|d| {
                    d.system
                        .virtualization
                        .clone()
                        .unwrap_or_else(|| "none detected".into())
                }),
                theme,
            ))
    }

    fn net_body(&self, d: Option<&HostDetail>, theme: &Theme) -> gpui::Div {
        let p = d.map(|d| d.history_point(0));
        let mut body = div()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(caption("All interfaces", theme))
                    .child(div().flex_1())
                    .child(rates(
                        p.and_then(|p| p.net_in_bps),
                        p.and_then(|p| p.net_out_bps),
                        ["\u{2193}", "\u{2191}"],
                        theme,
                    )),
            )
            .child(graph_box(
                &self.model.net,
                Scale::Rate,
                self.ranges[Panel::Net as usize],
                theme,
            ));
        let ifaces = d.map(|d| d.interfaces.as_slice()).unwrap_or_default();
        if ifaces.is_empty() {
            return body.child(caption(DASH, theme));
        }
        for (n, i) in ifaces.iter().enumerate() {
            let up = i.state.as_deref() == Some("up");
            let state = i.state.clone().unwrap_or_else(|| DASH.to_string());
            let addr = match i.addresses.len() {
                0 => i.mac.clone(),
                1 => Some(i.addresses[0].clone()),
                k => Some(format!("{} (+{})", i.addresses[0], k - 1)),
            };
            let all = i.addresses.join("\n");
            body = body.child(
                div()
                    .id(("mx-iface", n))
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(10.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(theme.border.opacity(0.4))
                    .when(!all.is_empty(), |d| d.tooltip(tooltip(all)))
                    .child(crate::chrome::status_dot(
                        if up { theme.success } else { theme.text_muted },
                        7.0,
                        theme,
                    ))
                    .child(
                        mono(i.name.clone(), theme)
                            .w(px(90.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .text_ellipsis(),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                mono(opt(addr), theme)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis(),
                            )
                            .child(caption(state, theme)),
                    )
                    .child(rates(i.rx_bps, i.tx_bps, ["\u{2193}", "\u{2191}"], theme))
                    .child(mini_graph(self.model.ifaces.get(&i.name), theme)),
            );
        }
        body
    }

    fn logins_body(&self, d: Option<&HostDetail>, theme: &Theme) -> gpui::Div {
        let Some(d) = d else {
            return div().child(caption(DASH, theme));
        };
        let rows = match logins_view(&d.logins) {
            LoginsView::Note(n) => return div().child(caption(n, theme)),
            LoginsView::Rows(r) => r,
        };
        let head = |t: &'static str, w: Option<f32>| {
            let c = div()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(t);
            match w {
                Some(w) => c.w(px(w)).flex_shrink_0(),
                None => c.flex_1().min_w_0(),
            }
        };
        let mut body = div().child(
            div()
                .flex()
                .flex_row()
                .flex_shrink_0()
                .gap(px(12.0))
                .pb(px(2.0))
                .border_b_1()
                .border_color(theme.border)
                .child(head("User", Some(120.0)))
                .child(head("From", None))
                .child(head("Time (this computer)", Some(230.0)))
                .child(head("", Some(110.0))),
        );
        for l in rows {
            let when = l
                .at_secs
                .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                })
                // Not an ISO time: as the host printed it, in its zone.
                .unwrap_or_else(|| format!("{} (host time)", l.when));
            let from = l.from.clone().unwrap_or_else(|| "local".into());
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(12.0))
                    .py(px(3.0))
                    .border_b_1()
                    .border_color(theme.border.opacity(0.4))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .w(px(120.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(l.user.clone()),
                    )
                    .child(
                        mono(from, theme)
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis(),
                    )
                    .child(div().w(px(230.0)).flex_shrink_0().child(when))
                    .child(
                        div()
                            .w(px(110.0))
                            .flex_shrink_0()
                            .when(l.still_logged_in, |d| {
                                d.child(pill("still logged in", theme.success, theme))
                            }),
                    ),
            );
        }
        body
    }

    /// The containers (#84): how many are up, then each with its state,
    /// problems first. As the web page's Metrics shows them.
    fn docker_body(&self, d: Option<&HostDetail>, theme: &Theme) -> gpui::Div {
        let Some(d) = d else {
            return div().child(caption(DASH, theme));
        };
        let lines = match &d.docker {
            DockerState::Absent => return div().child(caption(DASH, theme)),
            DockerState::NoPermission => {
                return div().child(caption(
                    "Docker is installed, but the account OpnTerm signs in with may not use \
                     it (it needs to be in the docker group).",
                    theme,
                ));
            }
            DockerState::Containers(_) => container_lines(&d.docker),
        };
        let Some((summary, tone)) = docker_summary(&lines) else {
            return div().child(caption("No containers.", theme));
        };
        let color = |tone: &str| match tone {
            "ok" => theme.success,
            "warn" => theme.warning,
            "err" => theme.danger,
            _ => theme.text_muted,
        };
        let problems = lines.iter().filter(|c| c.problem).count();
        let mut head = div().flex().flex_row().items_baseline().gap(px(8.0)).child(
            div()
                .text_size(px(18.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if tone == "ok" {
                    theme.text
                } else {
                    color(tone)
                })
                .child(summary),
        );
        if problems > 0 {
            head = head.child(caption(
                match problems {
                    1 => "1 needs attention".to_string(),
                    n => format!("{n} need attention"),
                },
                theme,
            ));
        }
        let mut body = div().child(head);
        for c in &lines {
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(12.0))
                    .py(px(3.0))
                    .border_b_1()
                    .border_color(theme.border.opacity(0.4))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(c.name.clone()),
                    )
                    .child(pill(container_text(c.state), color(c.tone()), theme)),
            );
        }
        body
    }

    /// The badge and its colour.
    fn status(&self, now: i64, theme: &Theme) -> (String, Hsla) {
        if self.info.unlock.is_none() {
            return ("Locked".into(), theme.text_muted);
        }
        match self.page.block {
            Some(DetailBlock::Unavailable) => return ("Not available".into(), theme.text_muted),
            Some(DetailBlock::SignInNeeded) => {
                return (Badge::SignIn.text().into(), theme.warning);
            }
            Some(DetailBlock::HostKeyChanged) => {
                return (Badge::HostKeyChanged.text().into(), theme.warning);
            }
            Some(DetailBlock::MetricsOff) => return ("Metrics off".into(), theme.text_muted),
            Some(DetailBlock::NotSsh) => return ("Not SSH".into(), theme.text_muted),
            Some(DetailBlock::Issue(_) | DetailBlock::ParkedUntil(_)) => {
                return ("No metrics".into(), theme.text_muted);
            }
            None => {}
        }
        let fresh = self
            .page
            .latest
            .as_ref()
            .is_some_and(|(at, _)| now - at <= STALE_AFTER_MS);
        if fresh {
            ("Live".into(), theme.success)
        } else if let Some((_, e)) = self.page.last_error {
            if e == ProbeError::Unreachable {
                ("Unreachable".into(), theme.danger)
            } else {
                ("Retrying".into(), theme.warning)
            }
        } else if self.page.running && self.shown().is_none() {
            ("Connecting\u{2026}".into(), theme.text_muted)
        } else {
            (Badge::LastKnown.text().into(), theme.text_muted)
        }
    }

    /// A line under the header: why there are no live figures.
    fn notice(&self, now: i64) -> Option<String> {
        if self.info.unlock.is_none() {
            return Some(
                "The workspace is locked. Unlock it to see this host\u{2019}s metrics.".into(),
            );
        }
        if let Some(b) = self.page.block {
            return Some(b.text());
        }
        let shown = self.shown();
        let stale = shown
            .as_ref()
            .is_none_or(|(at, _)| now - at > STALE_AFTER_MS);
        match (&self.page.last_error, stale) {
            (Some((_, e)), true) => Some(match (e, &shown) {
                (ProbeError::Unreachable, Some(_)) => {
                    "Unreachable \u{2014} showing the last values and stored history.".into()
                }
                (ProbeError::Unreachable, None) => "Unreachable.".into(),
                (e, _) => format!("The last check failed ({e}); trying again."),
            }),
            _ => None,
        }
    }
}

impl Render for MetricsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let now = now_ms();
        for id in PANEL_IDS {
            self.scrolls.entry(id).or_default();
        }
        // The measure spans the padding box: the panels get 2 x 16 px less.
        let measured = self.width.get() - 32.0;
        let width = if measured > 0.0 {
            measured
        } else {
            let settings = AppSettings::get(cx);
            let sidebar = if settings.sidebar_collapsed {
                0.0
            } else {
                settings.sidebar_width()
            };
            f32::from(window.viewport_size().width) - sidebar - 72.0
        };
        let measure = {
            let cell = self.width.clone();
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
            .w_full()
            .h(px(1.0))
        };

        let (badge, badge_color) = self.status(now, &theme);
        let shown = self.shown();
        let age = shown.as_ref().map(|(at, _)| now - at);
        // A host without figures (a switch, locked) shows no age.
        let no_figures = matches!(
            self.page.block,
            Some(DetailBlock::Issue(_) | DetailBlock::NotSsh)
        ) || self.info.unlock.is_none();
        let updated = match (age.filter(|_| !no_figures), self.page.running) {
            (Some(a), _) => format!("Updated {}", update_age_text(a)),
            (None, true) => "Reading\u{2026}".into(),
            (None, false) if no_figures => String::new(),
            (None, false) => "No figures yet".into(),
        };
        let header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.0))
            .child(crate::sidebar::metrics_glyph(theme.accent))
            .child(
                div()
                    .text_size(px(20.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .font_family(theme.display_font.clone())
                    .child(if self.info.name.is_empty() {
                        "Metrics".to_string()
                    } else {
                        self.info.name.clone()
                    }),
            )
            .child(mono(self.info.target.clone(), &theme).text_color(theme.text_muted))
            .child(pill(badge, badge_color, &theme))
            .child(div().flex_1())
            .child(caption(updated, &theme))
            .child(
                div()
                    .id("metrics-refresh")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_input)
                    .cursor_pointer()
                    .hover(|s| s.border_color(theme.accent))
                    .text_size(px(12.0))
                    .child("\u{21bb} Refresh")
                    .tooltip(tooltip("Read the figures now"))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_now(cx))),
            );
        let notice = self.notice(now).map(|n| {
            div()
                .flex_shrink_0()
                .px(px(12.0))
                .py(px(6.0))
                .rounded(theme.radius)
                .bg(theme.accent_soft)
                .border_1()
                .border_color(theme.border)
                .child(n)
        });

        let mut root = div()
            .id("metrics-page")
            .key_context("Metrics")
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
            )
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .gap(px(GAP))
            .p(px(16.0))
            .overflow_y_scroll()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(measure)
            .child(header)
            .children(notice);
        if no_figures {
            return root;
        }

        let cols: usize = if width >= 1100.0 {
            3
        } else if width >= 720.0 {
            2
        } else {
            1
        };
        // Rounded down, so rounding never wraps a row.
        let col_w = ((width - GAP * (cols as f32 - 1.0)) / cols as f32 - 0.5)
            .floor()
            .max(200.0);
        let span = |n: usize| col_w * n as f32 + GAP * (n as f32 - 1.0);
        let d = shown.as_ref().map(|(_, d)| d.as_ref());
        let taken_at = shown.as_ref().map_or(now, |(at, _)| *at);
        let cpu = self.panel(
            "mx-cpu",
            "CPU",
            Some(Panel::Cpu),
            BIG_H,
            self.cpu_body(d, col_w, &theme),
            &theme,
            cx,
        );
        let mem = self.panel(
            "mx-mem",
            "Memory",
            Some(Panel::Mem),
            BIG_H,
            self.mem_body(d, &theme),
            &theme,
            cx,
        );
        let disk_body = self.disk_body(d, &theme, cx);
        let disk = self.panel(
            "mx-disk",
            "Disk",
            Some(Panel::Disk),
            BIG_H,
            disk_body,
            &theme,
            cx,
        );
        let net = self.panel(
            "mx-net",
            "Network interfaces",
            Some(Panel::Net),
            NET_H,
            self.net_body(d, &theme),
            &theme,
            cx,
        );
        let logins = self.panel(
            "mx-logins",
            "SSH logins",
            None,
            LOGINS_H,
            self.logins_body(d, &theme),
            &theme,
            cx,
        );
        // Docker beside the logins, on hosts that have it.
        let docker = d
            .filter(|d| !matches!(d.docker, DockerState::Absent))
            .map(|_| {
                self.panel(
                    "mx-docker",
                    "Docker",
                    None,
                    LOGINS_H,
                    self.docker_body(d, &theme),
                    &theme,
                    cx,
                )
            });
        let has_docker = docker.is_some();
        // Uptime above system information, as tall as its row.
        let stack = |height: f32, this: &Self, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .gap(px(GAP))
                .h(px(height))
                .child(this.panel(
                    "mx-uptime",
                    "Uptime",
                    None,
                    UPTIME_H,
                    this.uptime_body(d, taken_at, now, &theme),
                    &theme,
                    cx,
                ))
                .child(this.panel(
                    "mx-system",
                    "System information",
                    None,
                    height - UPTIME_H - GAP,
                    this.system_body(d, &theme),
                    &theme,
                    cx,
                ))
        };
        let sized = |e: gpui::Div, n: usize| e.w(px(span(n))).flex_shrink_0();
        let grid = div().flex().flex_row().flex_wrap().gap(px(GAP)).w_full();
        let grid = match cols {
            3 => {
                let side = stack(NET_H, self, cx);
                grid.child(sized(cpu, 1))
                    .child(sized(mem, 1))
                    .child(sized(disk, 1))
                    .child(sized(net, 2))
                    .child(sized(side, 1))
                    .child(sized(logins, if has_docker { 2 } else { 3 }))
                    .children(docker.map(|p| sized(p, 1)))
            }
            2 => {
                let side = stack(BIG_H, self, cx);
                grid.child(sized(cpu, 1))
                    .child(sized(mem, 1))
                    .child(sized(disk, 1))
                    .child(sized(side, 1))
                    .child(sized(net, 2))
                    .child(sized(logins, 2))
                    .children(docker.map(|p| sized(p, 2)))
            }
            _ => {
                let side = stack(UPTIME_H + GAP + 220.0, self, cx);
                grid.child(sized(cpu, 1))
                    .child(sized(mem, 1))
                    .child(sized(disk, 1))
                    .child(sized(side, 1))
                    .child(sized(net, 1))
                    .child(sized(logins, 1))
                    .children(docker.map(|p| sized(p, 1)))
            }
        };
        root = root.child(grid);
        root
    }
}
