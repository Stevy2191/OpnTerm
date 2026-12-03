// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-host Metrics page (Task 2 of the host metrics plan): its view
//! model and the scheduler of its detail runs. Pure: no I/O, no clock (the
//! caller passes the time in milliseconds).
//!
//! - **Live ring:** each detail run (every [`DETAIL_EVERY_MS`] while a
//!   Metrics tab of the host is shown) adds a [`LivePoint`]; the ring keeps
//!   [`LIVE_SPAN_MS`] of them, in memory only.
//! - **Graphs:** a [`Range`] cuts its span into [`GRAPH_BUCKETS`] buckets,
//!   aligned to the bucket size so they do not shift between reads; each
//!   bucket is the mean of the points in it. A hole longer than the
//!   range's [`Range::bridge_ms`] is drawn as a gap ([`segments`]).
//! - **Scheduling:** [`DetailScheduler`] never starts a host's run while
//!   its previous one is outstanding, backs off after failures and forgets
//!   hosts no shown tab watches. What blocks a host (locked, metrics off,
//!   parked, a switch) is [`detail_block`].
//!
//! Login records are shown only: nothing here logs or stores them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use opnterm_core::ids::HostId;
use opnterm_metrics::{
    CpuCounters, Filesystem, HistoryPoint, HostDetail, HostSample, HostStatus, Login, Logins,
    MetricsIssue, ProbeError,
};

use crate::dashboard::{age_text, issue_text};

/// How often a shown Metrics tab's host runs the detail command.
pub const DETAIL_EVERY_MS: i64 = 5_000;
/// A run may start this much before it is due (the runner ticks every
/// second, so runs land about every [`DETAIL_EVERY_MS`], not a tick later).
pub const DUE_EARLY_MS: i64 = 500;
/// The longest wait after failed runs.
pub const DETAIL_BACKOFF_MAX_MS: i64 = 60_000;
/// How much the live ring keeps.
pub const LIVE_SPAN_MS: i64 = 10 * 60_000;
/// At most this many live points (a little more than the span holds).
pub const LIVE_MAX: usize = 150;
/// The latest detail is stored at most this often per host.
pub const SAVE_DETAIL_EVERY_MS: i64 = 30_000;
/// Buckets in every graph.
pub const GRAPH_BUCKETS: usize = 120;
/// Shown figures older than this are "last known", not live.
pub const STALE_AFTER_MS: i64 = 20_000;

// --- Ranges and graphs ----------------------------------------------------

/// A graph's time range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Range {
    /// The in-memory ring (5 s points, about 10 min).
    #[default]
    Live,
    Hour,
    SixHours,
    Day,
    Week,
}

impl Range {
    pub const ALL: [Range; 5] = [
        Range::Live,
        Range::Hour,
        Range::SixHours,
        Range::Day,
        Range::Week,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Range::Live => "LIVE",
            Range::Hour => "1H",
            Range::SixHours => "6H",
            Range::Day => "24H",
            Range::Week => "7D",
        }
    }

    pub fn span_ms(self) -> i64 {
        const H: i64 = 60 * 60_000;
        match self {
            Range::Live => LIVE_SPAN_MS,
            Range::Hour => H,
            Range::SixHours => 6 * H,
            Range::Day => 24 * H,
            Range::Week => 7 * 24 * H,
        }
    }

    /// One bucket: 5 s live, 30 s for 1H, 3 min for 6H, 12 min for 24H,
    /// 84 min for 7D.
    pub fn bucket_ms(self) -> i64 {
        self.span_ms() / GRAPH_BUCKETS as i64
    }

    /// The longest hole between two points still drawn as a line. Live
    /// points come every 5 s; history may hold only the Dashboard's 60 s
    /// points, or averages one bucket apart.
    pub fn bridge_ms(self) -> i64 {
        match self {
            Range::Live => 2 * DETAIL_EVERY_MS + DETAIL_EVERY_MS / 2,
            r => (150_000).max(2 * r.bucket_ms()),
        }
    }

    /// How close a point of this computer's history must be for a server
    /// point to be left out ([`fill_gaps`]): half the longest line drawn,
    /// so a hole the graph would bridge anyway gets nothing from the
    /// server.
    pub fn fill_near_ms(self) -> i64 {
        self.bridge_ms() / 2
    }

    /// How long a read of this range's history is used before it is read
    /// again (never for the live ring, which is in memory).
    pub fn reread_after_ms(self) -> i64 {
        match self {
            Range::Live => 0,
            Range::Hour => 30_000,
            Range::SixHours => 2 * 60_000,
            Range::Day => 5 * 60_000,
            Range::Week => 15 * 60_000,
        }
    }

    /// Where its last bucket ends at `now_ms`: the next bucket boundary.
    pub fn end_ms(self, now_ms: i64) -> i64 {
        let b = self.bucket_ms();
        now_ms.div_euclid(b).saturating_add(1).saturating_mul(b)
    }

    /// The times its history read covers at `now_ms` (from included, to
    /// excluded).
    pub fn window(self, now_ms: i64) -> (i64, i64) {
        let end = self.end_ms(now_ms);
        (end.saturating_sub(self.span_ms()), end)
    }
}

/// The mean of the values in each of [`GRAPH_BUCKETS`] buckets of `range`
/// ending at `end_ms`; a bucket without values is `None`. Values outside
/// the window, and non-finite ones, are left out.
pub fn bucketize(
    values: impl IntoIterator<Item = (i64, Option<f64>)>,
    end_ms: i64,
    range: Range,
) -> Vec<Option<f64>> {
    let b = range.bucket_ms();
    let start = end_ms.saturating_sub(range.span_ms());
    let mut sums = vec![(0.0f64, 0u32); GRAPH_BUCKETS];
    for (at, v) in values {
        let Some(v) = v.filter(|v| v.is_finite()) else {
            continue;
        };
        if at < start || at >= end_ms {
            continue;
        }
        let i = ((at - start) / b) as usize;
        if let Some(s) = sums.get_mut(i) {
            s.0 += v;
            s.1 += 1;
        }
    }
    sums.into_iter()
        .map(|(s, n)| (n > 0).then(|| s / f64::from(n)))
        .collect()
}

/// The lines to draw: runs of buckets with values, where two values more
/// than `max_step` buckets apart are not joined (a gap). A run of one
/// value is a dot.
pub fn segments(values: &[Option<f64>], max_step: usize) -> Vec<Vec<(usize, f64)>> {
    let max_step = max_step.max(1);
    let mut out: Vec<Vec<(usize, f64)>> = Vec::new();
    let mut last: Option<usize> = None;
    for (i, v) in values.iter().enumerate() {
        let Some(v) = v else { continue };
        match (last, out.last_mut()) {
            (Some(l), Some(run)) if i - l <= max_step => run.push((i, *v)),
            _ => out.push(vec![(i, *v)]),
        }
        last = Some(i);
    }
    out
}

/// How a graph's values are scaled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// 0–100.
    Percent,
    /// Bytes per second, from 0 to a round maximum above the highest.
    Rate,
}

/// One drawn graph: each series' lines over [`GRAPH_BUCKETS`] buckets,
/// and the value at the top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub series: Vec<Vec<Vec<(usize, f64)>>>,
    pub max: f64,
}

impl Graph {
    /// Whether nothing at all is drawn.
    pub fn is_empty(&self) -> bool {
        self.series.iter().all(|s| s.is_empty())
    }
}

/// A graph of `series` (each a list of timed values) over `range` ending
/// at `end_ms`.
pub fn graph(
    series: Vec<Vec<(i64, Option<f64>)>>,
    end_ms: i64,
    range: Range,
    scale: Scale,
) -> Graph {
    let step = (range.bridge_ms() / range.bucket_ms()).max(1) as usize;
    let mut top: f64 = 0.0;
    let series: Vec<Vec<Vec<(usize, f64)>>> = series
        .into_iter()
        .map(|s| {
            let b = bucketize(s, end_ms, range);
            for v in b.iter().flatten() {
                top = top.max(*v);
            }
            segments(&b, step)
        })
        .collect();
    let max = match scale {
        Scale::Percent => 100.0,
        Scale::Rate => nice_ceiling(top),
    };
    Graph { series, max }
}

/// A round maximum at or above `v` for a rate axis: 1, 2 or 5 times a
/// power of ten of a binary unit (B, KiB, MiB…), at least 1 KiB/s.
pub fn nice_ceiling(v: f64) -> f64 {
    let v = if v.is_finite() { v.max(1024.0) } else { 1024.0 };
    let mut unit = 1.0f64;
    while v / unit >= 1024.0 {
        unit *= 1024.0;
    }
    let x = v / unit;
    // Never "1000 KiB/s": past 500 of a unit, the next unit.
    for m in [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0] {
        if m >= x {
            return m * unit;
        }
    }
    1024.0 * unit
}

/// Bytes per second in binary units, as sizes are: "512 B/s", "4.0 KiB/s",
/// "12 MiB/s".
pub fn rate_text(bps: f64) -> String {
    let bps = if bps.is_finite() { bps.max(0.0) } else { 0.0 };
    format!("{}/s", size_text(bps.round() as u64))
}

/// The figures one graph shows, from a history point.
pub type Figure = fn(&HistoryPoint) -> Option<f64>;

pub fn cpu_figure(p: &HistoryPoint) -> Option<f64> {
    p.cpu.map(f64::from)
}

pub fn mem_figure(p: &HistoryPoint) -> Option<f64> {
    match (p.mem_used_kib, p.mem_total_kib) {
        (Some(u), Some(t)) if t > 0 => Some((u as f64 * 100.0 / t as f64).clamp(0.0, 100.0)),
        _ => None,
    }
}

pub fn disk_read_figure(p: &HistoryPoint) -> Option<f64> {
    p.disk_read_bps.map(|v| v as f64)
}

pub fn disk_write_figure(p: &HistoryPoint) -> Option<f64> {
    p.disk_write_bps.map(|v| v as f64)
}

pub fn net_in_figure(p: &HistoryPoint) -> Option<f64> {
    p.net_in_bps.map(|v| v as f64)
}

pub fn net_out_figure(p: &HistoryPoint) -> Option<f64> {
    p.net_out_bps.map(|v| v as f64)
}

/// The timed values of `figure` in `points`.
pub fn figure_series(points: &[HistoryPoint], figure: Figure) -> Vec<(i64, Option<f64>)> {
    points.iter().map(|p| (p.at_ms, figure(p))).collect()
}

/// A graph of `figures` from history points (the live ring's or the
/// store's).
pub fn points_graph(
    points: &[HistoryPoint],
    figures: &[Figure],
    now_ms: i64,
    range: Range,
    scale: Scale,
) -> Graph {
    let series = figures.iter().map(|f| figure_series(points, *f)).collect();
    graph(series, range.end_ms(now_ms), range, scale)
}

// --- The server's history -------------------------------------------------

/// The history points of the server's samples of a host (level 2
/// monitoring): one for each sample whose probe found metrics, as the
/// Dashboard records its own (a down host or a Telnet check gives none).
pub fn server_points(samples: &[HostSample]) -> Vec<HistoryPoint> {
    samples
        .iter()
        .filter_map(|s| {
            s.probe
                .as_ref()
                .filter(|p| p.found_anything())
                .map(|p| p.history_point(s.at_ms))
        })
        .collect()
}

/// `local` with the holes filled from `server`: a server point is taken
/// only when no local point is within `near_ms` of it, so where this
/// computer has history it is drawn as it is, and the server's shows only
/// where this computer has none (it was off, asleep or away). Both are
/// sorted by time; so is the result.
pub fn fill_gaps(
    local: &[HistoryPoint],
    server: &[HistoryPoint],
    near_ms: i64,
) -> Vec<HistoryPoint> {
    let covered = |at: i64| {
        let i = local.partition_point(|p| p.at_ms < at);
        let after = local.get(i).is_some_and(|p| p.at_ms - at <= near_ms);
        let before = i > 0 && at - local[i - 1].at_ms <= near_ms;
        after || before
    };
    let mut out: Vec<HistoryPoint> = local
        .iter()
        .copied()
        .chain(server.iter().copied().filter(|p| !covered(p.at_ms)))
        .collect();
    out.sort_by_key(|p| p.at_ms);
    out
}

/// How long a failed or impossible fetch of the server's history waits
/// before the next.
pub const SERVER_RETRY_MS: i64 = 60_000;

/// The server's history of one host for its Metrics tab, in memory only:
/// fetched once for the longest range shown, then only what is new, at
/// most as often as the shortest range shown rereads its own history.
#[derive(Debug, Default)]
pub struct ServerHistory {
    /// Covered from this time (the `since` of the last full fetch).
    from: Option<i64>,
    points: Vec<HistoryPoint>,
    /// The newest sample's time (with or without metrics): the next
    /// fetch asks for what came after it.
    last_ms: Option<i64>,
    fetched_at: Option<i64>,
    retry_at: i64,
    fetching: bool,
}

impl ServerHistory {
    /// The points fetched, oldest first.
    pub fn points(&self) -> &[HistoryPoint] {
        &self.points
    }

    /// The `since` (Unix ms) of the fetch due at `now_ms` for a window
    /// starting at `from_ms`, if one is: a full one when the window
    /// starts before what is held (at once), else what is new, once
    /// `every_ms` passed since the last. Never while one is running, nor
    /// before a retry is due.
    pub fn due(&self, from_ms: i64, every_ms: i64, now_ms: i64) -> Option<i64> {
        if self.fetching || now_ms < self.retry_at {
            return None;
        }
        match self.from {
            Some(f) if f <= from_ms => {
                let fresh = self.fetched_at.is_some_and(|t| now_ms - t < every_ms);
                (!fresh).then(|| self.last_ms.map_or(f, |l| l.saturating_add(1).max(f)))
            }
            _ => Some(from_ms),
        }
    }

    /// A fetch from `since` started.
    pub fn start(&mut self) {
        self.fetching = true;
    }

    /// No fetch can be made now (the workspace is not signed in to a
    /// server): asks again after [`SERVER_RETRY_MS`].
    pub fn unavailable(&mut self, now_ms: i64) {
        self.retry_at = now_ms.saturating_add(SERVER_RETRY_MS);
    }

    /// The fetch from `since` ended at `now_ms`: its points and its newest
    /// sample's time, or `None` when it failed (tried again after
    /// [`SERVER_RETRY_MS`]). A fetch from before what is held replaces it;
    /// a later one adds what is new. Points past the longest range go.
    pub fn finish(
        &mut self,
        since: i64,
        result: Option<(Vec<HistoryPoint>, Option<i64>)>,
        now_ms: i64,
    ) {
        self.fetching = false;
        let Some((points, last)) = result else {
            self.unavailable(now_ms);
            return;
        };
        if self.from.is_none_or(|f| since < f) {
            self.from = Some(since);
            self.points = points;
            self.last_ms = last;
        } else {
            let newest = self.points.last().map_or(i64::MIN, |p| p.at_ms);
            self.points
                .extend(points.into_iter().filter(|p| p.at_ms > newest));
            self.last_ms = self.last_ms.max(last);
        }
        self.fetched_at = Some(now_ms);
        let keep_from = Range::Week.window(now_ms).0;
        if self.from.is_some_and(|f| f < keep_from) {
            self.points.retain(|p| p.at_ms >= keep_from);
            self.from = Some(keep_from);
        }
    }

    /// The next [`Self::due`] asks for what is new at once (Refresh).
    pub fn expire(&mut self) {
        self.fetched_at = None;
        self.retry_at = 0;
    }
}

/// Counters older than this give no average: the run's own one-second
/// window is used (the host was not read for a while).
pub const CPU_AVERAGE_MAX_MS: i64 = 5 * 60_000;

/// The CPU figure to record for a run at `at_ms`: the busy share over the
/// whole time since the host's previous counters (from a probe or a detail
/// run) when they are recent and still count up, else the run's own
/// one-second `window` (the first run, after a pause or a reboot).
pub fn interval_cpu(
    previous: Option<(i64, CpuCounters)>,
    at_ms: i64,
    counters: Option<CpuCounters>,
    window: Option<f32>,
) -> Option<f32> {
    let average = previous
        .filter(|(t, _)| *t < at_ms && at_ms - t <= CPU_AVERAGE_MAX_MS)
        .zip(counters)
        .and_then(|((_, before), now)| now.busy_since(before));
    average.or(window)
}

// --- Live ring ------------------------------------------------------------

/// One detail run's figures for the live view: the whole-host point and
/// each interface's and disk's rates (only the live view has those).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LivePoint {
    pub point: HistoryPoint,
    /// Interface name, receive and send bytes per second.
    pub ifaces: Vec<(String, Option<u64>, Option<u64>)>,
    /// Disk name, read and write bytes per second.
    pub devices: Vec<(String, Option<u64>, Option<u64>)>,
}

impl LivePoint {
    pub fn from_detail(d: &HostDetail, at_ms: i64) -> Self {
        LivePoint {
            point: d.history_point(at_ms),
            ifaces: d
                .interfaces
                .iter()
                .map(|i| (i.name.clone(), i.rx_bps, i.tx_bps))
                .collect(),
            devices: d
                .block_devices
                .iter()
                .map(|b| (b.name.clone(), b.read_bps, b.write_bps))
                .collect(),
        }
    }
}

/// The last [`LIVE_SPAN_MS`] of live points, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveRing {
    points: VecDeque<LivePoint>,
    /// Each interface's and disk's timed rates, kept as points are added
    /// and dropped (so a graph never scans every point's list).
    ifaces: Named,
    devices: Named,
}

/// One interface's or disk's timed rates (time, in or read, out or write).
type Rates = VecDeque<(i64, Option<u64>, Option<u64>)>;
type Named = HashMap<String, Rates>;

fn index(map: &mut Named, at: i64, list: &[(String, Option<u64>, Option<u64>)], oldest: i64) {
    for (n, a, b) in list {
        map.entry(n.clone()).or_default().push_back((at, *a, *b));
    }
    map.retain(|_, q| {
        while q.front().is_some_and(|(t, _, _)| *t < oldest) {
            q.pop_front();
        }
        !q.is_empty()
    });
}

impl LiveRing {
    /// Adds a point; one not newer than the newest is ignored. Points more
    /// than [`LIVE_SPAN_MS`] older than the newest, and beyond
    /// [`LIVE_MAX`], are dropped.
    pub fn push(&mut self, p: LivePoint) {
        if self
            .points
            .back()
            .is_some_and(|l| l.point.at_ms >= p.point.at_ms)
        {
            return;
        }
        let newest = p.point.at_ms;
        self.points.push_back(p);
        while self.points.len() > LIVE_MAX
            || self
                .points
                .front()
                .is_some_and(|f| f.point.at_ms < newest.saturating_sub(LIVE_SPAN_MS))
        {
            self.points.pop_front();
        }
        let oldest = self.points.front().map_or(newest, |f| f.point.at_ms);
        if let Some(p) = self.points.back() {
            index(&mut self.ifaces, newest, &p.ifaces, oldest);
            index(&mut self.devices, newest, &p.devices, oldest);
        }
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn newest(&self) -> Option<&LivePoint> {
        self.points.back()
    }

    /// The whole-host points, oldest first.
    pub fn history(&self) -> Vec<HistoryPoint> {
        self.points.iter().map(|p| p.point).collect()
    }

    /// The live graph of one interface's receive and send rates.
    pub fn iface_graph(&self, name: &str, now_ms: i64) -> Graph {
        named_graph(self.ifaces.get(name), now_ms)
    }

    /// The live graph of one disk's read and write rates.
    pub fn device_graph(&self, name: &str, now_ms: i64) -> Graph {
        named_graph(self.devices.get(name), now_ms)
    }
}

fn named_graph(q: Option<&Rates>, now_ms: i64) -> Graph {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for (at, x, y) in q.into_iter().flatten() {
        a.push((*at, x.map(|v| v as f64)));
        b.push((*at, y.map(|v| v as f64)));
    }
    graph(
        vec![a, b],
        Range::Live.end_ms(now_ms),
        Range::Live,
        Scale::Rate,
    )
}

// --- Panels -----------------------------------------------------------------

/// The filesystem shown by default: `/`, else the fullest (of two equally
/// full, the bigger).
pub fn default_filesystem(fs: &[Filesystem]) -> Option<usize> {
    if let Some(i) = fs.iter().position(|f| f.mount == "/") {
        return Some(i);
    }
    fs.iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| {
            let pa = fs_fraction(a);
            let pb = fs_fraction(b);
            pa.total_cmp(&pb).then(a.total_kib.cmp(&b.total_kib))
        })
        .map(|(i, _)| i)
}

/// The filesystem to show: the one picked (by mount) while it exists,
/// else [`default_filesystem`].
pub fn pick_filesystem(fs: &[Filesystem], picked: Option<&str>) -> Option<usize> {
    picked
        .and_then(|m| fs.iter().position(|f| f.mount == m))
        .or_else(|| default_filesystem(fs))
}

fn fs_fraction(f: &Filesystem) -> f64 {
    if f.total_kib == 0 {
        0.0
    } else {
        f.used_kib as f64 / f.total_kib as f64
    }
}

/// A filesystem's use in percent (as `df` counts it: used of used plus
/// available, so reserved blocks count as full).
pub fn fs_percent(f: &Filesystem) -> Option<f32> {
    let room = f.used_kib.saturating_add(f.avail_kib);
    (room > 0).then(|| (f.used_kib as f64 * 100.0 / room as f64).clamp(0.0, 100.0) as f32)
}

/// How many columns of per-core bars fit `width` pixels: each at least
/// [`CORE_COLUMN_MIN`] wide, at most 4, never more than the cores.
pub fn core_columns(cores: usize, width: f32) -> usize {
    let fit = if width.is_finite() {
        (width / CORE_COLUMN_MIN).floor().max(1.0) as usize
    } else {
        1
    };
    fit.min(4).min(cores.max(1))
}

/// The narrowest column of per-core bars.
pub const CORE_COLUMN_MIN: f32 = 140.0;

/// Per-core bars laid out top to bottom, then left to right: the core
/// indices of each column.
pub fn core_layout(cores: usize, columns: usize) -> Vec<Vec<usize>> {
    let columns = columns.max(1).min(cores.max(1));
    let rows = cores.div_ceil(columns);
    (0..columns)
        .map(|c| (c * rows..((c + 1) * rows).min(cores)).collect())
        .filter(|c: &Vec<usize>| !c.is_empty())
        .collect()
}

/// What the logins panel shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginsView {
    Rows(Vec<Login>),
    /// Why there are no rows.
    Note(&'static str),
}

/// The logins to show, newest first: by time when every record has one,
/// else in `last`'s own order (newest first already).
pub fn logins_view(l: &Logins) -> LoginsView {
    match l {
        Logins::Missing => LoginsView::Note("Not read yet."),
        Logins::NoCommand => LoginsView::Note("Not readable: this host has no `last` command."),
        Logins::Unreadable => LoginsView::Note(
            "Not readable: the login records (wtmp) are missing or this user may not read them.",
        ),
        Logins::Records(r) if r.is_empty() => LoginsView::Note("No logins recorded."),
        Logins::Records(r) => LoginsView::Rows(logins_newest_first(r)),
    }
}

/// `list`, newest first.
pub fn logins_newest_first(list: &[Login]) -> Vec<Login> {
    let mut out = list.to_vec();
    if out.iter().all(|l| l.at_secs.is_some()) {
        // Stable: equal times keep `last`'s order.
        out.sort_by_key(|l| std::cmp::Reverse(l.at_secs));
    }
    out
}

/// "just now", "12 s ago", "3 min ago", "2 h ago", "yesterday"…
pub fn update_age_text(age_ms: i64) -> String {
    let age = age_ms.max(0);
    if age < 3_000 {
        "just now".into()
    } else if age < 60_000 {
        format!("{} s ago", age / 1000)
    } else {
        age_text(Duration::from_millis(age as u64))
    }
}

/// A size in bytes, short: "512 B", "4.0 KiB", "7.8 GiB", "1.5 TiB".
pub fn size_text(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < units.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else if v < 10.0 {
        format!("{v:.1} {}", units[u])
    } else {
        format!("{v:.0} {}", units[u])
    }
}

/// A size in KiB, short (see [`size_text`]).
pub fn kib_text(kib: u64) -> String {
    size_text(kib.saturating_mul(1024))
}

// --- What blocks a host's detail -----------------------------------------------

/// Why a host's Metrics page shows no live figures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailBlock {
    /// Its workspace is locked (or the host is not in the data now).
    Unavailable,
    NotSsh,
    MetricsOff,
    SignInNeeded,
    HostKeyChanged,
    /// It answers but gives no metrics (a switch, a refused command…).
    Issue(MetricsIssue),
    /// Metrics are paused until this time after such an answer.
    ParkedUntil(i64),
}

impl DetailBlock {
    pub fn text(self) -> String {
        match self {
            DetailBlock::Unavailable => {
                "Not available: the workspace is locked or the host was removed.".into()
            }
            DetailBlock::NotSsh => "Metrics are read over SSH; this host does not use SSH.".into(),
            DetailBlock::MetricsOff => {
                "Metrics are off for this host. Turn \u{201c}Collect metrics\u{201d} on in the host\u{2019}s or its folder\u{2019}s settings.".into()
            }
            DetailBlock::SignInNeeded => {
                "Sign in needed: connect once from the app. Background checks never ask for a password.".into()
            }
            DetailBlock::HostKeyChanged => {
                "Host key changed: connect from the app to check the new key. Background checks never trust a new key.".into()
            }
            DetailBlock::Issue(i) => issue_text(i).into(),
            DetailBlock::ParkedUntil(_) => {
                "Metrics are paused for this host after it gave none; they are tried again later.".into()
            }
        }
    }
}

/// What decides whether a host's detail may run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DetailInputs {
    /// In an unlocked workspace, watched by the collector.
    pub available: bool,
    pub ssh: bool,
    /// "Collect metrics" as resolved.
    pub metrics: bool,
    pub broken_route: bool,
    /// Parked for good (until its connection data changes).
    pub parked: bool,
    pub parked_until: Option<i64>,
    /// The latest Dashboard sample's status and reason.
    pub status: Option<HostStatus>,
    pub issue: Option<MetricsIssue>,
    /// The last detail run's failure, if the last run failed.
    pub last_error: Option<ProbeError>,
}

/// Why the host's detail must not run now, if it must not: the page shows
/// this instead of live figures, and nothing signs in.
pub fn detail_block(i: &DetailInputs, now_ms: i64) -> Option<DetailBlock> {
    if !i.available {
        return Some(DetailBlock::Unavailable);
    }
    if !i.ssh {
        return Some(DetailBlock::NotSsh);
    }
    if !i.metrics {
        return Some(DetailBlock::MetricsOff);
    }
    if i.broken_route {
        return Some(DetailBlock::Issue(MetricsIssue::BrokenRoute));
    }
    // A failed run never blocks by itself: what needs the user parks the
    // host in the collector (cleared when its connection data changes), and
    // a host that gives no metrics is parked for a while. The last failure
    // only picks the words.
    if i.parked {
        let key = i.status == Some(HostStatus::HostKeyChanged)
            || i.last_error == Some(ProbeError::HostKeyChanged);
        return Some(if key {
            DetailBlock::HostKeyChanged
        } else {
            DetailBlock::SignInNeeded
        });
    }
    // A timeout never blocks: the detail backs off by itself and is tried
    // again (the Dashboard's probe may still rest after its own timeout).
    let timed_out = i.issue == Some(MetricsIssue::TimedOut)
        || (i.issue.is_none() && i.last_error == Some(ProbeError::TimedOut));
    if timed_out {
        return None;
    }
    let issue = i.issue.filter(|x| x.lasting());
    let parked_until = i.parked_until.filter(|t| *t > now_ms);
    match (issue, parked_until) {
        (Some(x), _) => Some(DetailBlock::Issue(x)),
        (None, Some(_)) => match i.last_error.and_then(ProbeError::issue) {
            Some(x) if x.lasting() => Some(DetailBlock::Issue(x)),
            _ => parked_until.map(DetailBlock::ParkedUntil),
        },
        (None, None) => None,
    }
}

// --- Scheduling -------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Track {
    /// When the next run is due; `None`: at once.
    next_at: Option<i64>,
    /// Failed runs in a row.
    failures: u32,
}

/// Which watched host's detail to run when. A host's run never overlaps
/// its previous one, even across a lock or the host being unwatched and
/// watched again: the run in flight is remembered until it reports back.
#[derive(Clone, Debug, Default)]
pub struct DetailScheduler {
    tracks: HashMap<HostId, Track>,
    in_flight: HashSet<HostId>,
}

impl DetailScheduler {
    /// Watches exactly `hosts` (those a shown Metrics tab watches). New
    /// ones are due at once; others are forgotten (a run in flight still
    /// counts until it is done).
    pub fn set_watched(&mut self, hosts: impl IntoIterator<Item = HostId>) {
        let hosts: HashSet<HostId> = hosts.into_iter().collect();
        self.tracks.retain(|h, _| hosts.contains(h));
        for h in hosts {
            self.tracks.entry(h).or_default();
        }
    }

    pub fn is_watched(&self, host: HostId) -> bool {
        self.tracks.contains_key(&host)
    }

    pub fn watched(&self) -> impl Iterator<Item = HostId> + '_ {
        self.tracks.keys().copied()
    }

    pub fn in_flight(&self, host: HostId) -> bool {
        self.in_flight.contains(&host)
    }

    /// The runs to start now: watched hosts that are not `blocked`, have
    /// no run in flight and are due (within [`DUE_EARLY_MS`]). They count
    /// as in flight until [`DetailScheduler::done`].
    pub fn due(&mut self, now_ms: i64, blocked: impl Fn(HostId) -> bool) -> Vec<HostId> {
        let mut out = Vec::new();
        for (h, t) in &mut self.tracks {
            if self.in_flight.contains(h) || blocked(*h) {
                continue;
            }
            if t.next_at
                .is_some_and(|n| n > now_ms.saturating_add(DUE_EARLY_MS))
            {
                continue;
            }
            t.next_at = Some(now_ms.saturating_add(DETAIL_EVERY_MS));
            out.push(*h);
        }
        self.in_flight.extend(out.iter().copied());
        out.sort_by_key(|h| h.0);
        out
    }

    /// A run of `host` finished. A failure waits longer: 5 s doubling to
    /// [`DETAIL_BACKOFF_MAX_MS`]; a success resets that.
    pub fn done(&mut self, host: HostId, ok: bool, now_ms: i64) {
        self.in_flight.remove(&host);
        let Some(t) = self.tracks.get_mut(&host) else {
            return;
        };
        if ok {
            t.failures = 0;
        } else {
            t.failures = t.failures.saturating_add(1);
            let wait = DETAIL_EVERY_MS
                .saturating_mul(1i64 << t.failures.min(8))
                .min(DETAIL_BACKOFF_MAX_MS);
            let later = now_ms.saturating_add(wait);
            t.next_at = Some(t.next_at.map_or(later, |n| n.max(later)));
        }
    }

    /// The refresh button: due at once (unless a run is in flight; it is
    /// the fresh one then). Clears the backoff.
    pub fn refresh_now(&mut self, host: HostId) {
        if let Some(t) = self.tracks.get_mut(&host) {
            t.next_at = None;
            t.failures = 0;
        }
    }

    /// A lock: forgets every schedule. Runs in flight still count until
    /// they report back, so none is started twice.
    pub fn clear(&mut self) {
        self.tracks.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_gaps_takes_server_points_only_in_holes() {
        let local = [
            pt(0, Some(1.0)),
            pt(60_000, Some(2.0)),
            pt(600_000, Some(3.0)),
        ];
        let server = [
            pt(30_000, Some(9.0)),  // between two local points
            pt(200_000, Some(9.0)), // in the hole
            pt(300_000, Some(9.0)), // in the hole
            pt(560_000, Some(9.0)), // near the next local point
            pt(900_000, Some(9.0)), // after the local history
        ];
        let at: Vec<i64> = fill_gaps(&local, &server, 75_000)
            .iter()
            .map(|p| p.at_ms)
            .collect();
        assert_eq!(at, [0, 60_000, 200_000, 300_000, 600_000, 900_000]);
        // No local history: all of the server's.
        assert_eq!(fill_gaps(&[], &server, 75_000), server);
        // No server history: the local one as it is.
        assert_eq!(fill_gaps(&local, &[], 75_000), local);
    }

    #[test]
    fn server_points_skip_samples_without_metrics() {
        use opnterm_metrics::{ProbeResult, SampleSource};
        let sample = |at: i64, probe: Option<ProbeResult>| HostSample {
            host: HostId(uuid::Uuid::nil()),
            at_ms: at,
            source: SampleSource::Server,
            status: HostStatus::Up,
            rtt_ms: None,
            probe,
            refused: false,
            issue: None,
        };
        let found = ProbeResult {
            cpu_percent: Some(42.0),
            ..ProbeResult::default()
        };
        let points = server_points(&[
            sample(1, Some(found)),
            sample(2, None),
            sample(3, Some(ProbeResult::default())),
        ]);
        assert_eq!(points.len(), 1);
        assert_eq!((points[0].at_ms, points[0].cpu), (1, Some(42.0)));
    }

    #[test]
    fn server_history_fetches_full_then_new() {
        let mut h = ServerHistory::default();
        let now = 10 * 24 * 3_600_000;
        let hour = Range::Hour.window(now).0;
        // Nothing held: the whole window.
        assert_eq!(h.due(hour, 30_000, now), Some(hour));
        h.start();
        assert_eq!(h.due(hour, 30_000, now), None, "one at a time");
        h.finish(
            hour,
            Some((vec![pt(now - 1_000, None)], Some(now - 500))),
            now,
        );
        // Fresh: nothing; later, only what came after the newest sample.
        assert_eq!(h.due(hour, 30_000, now + 1_000), None);
        assert_eq!(h.due(hour, 30_000, now + 30_000), Some(now - 499));
        h.start();
        h.finish(
            now - 499,
            Some((
                vec![pt(now - 1_000, None), pt(now + 20_000, None)],
                Some(now + 20_000),
            )),
            now + 30_000,
        );
        let at: Vec<i64> = h.points().iter().map(|p| p.at_ms).collect();
        assert_eq!(at, [now - 1_000, now + 20_000], "no duplicate");
        // A longer range: a full fetch at once, which replaces.
        let week = Range::Week.window(now + 31_000).0;
        assert_eq!(h.due(week, 30_000, now + 31_000), Some(week));
        h.start();
        h.finish(week, Some((vec![pt(week, None)], Some(week))), now + 32_000);
        assert_eq!(h.points().len(), 1);
        // A failure waits before the next try; Refresh does not wait.
        assert!(h.due(week, 30_000, now + 70_000).is_some());
        h.start();
        h.finish(week, None, now + 70_000);
        assert_eq!(h.due(week, 30_000, now + 71_000), None);
        assert!(
            h.due(week, 30_000, now + 70_000 + SERVER_RETRY_MS)
                .is_some()
        );
        h.expire();
        assert!(h.due(week, 30_000, now + 71_000).is_some());
        // Not signed in: asked again later.
        let mut h = ServerHistory::default();
        h.unavailable(now);
        assert_eq!(h.due(hour, 30_000, now + 1), None);
        assert_eq!(h.due(hour, 30_000, now + SERVER_RETRY_MS), Some(hour));
    }

    fn pt(at: i64, cpu: Option<f32>) -> HistoryPoint {
        HistoryPoint {
            at_ms: at,
            cpu,
            ..HistoryPoint::default()
        }
    }

    #[test]
    fn buckets_are_means_and_aligned() {
        let r = Range::Live;
        assert_eq!(r.bucket_ms(), 5_000);
        let end = r.end_ms(1_000_002);
        assert_eq!(end % 5_000, 0);
        assert!(end > 1_000_002);
        // The same end for any time in one bucket.
        assert_eq!(r.end_ms(1_000_001), r.end_ms(1_004_999));
        let start = end - r.span_ms();
        let v = bucketize(
            [
                (start, Some(10.0)),
                (start + 1_000, Some(20.0)),
                (start + 5_000, None),
                (start + 10_000, Some(f64::NAN)),
                (end - 1, Some(7.0)),
                (end, Some(99.0)),
                (start - 1, Some(99.0)),
            ],
            end,
            r,
        );
        assert_eq!(v.len(), GRAPH_BUCKETS);
        assert_eq!(v[0], Some(15.0));
        assert_eq!(v[1], None);
        assert_eq!(v[2], None);
        assert_eq!(v[GRAPH_BUCKETS - 1], Some(7.0));
    }

    #[test]
    fn range_sizes() {
        assert_eq!(Range::Hour.bucket_ms(), 30_000);
        assert_eq!(Range::SixHours.bucket_ms(), 180_000);
        assert_eq!(Range::Day.bucket_ms(), 720_000);
        assert_eq!(Range::Week.bucket_ms(), 5_040_000);
        let (from, to) = Range::Hour.window(10_000_000);
        assert_eq!(to - from, Range::Hour.span_ms());
        assert!(to > 10_000_000);
        // Longer ranges are read again less often.
        let r: Vec<i64> = Range::ALL.iter().map(|r| r.reread_after_ms()).collect();
        assert!(r.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(Range::Hour.reread_after_ms(), 30_000);
    }

    #[test]
    fn holes_longer_than_the_bridge_are_gaps() {
        let v = [
            Some(1.0),
            Some(2.0),
            None,
            Some(3.0),
            None,
            None,
            None,
            Some(4.0),
            None,
        ];
        let s = segments(&v, 2);
        assert_eq!(s, vec![vec![(0, 1.0), (1, 2.0), (3, 3.0)], vec![(7, 4.0)]]);
        assert!(segments(&[None, None], 2).is_empty());
        // The Dashboard's 60 s points join in a 1H graph (30 s buckets);
        // the app closed for an hour does not.
        let r = Range::Hour;
        let end = r.end_ms(100 * 3_600_000);
        let start = end - r.span_ms();
        let mut pts: Vec<HistoryPoint> =
            (0..20).map(|i| pt(start + i * 60_000, Some(5.0))).collect();
        pts.extend((50..60).map(|i| pt(start + i * 60_000, Some(9.0))));
        let g = points_graph(&pts, &[cpu_figure], end - 1, r, Scale::Percent);
        assert_eq!(g.max, 100.0);
        assert_eq!(g.series[0].len(), 2);
        assert_eq!(g.series[0][0].len(), 20);
        // Live: 5 s points; a missing one is bridged, a minute is not.
        let lr = Range::Live;
        let end = lr.end_ms(5_000_000);
        let start = end - lr.span_ms();
        let pts: Vec<HistoryPoint> = [0, 1, 3, 4, 20, 21]
            .iter()
            .map(|i| pt(start + i * 5_000, Some(1.0)))
            .collect();
        let g = points_graph(&pts, &[cpu_figure], end - 1, lr, Scale::Percent);
        assert_eq!(g.series[0].len(), 2);
    }

    #[test]
    fn cpu_over_the_interval_between_runs() {
        let c = |total, idle| Some(CpuCounters { total, idle });
        let prev = Some((
            1_000,
            CpuCounters {
                total: 1000,
                idle: 800,
            },
        ));
        // 5 s later: 500 more jiffies, 100 idle: 80 % over the interval,
        // whatever the last second said.
        assert_eq!(
            interval_cpu(prev, 6_000, c(1500, 900), Some(5.0)),
            Some(80.0)
        );
        // First run, stale counters, a reboot, or none: the window.
        assert_eq!(
            interval_cpu(None, 6_000, c(1500, 900), Some(5.0)),
            Some(5.0)
        );
        assert_eq!(
            interval_cpu(
                prev,
                1_000 + CPU_AVERAGE_MAX_MS + 1,
                c(1500, 900),
                Some(5.0)
            ),
            Some(5.0)
        );
        assert_eq!(interval_cpu(prev, 6_000, c(10, 5), Some(5.0)), Some(5.0));
        assert_eq!(interval_cpu(prev, 6_000, None, Some(5.0)), Some(5.0));
        assert_eq!(interval_cpu(prev, 1_000, c(1500, 900), None), None);
    }

    #[test]
    fn rate_axis_rounds_up() {
        assert_eq!(nice_ceiling(0.0), 1024.0);
        assert_eq!(nice_ceiling(f64::NAN), 1024.0);
        assert_eq!(nice_ceiling(1500.0), 2048.0);
        assert_eq!(nice_ceiling(3.0 * 1024.0), 5.0 * 1024.0);
        // Never 1000 of a unit: the next unit.
        assert_eq!(nice_ceiling(600.0 * 1024.0), 1024.0 * 1024.0);
        assert_eq!(nice_ceiling(300.0 * 1024.0), 500.0 * 1024.0);
        assert_eq!(rate_text(0.0), "0 B/s");
        assert_eq!(rate_text(f64::NAN), "0 B/s");
        assert_eq!(rate_text(1536.0), "1.5 KiB/s");
        assert_eq!(rate_text(12.0 * 1024.0 * 1024.0), "12 MiB/s");
        assert_eq!(nice_ceiling(1.5 * 1024.0 * 1024.0), 2.0 * 1024.0 * 1024.0);
        let g = graph(
            vec![vec![(0, Some(3000.0))], vec![(0, Some(100.0))]],
            Range::Live.end_ms(0),
            Range::Live,
            Scale::Rate,
        );
        assert_eq!(g.max, 5.0 * 1024.0);
        assert_eq!(g.series.len(), 2);
        assert!(!g.is_empty());
        assert!(Graph::default().is_empty());
    }

    #[test]
    fn memory_and_rate_figures() {
        let p = HistoryPoint {
            at_ms: 1,
            mem_used_kib: Some(1),
            mem_total_kib: Some(4),
            net_in_bps: Some(10),
            disk_write_bps: Some(3),
            ..HistoryPoint::default()
        };
        assert_eq!(mem_figure(&p), Some(25.0));
        assert_eq!(
            mem_figure(&HistoryPoint {
                mem_total_kib: Some(0),
                ..p
            }),
            None
        );
        assert_eq!(net_in_figure(&p), Some(10.0));
        assert_eq!(net_out_figure(&p), None);
        assert_eq!(disk_write_figure(&p), Some(3.0));
        assert_eq!(disk_read_figure(&p), None);
    }

    fn live(at: i64) -> LivePoint {
        LivePoint {
            point: pt(at, Some(1.0)),
            ifaces: vec![("eth0".into(), Some(100), Some(5))],
            devices: vec![("sda".into(), Some(7), None)],
        }
    }

    #[test]
    fn live_ring_keeps_ten_minutes() {
        let mut r = LiveRing::default();
        for i in 0..200 {
            r.push(live(i * 5_000));
        }
        assert!(r.len() <= LIVE_MAX);
        let h = r.history();
        assert_eq!(h.last().unwrap().at_ms, 199 * 5_000);
        assert!(h.first().unwrap().at_ms >= 199 * 5_000 - LIVE_SPAN_MS);
        // Older or repeated points are ignored.
        let n = r.len();
        r.push(live(10));
        r.push(live(199 * 5_000));
        assert_eq!(r.len(), n);
        // A long pause leaves only the new point.
        r.push(live(199 * 5_000 + LIVE_SPAN_MS + 1));
        assert_eq!(r.len(), 1);
        let now = 199 * 5_000 + LIVE_SPAN_MS + 1;
        let g = r.iface_graph("eth0", now);
        assert_eq!(g.series.len(), 2);
        assert_eq!(g.series[0].len(), 1);
        assert!(r.iface_graph("wlan0", now).is_empty());
        assert_eq!(r.device_graph("sda", now).series[1].len(), 0);
    }

    fn fs(mount: &str, used: u64, total: u64) -> Filesystem {
        Filesystem {
            mount: mount.into(),
            source: "/dev/x".into(),
            fs_type: None,
            total_kib: total,
            used_kib: used,
            avail_kib: total - used,
        }
    }

    #[test]
    fn filesystem_default_is_root_or_fullest() {
        let list = vec![fs("/boot", 90, 100), fs("/", 10, 1000), fs("/srv", 50, 100)];
        assert_eq!(default_filesystem(&list), Some(1));
        let no_root = vec![
            fs("/boot", 50, 100),
            fs("/srv", 900, 1000),
            fs("/x", 90, 100),
        ];
        // Equally full: the bigger.
        assert_eq!(default_filesystem(&no_root), Some(1));
        assert_eq!(default_filesystem(&[]), None);
        assert_eq!(pick_filesystem(&list, Some("/srv")), Some(2));
        // A picked mount that is gone falls back.
        assert_eq!(pick_filesystem(&list, Some("/gone")), Some(1));
        assert_eq!(fs_percent(&list[0]), Some(90.0));
        assert_eq!(fs_percent(&fs("/e", 0, 0)), None);
    }

    #[test]
    fn per_core_layout() {
        assert_eq!(core_columns(8, 300.0), 2);
        assert_eq!(core_columns(1, 900.0), 1);
        assert_eq!(core_columns(64, 2000.0), 4);
        assert_eq!(core_columns(0, 50.0), 1);
        assert_eq!(core_columns(4, f32::NAN), 1);
        assert_eq!(core_layout(5, 2), vec![vec![0, 1, 2], vec![3, 4]]);
        assert_eq!(core_layout(4, 4), vec![vec![0], vec![1], vec![2], vec![3]]);
        assert_eq!(core_layout(2, 4), vec![vec![0], vec![1]]);
        assert!(core_layout(0, 2).is_empty());
        let all: Vec<usize> = core_layout(13, 3).into_iter().flatten().collect();
        assert_eq!(all, (0..13).collect::<Vec<_>>());
    }

    fn login(user: &str, at: Option<i64>) -> Login {
        Login {
            user: user.into(),
            tty: None,
            from: Some("10.0.0.1".into()),
            when: "x".into(),
            at_secs: at,
            still_logged_in: false,
        }
    }

    #[test]
    fn logins_newest_first_and_reasons() {
        let l = vec![
            login("a", Some(5)),
            login("b", Some(9)),
            login("c", Some(5)),
        ];
        let users: Vec<String> = logins_newest_first(&l)
            .into_iter()
            .map(|l| l.user)
            .collect();
        assert_eq!(users, ["b", "a", "c"]);
        // Without times: `last`'s order.
        let l = vec![login("a", None), login("b", Some(9))];
        let users: Vec<String> = logins_newest_first(&l)
            .into_iter()
            .map(|l| l.user)
            .collect();
        assert_eq!(users, ["a", "b"]);
        assert!(
            matches!(logins_view(&Logins::Unreadable), LoginsView::Note(n) if n.contains("Not readable"))
        );
        assert!(
            matches!(logins_view(&Logins::NoCommand), LoginsView::Note(n) if n.contains("Not readable"))
        );
        assert!(matches!(
            logins_view(&Logins::Records(vec![])),
            LoginsView::Note(_)
        ));
        assert!(matches!(logins_view(&Logins::Records(l)), LoginsView::Rows(r) if r.len() == 2));
    }

    #[test]
    fn age_and_size_texts() {
        assert_eq!(update_age_text(-5), "just now");
        assert_eq!(update_age_text(1_000), "just now");
        assert_eq!(update_age_text(12_400), "12 s ago");
        assert_eq!(update_age_text(3 * 60_000), "3 min ago");
        assert_eq!(update_age_text(2 * 3_600_000), "2 h ago");
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(4096), "4.0 KiB");
        assert_eq!(kib_text(8 * 1024 * 1024), "8.0 GiB");
        assert_eq!(kib_text(500 * 1024 * 1024), "500 GiB");
    }

    fn ok_inputs() -> DetailInputs {
        DetailInputs {
            available: true,
            ssh: true,
            metrics: true,
            ..DetailInputs::default()
        }
    }

    #[test]
    fn what_blocks_the_detail() {
        assert_eq!(detail_block(&ok_inputs(), 0), None);
        let b_err = |e| {
            let mut i = ok_inputs();
            i.last_error = Some(e);
            detail_block(&i, 100)
        };
        let b = |f: fn(&mut DetailInputs)| {
            let mut i = ok_inputs();
            f(&mut i);
            detail_block(&i, 100)
        };
        assert_eq!(b(|i| i.available = false), Some(DetailBlock::Unavailable));
        assert_eq!(b(|i| i.ssh = false), Some(DetailBlock::NotSsh));
        assert_eq!(b(|i| i.metrics = false), Some(DetailBlock::MetricsOff));
        assert_eq!(
            b(|i| i.broken_route = true),
            Some(DetailBlock::Issue(MetricsIssue::BrokenRoute))
        );
        // Parked: never signs in again until its connection data changes.
        assert_eq!(b(|i| i.parked = true), Some(DetailBlock::SignInNeeded));
        assert_eq!(
            b(|i| {
                i.parked = true;
                i.status = Some(HostStatus::HostKeyChanged)
            }),
            Some(DetailBlock::HostKeyChanged)
        );
        // A failed run alone never blocks: a sign-in failure parks the host
        // (and a token change unparks it), so it runs again then.
        for e in [
            ProbeError::NeedsSignIn,
            ProbeError::HostKeyChanged,
            ProbeError::TimedOut,
            ProbeError::CommandRefused,
            ProbeError::Unreachable,
        ] {
            assert_eq!(b_err(e), None, "{e:?}");
        }
        assert_eq!(
            b(|i| {
                i.parked = true;
                i.last_error = Some(ProbeError::HostKeyChanged)
            }),
            Some(DetailBlock::HostKeyChanged)
        );
        // A switch: the reason, no runs.
        assert_eq!(
            b(|i| i.issue = Some(MetricsIssue::NoUnixShell)),
            Some(DetailBlock::Issue(MetricsIssue::NoUnixShell))
        );
        // Parked for a while after a refused command: the reason, until then.
        assert_eq!(
            b(|i| {
                i.last_error = Some(ProbeError::CommandRefused);
                i.parked_until = Some(500)
            }),
            Some(DetailBlock::Issue(MetricsIssue::CommandRefused))
        );
        assert_eq!(
            b(|i| {
                i.last_error = Some(ProbeError::CommandRefused);
                i.parked_until = Some(50)
            }),
            None
        );
        // Passing failures do not block (they back off).
        assert_eq!(b(|i| i.last_error = Some(ProbeError::Unreachable)), None);
        assert_eq!(b(|i| i.issue = Some(MetricsIssue::Other)), None);
        assert_eq!(
            b(|i| i.parked_until = Some(500)),
            Some(DetailBlock::ParkedUntil(500))
        );
        // The Dashboard's probe timed out and rests: the page still runs.
        assert_eq!(
            b(|i| {
                i.issue = Some(MetricsIssue::TimedOut);
                i.parked_until = Some(500)
            }),
            None
        );
        assert_eq!(
            b(|i| {
                i.last_error = Some(ProbeError::TimedOut);
                i.parked_until = Some(500)
            }),
            None
        );
        assert_eq!(b(|i| i.parked_until = Some(50)), None);
        for x in [
            DetailBlock::Unavailable,
            DetailBlock::ParkedUntil(1),
            DetailBlock::Issue(MetricsIssue::TimedOut),
        ] {
            assert!(!x.text().is_empty());
        }
    }

    #[test]
    fn runs_never_overlap() {
        let mut s = DetailScheduler::default();
        let h = HostId::new();
        s.set_watched([h]);
        assert_eq!(s.due(0, |_| false), vec![h]);
        assert!(s.in_flight(h));
        // Still running long after it was due again: nothing new.
        assert!(s.due(60_000, |_| false).is_empty());
        s.done(h, true, 60_000);
        assert_eq!(s.due(60_000, |_| false), vec![h]);
        s.done(h, true, 61_000);
        // Not due before 5 s (less the tick's slack) since it started.
        assert!(s.due(64_000, |_| false).is_empty());
        assert_eq!(s.due(64_600, |_| false), vec![h]);
    }

    #[test]
    fn unwatched_and_locked_hosts_stop() {
        let mut s = DetailScheduler::default();
        let (a, b) = (HostId::new(), HostId::new());
        s.set_watched([a, b]);
        assert_eq!(s.due(0, |_| false).len(), 2);
        s.done(a, true, 1_000);
        s.done(b, true, 1_000);
        // The tab of b closed.
        s.set_watched([a]);
        assert!(!s.is_watched(b));
        assert_eq!(s.due(10_000, |_| false), vec![a]);
        // A lock forgets every schedule…
        s.clear();
        assert!(s.due(20_000, |_| false).is_empty());
        // …but a run still in flight counts after the unlock.
        s.set_watched([a]);
        assert!(s.due(20_000, |_| false).is_empty());
        s.done(a, false, 21_000);
        // A failure that reports after the lock still backs off.
        assert!(s.due(21_000, |_| false).is_empty());
        assert_eq!(s.due(31_000, |_| false), vec![a]);
        // Done for a host no longer watched: forgotten, not recreated.
        s.done(b, true, 40_000);
        assert!(!s.is_watched(b));
    }

    #[test]
    fn blocked_hosts_never_run_and_failures_back_off() {
        let mut s = DetailScheduler::default();
        let h = HostId::new();
        s.set_watched([h]);
        // Parked, or a switch: never.
        for t in [0, 5_000, 600_000] {
            assert!(s.due(t, |_| true).is_empty());
        }
        assert!(!s.in_flight(h));
        // Failures wait 10 s, 20 s, 40 s, then 60 s at most.
        let mut now = 1_000_000;
        for wait in [10_000, 20_000, 40_000, 60_000, 60_000] {
            assert_eq!(s.due(now, |_| false), vec![h]);
            s.done(h, false, now);
            assert!(s.due(now + wait - DUE_EARLY_MS - 1, |_| false).is_empty());
            now += wait - DUE_EARLY_MS;
        }
        assert_eq!(s.due(now, |_| false), vec![h]);
        // A success resets it.
        s.done(h, true, now);
        assert_eq!(s.due(now + DETAIL_EVERY_MS, |_| false), vec![h]);
        s.done(h, true, now + DETAIL_EVERY_MS);
        now += 2 * DETAIL_EVERY_MS;
        // The refresh button: due at once.
        s.refresh_now(h);
        assert_eq!(s.due(now, |_| false), vec![h]);
        s.refresh_now(h);
        // In flight: still not started twice.
        assert!(s.due(now, |_| false).is_empty());
    }
}
