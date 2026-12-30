// SPDX-License-Identifier: GPL-3.0-or-later
//! The web client's Dashboard and host Metrics page, from what the
//! server's monitoring serves: `GET /v1/metrics` (each host's
//! latest sample and what needs attention) and `GET /v1/metrics/{host}`
//! (up to 30 days of samples). A browser cannot check hosts itself, so
//! only hosts the server monitors (Collect metrics on) have figures; the others are counted as not checked.
//!
//! Pure: no I/O, no clock (the caller passes the time in milliseconds).

use std::collections::HashMap;

use opnterm_core::ids::HostId;
use opnterm_core::model::{Host, Protocol};
pub use opnterm_metrics::api::{NotChecking, ServerMetrics};
pub use opnterm_metrics::containers::{
    ContainerLine, container_lines, container_text, docker_summary,
};
use opnterm_metrics::{
    Attention, ContainerState, HistoryPoint, HostSample, HostStatus, MetricsIssue,
};
pub use opnterm_metrics::{BAR_COMMAND, BarPoller, DockerState};
use opnterm_proto::hub::NOT_MOVED;

use crate::view::WorkspaceView;

/// A sample older than this is shown as last known: the server checks
/// every minute, so it has stopped checking the host (or is behind).
pub const STALE_AFTER_MS: i64 = 5 * 60_000;

/// What a row's status column says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    Online,
    Down,
    SignIn,
    HostKeyChanged,
    /// Answers, but gives no metrics (a switch, a refused command).
    StatusOnly,
    Unknown,
}

impl Badge {
    pub fn text(self) -> &'static str {
        match self {
            Badge::Online => "Online",
            Badge::Down => "Down",
            Badge::SignIn => "Sign in needed",
            Badge::HostKeyChanged => "Host key changed",
            Badge::StatusOnly => "Status only",
            Badge::Unknown => "Unknown",
        }
    }

    /// The CSS class of its colour: ok, warn or err.
    pub fn tone(self) -> &'static str {
        match self {
            Badge::Online => "ok",
            Badge::Down | Badge::HostKeyChanged => "err",
            Badge::SignIn | Badge::StatusOnly | Badge::Unknown => "warn",
        }
    }

    fn of(s: &HostSample) -> Badge {
        match s.status {
            HostStatus::Up if s.metrics_issue().is_some() => Badge::StatusOnly,
            HostStatus::Up => Badge::Online,
            HostStatus::Down => Badge::Down,
            HostStatus::NeedsSignIn => Badge::SignIn,
            HostStatus::HostKeyChanged => Badge::HostKeyChanged,
            HostStatus::NotSupported => Badge::StatusOnly,
            HostStatus::Unknown => Badge::Unknown,
        }
    }

    /// Sort rank: down first, then what needs attention, then the rest.
    fn rank(self, attention: bool) -> u8 {
        match self {
            Badge::Down => 0,
            Badge::HostKeyChanged => 1,
            _ if attention => 2,
            Badge::SignIn => 3,
            Badge::Unknown => 4,
            Badge::StatusOnly => 5,
            Badge::Online => 6,
        }
    }
}

/// One host of the Dashboard.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub host: HostId,
    pub name: String,
    pub address: String,
    pub badge: Badge,
    pub cpu: Option<f32>,
    /// Memory in percent, floored.
    pub mem: Option<u8>,
    /// All filesystems together, in percent.
    pub disk: Option<u8>,
    /// The fullest mount and its percent.
    pub fullest: Option<(String, u8)>,
    /// Healthy and total containers.
    pub docker: Option<(usize, usize)>,
    pub uptime_secs: Option<u64>,
    pub load: Option<[f32; 3]>,
    pub os: Option<String>,
    /// When the shown sample was taken.
    pub at_ms: i64,
    /// Older than [`STALE_AFTER_MS`].
    pub stale: bool,
    pub attention: Vec<String>,
    /// The same reasons as [`Attention`]s, in the same order.
    pub kinds: Vec<Attention>,
    /// Since when it has needed attention.
    pub alert_since_ms: Option<i64>,
    /// Why there are no metrics although the host answers.
    pub issue: Option<&'static str>,
    /// The latest sample, for the host's Metrics page.
    pub sample: HostSample,
}

/// The Dashboard of one workspace.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dashboard {
    /// The hosts the server checks, down and needing attention first.
    pub rows: Vec<Row>,
    /// Rows whose host answers.
    pub online: usize,
    /// Rows that need attention.
    pub attention: usize,
    /// Hosts of the workspace the server does not check.
    pub not_checked: usize,
    /// Those hosts with their names and why each is not checked, by name
    /// (to set them up from the Dashboard).
    pub unchecked: Vec<(HostId, String, Unchecked)>,
    /// The newest sample shown.
    pub last_ms: Option<i64>,
}

fn percent(used: u64, total: u64) -> Option<u8> {
    (total > 0).then(|| (used as u128 * 100 / total as u128).min(100) as u8)
}

/// The Dashboard of `ws` from the server's metrics, at `now_ms`; only
/// rows whose name or address contains `filter` (any case).
pub fn dashboard(ws: &WorkspaceView, m: &ServerMetrics, filter: &str, now_ms: i64) -> Dashboard {
    let by_host: HashMap<HostId, _> = m.hosts.iter().map(|h| (h.latest.host, h)).collect();
    let needle = filter.trim().to_lowercase();
    let mut d = Dashboard::default();
    for h in &ws.hosts {
        let Some(hm) = by_host.get(&h.id) else {
            d.not_checked += 1;
            d.unchecked
                .push((h.id, h.name.clone(), why_unchecked(ws, m, h)));
            continue;
        };
        let address = match h.port {
            Some(p) if Some(p) != h.protocol.default_port() => format!("{}:{p}", h.address),
            _ => h.address.clone(),
        };
        if !needle.is_empty()
            && !h.name.to_lowercase().contains(&needle)
            && !address.to_lowercase().contains(&needle)
        {
            continue;
        }
        // The host's own scope (#127): metrics off, ignored mounts.
        let mon =
            opnterm_core::inherit::monitor_scope(h, &ws.folders, &ws.workspace_ref().defaults);
        let scope = opnterm_metrics::AlertScope {
            probe: crate::connect::settings(ws, h).metrics.value,
            ignore_mounts: &mon.ignore_mounts,
            containers: mon.containers,
            jobs: mon.job_alerts,
            main_mount: mon.main_mount.as_deref(),
        };
        let row = row(h.id, h.name.clone(), address, hm, &scope, now_ms);
        if row.badge != Badge::Down && row.badge != Badge::Unknown {
            d.online += 1;
        }
        if !row.attention.is_empty() {
            d.attention += 1;
        }
        d.last_ms = d.last_ms.max(Some(row.at_ms));
        d.rows.push(row);
    }
    d.rows.sort_by(|a, b| {
        a.badge
            .rank(!a.attention.is_empty())
            .cmp(&b.badge.rank(!b.attention.is_empty()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    d.unchecked.sort_by_key(|(_, name, _)| name.to_lowercase());
    d
}

fn row(
    host: HostId,
    name: String,
    address: String,
    hm: &opnterm_metrics::api::HostMetrics,
    scope: &opnterm_metrics::AlertScope,
    now_ms: i64,
) -> Row {
    let s = &hm.latest;
    let p = s.probe.as_ref();
    let mem = p
        .and_then(|p| p.mem)
        .and_then(|m| percent(m.used_kib, m.total_kib));
    let disk = p.and_then(|p| {
        let (used, total) = p.disks.iter().fold((0u64, 0u64), |(u, t), d| {
            (u.saturating_add(d.used_kib), t.saturating_add(d.total_kib))
        });
        percent(used, total)
    });
    // The host's main disk when set (and reported), else the fullest that is
    // not ignored (a read-only /rom is not the fullest disk).
    let fullest = p.and_then(|p| {
        opnterm_metrics::ring_disk_in(&p.disks, &p.watched, scope.ignore_mounts, scope.main_mount)
    });
    let docker = p.and_then(|p| match &p.docker {
        opnterm_metrics::DockerState::Containers(cs) if !cs.is_empty() => Some((
            cs.iter()
                .filter(|c| matches!(c.state, ContainerState::Running | ContainerState::Healthy))
                .count(),
            cs.len(),
        )),
        _ => None,
    });
    let kinds = hm.attention_in_scope(scope);
    let attention = kinds
        .iter()
        .map(|a| attention_text(a, p.and_then(|p| p.cpu_percent), mem))
        .collect();
    Row {
        host,
        name,
        address,
        badge: Badge::of(s),
        cpu: p.and_then(|p| p.cpu_percent),
        mem,
        disk,
        fullest,
        docker,
        uptime_secs: p.and_then(|p| p.uptime_secs),
        load: p.and_then(|p| p.load),
        os: p.and_then(|p| p.os.clone()),
        at_ms: s.at_ms,
        stale: now_ms - s.at_ms > STALE_AFTER_MS,
        attention,
        kinds,
        alert_since_ms: hm.alert_since_ms,
        issue: s.metrics_issue().map(issue_text),
        sample: s.clone(),
    }
}

/// One reason to look, in plain words (as the apps' Dashboard says it).
pub fn attention_text(a: &Attention, cpu: Option<f32>, mem: Option<u8>) -> String {
    match a {
        Attention::Down => "Down".into(),
        Attention::CpuHigh => format!("CPU {:.0} % for 5 min", cpu.map_or(90.0, f32::floor)),
        Attention::MemHigh => match mem {
            Some(p) => format!("Memory {p} %"),
            None => "Memory high".into(),
        },
        Attention::DiskHigh { mount, percent, .. } => format!("Disk {mount} {percent} %"),
        Attention::Container { name, state } => {
            let what = match state {
                ContainerState::Unhealthy => "unhealthy".to_string(),
                ContainerState::Restarting => "restarting".to_string(),
                ContainerState::Exited(code) => format!("exited ({code})"),
                _ => "not running".to_string(),
            };
            format!("Container {name} {what}")
        }
        Attention::Job { name, exit } => match exit {
            Some(code) => format!("Job {name} failed (exit {code})"),
            None => format!("Job {name} failed"),
        },
        Attention::NeedsSignIn => "Sign in needed".into(),
        Attention::HostKeyChanged => "Host key changed".into(),
    }
}

/// Why a host gives no metrics, in plain words.
pub fn issue_text(issue: MetricsIssue) -> &'static str {
    match issue {
        MetricsIssue::NoUnixShell => {
            "Status only: this device's SSH opens a command-line interface, not a Unix shell (common on switches and routers)."
        }
        MetricsIssue::NotLinux => {
            "Status only: metrics are only read from Linux hosts for now, and this host is not Linux."
        }
        MetricsIssue::CommandRefused => {
            "Status only: the device refused to run a command over SSH."
        }
        MetricsIssue::TimedOut => {
            "Status only: signing in worked, but the metrics command did not finish in time."
        }
        MetricsIssue::NoCommonAlgorithm => {
            "Status only: no SSH algorithm in common with this device (legacy SSH support may help)."
        }
        MetricsIssue::ProxyCommand => "No metrics: the proxy command cannot be used.",
        MetricsIssue::BrokenRoute => "No metrics: the jump hosts cannot be worked out.",
        MetricsIssue::Other => "Status only: the metrics check failed.",
    }
}

/// What the page says when the server has no figures for a host that is
/// not set up for monitoring.
pub const NOT_CHECKED_TEXT: &str = "The server does not check this host. Edit the host (or its \
    folder), set Collect metrics to On, and its status and metrics show here.";

/// Why the server has no figures for a host (#73, #79).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unchecked {
    /// Collect metrics is off for the host.
    Settings,
    /// The server checks SSH and Telnet hosts only.
    Protocol,
    /// Set up, but the server checks none of this account's hosts.
    Server(NotChecking),
    /// An admin turned monitoring off on this server (#83).
    MonitoringOff,
    /// No login is saved for it, so nothing can sign in with nobody there.
    NoLogin,
    /// Someone else's host (#131), with its checks off.
    Theirs,
    /// The server can't connect to it by itself (its network rules, a
    /// login it can't use): a sentence without its full stop.
    Refused(String),
    /// The first check is due.
    FirstCheck,
}

impl Unchecked {
    /// The reason, for the Dashboard and the host's Metrics page.
    pub fn text(&self) -> String {
        match self {
            Unchecked::Settings => NOT_CHECKED_TEXT.into(),
            Unchecked::Protocol => "The server checks SSH and Telnet hosts only.".into(),
            Unchecked::Server(NotChecking::NoSessionsKey) => "The server has no sessions key, so \
                it can't check hosts. Run \"opnterm-server upgrade\" on its host to make one."
                .into(),
            // Only an older server says these.
            Unchecked::Server(NotChecking::SessionsOff | NotChecking::NotAllowed)
            | Unchecked::MonitoringOff => "Host checks are switched off on this older server. \
                Update it to have your hosts checked."
                .into(),
            Unchecked::Server(NotChecking::NotMoved) => {
                format!("The server does not check hosts yet. {NOT_MOVED}")
            }
            Unchecked::NoLogin => "No login is saved for this host, so the server can't check it. \
                Save one here, or open a terminal and save it when it asks."
                .into(),
            Unchecked::Theirs => "Who shared this host has its checks turned off.".into(),
            Unchecked::Refused(why) => {
                let mut c = why.chars();
                let first: String = c.next().into_iter().flat_map(char::to_uppercase).collect();
                format!("The server can't check this host. {first}{}.", c.as_str())
            }
            Unchecked::FirstCheck => {
                "Waiting for the server's first check (within a minute).".into()
            }
        }
    }
}

/// Why the server has no figures for `host`, from what it says in `m`.
pub fn why_unchecked(ws: &WorkspaceView, m: &ServerMetrics, host: &Host) -> Unchecked {
    // The server knows its login and network rules, not this page.
    let theirs = opnterm_core::hub_target::server_only(host.workspace);
    if !crate::connect::wants_monitoring(ws, host) {
        if theirs {
            return Unchecked::Theirs;
        }
        return Unchecked::Settings;
    }
    if !matches!(host.protocol, Protocol::Ssh | Protocol::Telnet) {
        return Unchecked::Protocol;
    }
    if let Some(n) = m.not_checking {
        return Unchecked::Server(n);
    }
    if m.monitoring_off {
        return Unchecked::MonitoringOff;
    }
    if theirs {
        return Unchecked::FirstCheck;
    }
    // Known here already, without waiting for the server to try.
    if crate::connect::no_login(ws, host) {
        return Unchecked::NoLogin;
    }
    if let Some(why) = crate::connect::cannot_run(ws, host) {
        return Unchecked::Refused(why);
    }
    // A host the server doesn't list yet was only just turned on.
    match m.waiting.iter().find(|w| w.host == host.id) {
        Some(w) => match &w.refused {
            Some(why) => Unchecked::Refused(why.clone()),
            None => Unchecked::FirstCheck,
        },
        None => Unchecked::FirstCheck,
    }
}

/// "just now", "3 min ago", "2 h ago", "yesterday", "5 days ago".
pub fn age_text(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        86_400..172_800 => "yesterday".into(),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// "3 d 4 h", "5 h 12 min", "12 min".
pub fn uptime_text(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}

/// KiB as GiB (or TiB from 1024 GiB), one decimal.
pub fn size_text(kib: u64) -> String {
    let gib = kib as f64 / (1024.0 * 1024.0);
    if gib >= 1024.0 {
        format!("{:.1} TiB", gib / 1024.0)
    } else {
        format!("{gib:.1} GiB")
    }
}

/// "42 %", or "—" when unknown.
pub fn percent_text(p: Option<f64>) -> String {
    p.map_or_else(|| "\u{2014}".into(), |p| format!("{:.0} %", p.floor()))
}

// --- History ----------------------------------------------------------------

/// Buckets in every graph.
pub const BUCKETS: usize = 120;

/// A graph's time range (the server keeps 30 days).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Span {
    #[default]
    Hour,
    SixHours,
    Day,
    Week,
    Month,
}

impl Span {
    pub const ALL: [Span; 5] = [
        Span::Hour,
        Span::SixHours,
        Span::Day,
        Span::Week,
        Span::Month,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Span::Hour => "1H",
            Span::SixHours => "6H",
            Span::Day => "24H",
            Span::Week => "7D",
            Span::Month => "30D",
        }
    }

    pub fn span_ms(self) -> i64 {
        const H: i64 = 3_600_000;
        match self {
            Span::Hour => H,
            Span::SixHours => 6 * H,
            Span::Day => 24 * H,
            Span::Week => 7 * 24 * H,
            Span::Month => 30 * 24 * H,
        }
    }

    pub fn bucket_ms(self) -> i64 {
        self.span_ms() / BUCKETS as i64
    }

    /// Where its last bucket ends at `now_ms` (the next bucket boundary),
    /// so buckets do not shift between refreshes.
    pub fn end_ms(self, now_ms: i64) -> i64 {
        let b = self.bucket_ms();
        now_ms.div_euclid(b).saturating_add(1).saturating_mul(b)
    }

    pub fn start_ms(self, now_ms: i64) -> i64 {
        self.end_ms(now_ms).saturating_sub(self.span_ms())
    }

    /// The longest hole still drawn as a line, in buckets: the server
    /// checks every minute for a day, then keeps one sample per 15 min.
    pub fn bridge_buckets(self) -> usize {
        let bridge = match self {
            Span::Hour | Span::SixHours | Span::Day => 150_000,
            Span::Week | Span::Month => 40 * 60_000,
        }
        .max(2 * self.bucket_ms());
        (bridge / self.bucket_ms()) as usize
    }
}

/// A figure of the graphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Figure {
    Cpu,
    Mem,
    Disk,
}

impl Figure {
    /// The figure of `p` in percent.
    pub fn of(self, p: &HistoryPoint) -> Option<f64> {
        let pct = |u: Option<u64>, t: Option<u64>| {
            let (u, t) = (u?, t?);
            (t > 0).then(|| (u as f64 / t as f64 * 100.0).clamp(0.0, 100.0))
        };
        match self {
            Figure::Cpu => p.cpu.map(f64::from).filter(|c| c.is_finite()),
            Figure::Mem => pct(p.mem_used_kib, p.mem_total_kib),
            Figure::Disk => pct(p.disk_used_kib, p.disk_total_kib),
        }
    }
}

/// The history points of the server's samples whose probe found metrics.
pub fn points(samples: &[HostSample]) -> Vec<HistoryPoint> {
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

/// The mean of `figure` per bucket of `span` at `now_ms`.
pub fn buckets(
    points: &[HistoryPoint],
    figure: Figure,
    span: Span,
    now_ms: i64,
) -> Vec<Option<f64>> {
    let (start, b) = (span.start_ms(now_ms), span.bucket_ms());
    let mut sums = vec![(0f64, 0u32); BUCKETS];
    for p in points {
        if p.at_ms < start {
            continue;
        }
        let i = ((p.at_ms - start) / b) as usize;
        if let (Some(slot), Some(v)) = (sums.get_mut(i), figure.of(p)) {
            slot.0 += v;
            slot.1 += 1;
        }
    }
    sums.into_iter()
        .map(|(s, n)| (n > 0).then_some(s / n as f64))
        .collect()
}

/// The lines of a graph `width` × `height` (0 % at the bottom, 100 % at
/// the top) as SVG `points` lists: one per run of buckets with values,
/// joined across holes of at most `bridge` buckets.
pub fn lines(values: &[Option<f64>], bridge: usize, width: f64, height: f64) -> Vec<String> {
    let n = values.len().max(2) - 1;
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut last: Option<usize> = None;
    for (i, v) in values.iter().enumerate() {
        let Some(v) = v else { continue };
        if last.is_some_and(|l| i - l > bridge) && !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        let x = i as f64 / n as f64 * width;
        let y = height - v.clamp(0.0, 100.0) / 100.0 * height;
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(&format!("{x:.1},{y:.1}"));
        last = Some(i);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

// --- The Dashboard's views (page 2 of the layout redesign) -----------------
//
// The same choices and words as the apps' Dashboard (`opnterm_state::
// dashboard`, which a browser cannot link): Blocks, List and Attention
// first, the View menu's sorts, the cards' rings and status text, the
// summary line.

/// How the Dashboard shows its hosts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DashView {
    /// Host cards with CPU, MEM and DISK rings.
    #[default]
    Blocks,
    /// The table.
    List,
    /// What needs attention as large cards, the rest as compact tiles.
    Attention,
}

impl DashView {
    pub const ALL: [DashView; 3] = [DashView::Blocks, DashView::List, DashView::Attention];

    pub fn label(self) -> &'static str {
        match self {
            DashView::Blocks => "Blocks",
            DashView::List => "List",
            DashView::Attention => "Attention first",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            DashView::Blocks => "blocks",
            DashView::List => "list",
            DashView::Attention => "attention",
        }
    }

    /// Reads a stored choice, including the old "cards" and "table" of the
    /// Cards / Table switch; anything else is Blocks.
    pub fn from_key(s: &str) -> Self {
        match s {
            "list" | "table" => DashView::List,
            "attention" => DashView::Attention,
            _ => DashView::Blocks,
        }
    }
}

/// How the Dashboard orders the hosts of a group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DashSort {
    /// Down hosts first, then those needing attention, then the rest, each
    /// by name.
    #[default]
    Status,
    Name,
    /// Highest first; hosts without a figure last.
    Cpu,
    Memory,
    /// All the host's filesystems together.
    Disk,
    /// The fullest filesystem.
    Fullest,
}

impl DashSort {
    pub const ALL: [DashSort; 6] = [
        DashSort::Status,
        DashSort::Name,
        DashSort::Cpu,
        DashSort::Memory,
        DashSort::Disk,
        DashSort::Fullest,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DashSort::Status => "Status",
            DashSort::Name => "Name",
            DashSort::Cpu => "CPU",
            DashSort::Memory => "Memory",
            DashSort::Disk => "Disk",
            DashSort::Fullest => "Fullest disk",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            DashSort::Status => "status",
            DashSort::Name => "name",
            DashSort::Cpu => "cpu",
            DashSort::Memory => "memory",
            DashSort::Disk => "disk",
            DashSort::Fullest => "fullest",
        }
    }

    pub fn from_key(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == s)
            .unwrap_or_default()
    }
}

/// Orders `rows` (ties keep their order, which is by status, then name).
pub fn sort_rows(rows: &mut [Row], sort: DashSort) {
    fn desc<T: PartialOrd>(a: Option<T>, b: Option<T>) -> std::cmp::Ordering {
        use std::cmp::Ordering::*;
        match (a, b) {
            (Some(a), Some(b)) => b.partial_cmp(&a).unwrap_or(Equal),
            (Some(_), None) => Less,
            (None, Some(_)) => Greater,
            (None, None) => Equal,
        }
    }
    match sort {
        DashSort::Status => rows.sort_by(|a, b| {
            a.badge
                .rank(!a.attention.is_empty())
                .cmp(&b.badge.rank(!b.attention.is_empty()))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
        DashSort::Name => rows.sort_by_key(|r| r.name.to_lowercase()),
        DashSort::Cpu => rows.sort_by(|a, b| desc(a.cpu, b.cpu)),
        DashSort::Memory => rows.sort_by(|a, b| desc(a.mem, b.mem)),
        DashSort::Disk => rows.sort_by(|a, b| desc(a.disk, b.disk)),
        DashSort::Fullest => rows.sort_by(|a, b| {
            desc(
                a.fullest.as_ref().map(|f| f.1),
                b.fullest.as_ref().map(|f| f.1),
            )
        }),
    }
}

/// The colour of a ring or tile bar: `accent` below 90 %, `warn` from 90 %
/// and `err` from 95 %, as the apps draw them.
pub fn ring_tone(pct: Option<u8>) -> &'static str {
    match pct {
        Some(p) if p >= 95 => "err",
        Some(p) if p >= 90 => "warn",
        _ => "accent",
    }
}

/// A card's three rings: label and whole percent (`None` while there is no
/// figure; the ring is then empty and says "\u{2014}"). The disk ring is the
/// fullest filesystem.
pub fn rings(r: &Row) -> [(&'static str, Option<u8>); 3] {
    [
        ("CPU", r.cpu.map(|c| c.floor().clamp(0.0, 100.0) as u8)),
        ("MEM", r.mem),
        ("DISK", r.fullest.as_ref().map(|f| f.1)),
    ]
}

fn severity(a: &Attention) -> u8 {
    match a {
        Attention::Down => 0,
        Attention::HostKeyChanged => 1,
        Attention::DiskHigh { critical: true, .. } => 2,
        Attention::Container { .. } | Attention::Job { .. } => 3,
        Attention::DiskHigh { .. } => 4,
        Attention::MemHigh => 5,
        Attention::CpuHigh => 6,
        Attention::NeedsSignIn => 7,
    }
}

/// The index of the worst of `r`'s reasons to look.
fn worst(r: &Row) -> Option<usize> {
    r.kinds
        .iter()
        .enumerate()
        .min_by_key(|(_, a)| severity(a))
        .map(|(i, _)| i)
}

/// Whether a reason is critical (a down host, a changed host key, a full
/// disk): its card's edge is red rather than amber.
pub fn critical(a: &Attention) -> bool {
    matches!(
        a,
        Attention::Down | Attention::HostKeyChanged | Attention::DiskHigh { critical: true, .. }
    )
}

/// Whether a host's card has a red edge (down, or a critical reason).
pub fn is_critical(r: &Row) -> bool {
    r.badge == Badge::Down || r.kinds.iter().any(critical)
}

/// The word on a card's status pill: "Not answering" for a down host, its
/// worst reason in a few words, else "Up" or the badge's text.
pub fn status_text(r: &Row) -> String {
    if r.badge == Badge::Down || r.kinds.contains(&Attention::Down) {
        return "Not answering".into();
    }
    if let Some(a) = worst(r).map(|i| &r.kinds[i]) {
        return match a {
            Attention::Down => "Not answering",
            Attention::CpuHigh => "CPU high",
            Attention::MemHigh => "Memory high",
            Attention::DiskHigh { critical: true, .. } => "Disk full",
            Attention::DiskHigh { .. } => "Disk high",
            Attention::Container { .. } => "Container down",
            Attention::Job { .. } => "Job failed",
            Attention::NeedsSignIn => "Sign in needed",
            Attention::HostKeyChanged => "Host key changed",
        }
        .into();
    }
    match r.badge {
        Badge::Online | Badge::StatusOnly => "Up".into(),
        b => b.text().into(),
    }
}

/// "Docker 14": the containers running.
pub fn docker_text(r: &Row) -> Option<String> {
    r.docker.map(|(up, _)| format!("Docker {up}"))
}

/// "12d", "5h" or "40m": a card's uptime.
pub fn short_uptime(secs: u64) -> String {
    match secs {
        86_400.. => format!("{}d", secs / 86_400),
        3600.. => format!("{}h", secs / 3600),
        _ => format!("{}m", secs / 60),
    }
}

/// The big figure and its words for a host in the top section of Attention
/// first, and how many reasons it has: "93 %" and "Disk /volume1"; a down
/// host says so.
pub fn reason_parts(r: &Row) -> (String, String, usize) {
    let n = r.kinds.len();
    if r.badge == Badge::Down && n == 0 {
        return ("Not answering".into(), String::new(), 1);
    }
    let Some(i) = worst(r) else {
        return (String::new(), String::new(), 0);
    };
    let pct = |v: Option<String>| v.map_or_else(|| "\u{2014}".to_string(), |v| format!("{v} %"));
    let (big, small) = match &r.kinds[i] {
        Attention::Down => ("Not answering".to_string(), String::new()),
        Attention::DiskHigh { mount, percent, .. } => {
            (format!("{percent} %"), format!("Disk {mount}"))
        }
        Attention::MemHigh => (pct(r.mem.map(|m| m.to_string())), "Memory".into()),
        Attention::CpuHigh => (
            pct(r.cpu.map(|c| format!("{:.0}", c.floor()))),
            "CPU".into(),
        ),
        Attention::Container { .. } => ("Docker".to_string(), r.attention[i].clone()),
        Attention::Job { .. } => ("Job failed".to_string(), r.attention[i].clone()),
        Attention::NeedsSignIn => ("Sign in needed".to_string(), String::new()),
        Attention::HostKeyChanged => ("Host key changed".to_string(), String::new()),
    };
    (big, small, n)
}

/// The line under the Dashboard's title: "14 / 16 hosts online \u{b7} 2 need
/// attention \u{b7} 12 s since last update" (`since_ms`: how long ago the
/// newest figures were taken).
pub fn summary_line(
    online: usize,
    total: usize,
    attention: usize,
    since_ms: Option<i64>,
) -> String {
    let verb = if attention == 1 { "needs" } else { "need" };
    let mut out = format!("{online} / {total} hosts online \u{b7} {attention} {verb} attention");
    if let Some(ms) = since_ms {
        let secs = ms.max(0) / 1000;
        let ago = match secs {
            0..60 => format!("{secs} s"),
            60..3600 => format!("{} min", secs / 60),
            _ => format!("{} h", secs / 3600),
        };
        out.push_str(&format!(" \u{b7} {ago} since last update"));
    }
    out
}

/// "4 hosts need attention".
pub fn attention_title(n: usize) -> String {
    match n {
        0 => "No host needs attention".into(),
        1 => "1 host needs attention".into(),
        n => format!("{n} hosts need attention"),
    }
}

/// Attention first: the hosts that need attention from every group (worst
/// first), and the groups without them (a group left empty is dropped).
/// Hosts the server does not check stay in their groups.
pub fn attention_first(groups: Vec<DashGroup>) -> (Vec<Row>, Vec<DashGroup>) {
    let mut urgent = Vec::new();
    let mut rest = Vec::new();
    for mut g in groups {
        let (hot, calm): (Vec<Row>, Vec<Row>) =
            g.rows.drain(..).partition(|r| !r.attention.is_empty());
        urgent.extend(hot);
        g.rows = calm;
        if !g.rows.is_empty() || !g.unchecked.is_empty() {
            rest.push(g);
        }
    }
    sort_rows(&mut urgent, DashSort::Status);
    (urgent, rest)
}

// --- The Metrics page (#84) ------------------------------------------------

/// The colour of a percentage: `err` from [`opnterm_metrics::attention::HIGH_PERCENT`]
/// (where the Dashboard says it needs attention), `warn` from 75 %.
pub fn percent_tone(pct: Option<u8>) -> &'static str {
    match pct {
        Some(p) if p >= opnterm_metrics::attention::HIGH_PERCENT => "err",
        Some(p) if p >= 75 => "warn",
        _ => "ok",
    }
}

/// One filesystem on the Metrics page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskLine {
    pub mount: String,
    pub used_kib: u64,
    pub total_kib: u64,
    pub percent: Option<u8>,
    /// A small system mount (`/boot`, `/boot/efi`): shown after the others,
    /// dimmer.
    pub system: bool,
}

/// `/boot`, anything under it, and `/efi`.
fn system_mount(mount: &str) -> bool {
    mount == "/boot" || mount.starts_with("/boot/") || mount == "/efi"
}

/// The probe's filesystems, fullest first, system mounts last.
pub fn disk_lines(disks: &[opnterm_metrics::Disk]) -> Vec<DiskLine> {
    let mut out: Vec<DiskLine> = disks
        .iter()
        .map(|d| DiskLine {
            mount: d.mount.clone(),
            used_kib: d.used_kib,
            total_kib: d.total_kib,
            percent: percent(d.used_kib, d.total_kib),
            system: system_mount(&d.mount),
        })
        .collect();
    out.sort_by(|a, b| {
        a.system
            .cmp(&b.system)
            .then_with(|| b.percent.cmp(&a.percent))
            .then_with(|| a.mount.cmp(&b.mount))
    });
    out
}

/// "0.52 · 0.58 · 0.59", with the cores when known: "… on 8 cores".
pub fn load_text(load: [f32; 3], cores: Option<u32>) -> String {
    let [a, b, c] = load;
    let figures = format!("{a:.2} \u{b7} {b:.2} \u{b7} {c:.2}");
    match cores {
        Some(1) => format!("{figures} on 1 core"),
        Some(n) => format!("{figures} on {n} cores"),
        None => figures,
    }
}

/// "Ubuntu 24.04.1 LTS · Linux 6.8.0-49-generic", or whichever is known.
pub fn system_text(os_name: Option<&str>, kernel: Option<&str>) -> Option<String> {
    match (os_name, kernel) {
        (Some(n), Some(k)) => Some(format!("{n} \u{b7} {k}")),
        (Some(x), None) | (None, Some(x)) => Some(x.to_string()),
        (None, None) => None,
    }
}

/// Where bucket `i` of a graph of `span` at `now_ms` starts.
pub fn bucket_start_ms(span: Span, now_ms: i64, i: usize) -> i64 {
    span.start_ms(now_ms) + span.bucket_ms() * i as i64
}

/// A graph's time under the pointer, in the browser's time zone
/// (`offset_minutes` east of UTC): "14:05", or "Mar 3, 14:05" for ranges
/// longer than a day.
pub fn time_text(at_ms: i64, offset_minutes: i32, span: Span) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let local = at_ms.div_euclid(1000) + i64::from(offset_minutes) * 60;
    let (days, secs) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let clock = format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60);
    if matches!(span, Span::Hour | Span::SixHours | Span::Day) {
        return clock;
    }
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{} {day}, {clock}", MONTHS[(month - 1) as usize])
}

/// One host's samples for its Metrics page, in memory only: fetched in
/// full for the range shown, then only what is new.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// Covered from this time.
    from: Option<i64>,
    points: Vec<HistoryPoint>,
    /// The newest sample's time: the next fetch asks for what came after.
    last_ms: Option<i64>,
}

impl History {
    pub fn points(&self) -> &[HistoryPoint] {
        &self.points
    }

    /// The `since` to fetch for a graph from `from_ms`: all of it when
    /// that is before what is held, else what is new.
    pub fn since(&self, from_ms: i64) -> i64 {
        match (self.from, self.last_ms) {
            (Some(f), Some(l)) if f <= from_ms => l.saturating_add(1),
            (Some(f), None) if f <= from_ms => f,
            _ => from_ms,
        }
    }

    /// Takes the samples of a fetch from `since`: they replace what is
    /// held when it starts before it, else are added.
    pub fn add(&mut self, since: i64, samples: &[HostSample]) {
        let last = samples.iter().map(|s| s.at_ms).max();
        let new = points(samples);
        if self.from.is_none_or(|f| since < f) {
            self.from = Some(since);
            self.points = new;
            self.last_ms = last;
        } else {
            let newest = self.points.last().map_or(i64::MIN, |p| p.at_ms);
            self.points
                .extend(new.into_iter().filter(|p| p.at_ms > newest));
            self.last_ms = self.last_ms.max(last);
        }
    }
}

/// One group of the web Dashboard (#100): a folder's hosts, or the hosts
/// at the top of the workspace.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DashGroup {
    /// `f:<folder id>`, or `w:<workspace id>` for hosts in no folder, as on
    /// the desktop.
    pub key: String,
    /// "Servers / Web", or the workspace's name.
    pub title: String,
    pub total: usize,
    pub online: usize,
    pub down: usize,
    pub attention: usize,
    pub rows: Vec<Row>,
    pub unchecked: Vec<(HostId, String, Unchecked)>,
}

impl DashGroup {
    /// The header's counts; `true` marks a problem (shown red): "3/5
    /// online", "1 down", "2 need attention".
    pub fn counts(&self) -> Vec<(String, bool)> {
        let mut out = vec![(format!("{}/{} online", self.online, self.total), false)];
        if self.down > 0 {
            out.push((format!("{} down", self.down), true));
        }
        if self.attention > 0 {
            let verb = if self.attention == 1 { "needs" } else { "need" };
            out.push((format!("{} {verb} attention", self.attention), true));
        }
        out
    }
}

/// The Dashboard's rows by folder, in the sidebar's order: the hosts in no
/// folder first, then each folder. Groups with nothing to show are left
/// out; rows keep their order.
pub fn group_by_folder(ws: &WorkspaceView, d: Dashboard) -> Vec<DashGroup> {
    let top = format!("w:{}", ws.id().0);
    let mut groups = vec![DashGroup {
        key: top.clone(),
        title: ws.name().to_string(),
        ..DashGroup::default()
    }];
    let mut index: HashMap<String, usize> = HashMap::new();
    index.insert(top.clone(), 0);
    for (id, path) in crate::editing::folder_paths(ws, None) {
        let key = format!("f:{}", id.0);
        index.insert(key.clone(), groups.len());
        groups.push(DashGroup {
            key,
            title: path,
            ..DashGroup::default()
        });
    }
    let group_of = |host: HostId| -> usize {
        ws.host(host)
            .and_then(|h| h.folder)
            .and_then(|f| index.get(&format!("f:{}", f.0)).copied())
            .unwrap_or(0)
    };
    for r in d.rows {
        let g = &mut groups[group_of(r.host)];
        g.total += 1;
        if r.badge == Badge::Down {
            g.down += 1;
        } else if r.badge != Badge::Unknown {
            g.online += 1;
        }
        if !r.attention.is_empty() {
            g.attention += 1;
        }
        g.rows.push(r);
    }
    for u in d.unchecked {
        let g = &mut groups[group_of(u.0)];
        g.total += 1;
        g.unchecked.push(u);
    }
    groups.retain(|g| !g.rows.is_empty() || !g.unchecked.is_empty());
    groups
}

/// The web Dashboard's collapsed groups, as kept in the browser.
pub fn folds_to_json(f: &opnterm_core::folds::Folds) -> String {
    serde_json::json!({
        "start_collapsed": f.start_collapsed,
        "collapsed": f.collapsed,
        "expanded": f.expanded,
    })
    .to_string()
}

/// Reads [`folds_to_json`] leniently: anything missing or wrong is left
/// out.
pub fn folds_from_json(text: &str) -> opnterm_core::folds::Folds {
    use opnterm_core::folds::{Folds, MAX_FOLD_KEY, MAX_FOLDS};
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let keys = |k: &str| -> Vec<String> {
        v.get(k)
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(serde_json::Value::as_str)
                    .filter(|s| s.len() <= MAX_FOLD_KEY)
                    .take(MAX_FOLDS)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    Folds {
        start_collapsed: v
            .get("start_collapsed")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        collapsed: keys("collapsed"),
        expanded: keys("expanded"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::WorkspaceId;
    use opnterm_core::model::{Host, Protocol, Workspace, WorkspaceKind};
    use opnterm_metrics::api::HostMetrics;
    use opnterm_metrics::{Disk, Mem, ProbeResult, SampleSource};
    use uuid::Uuid;

    fn host(n: u128, name: &str) -> Host {
        Host {
            id: HostId(Uuid::from_u128(n)),
            workspace: WorkspaceId(Uuid::nil()),
            folder: None,
            name: name.into(),
            protocol: Protocol::Ssh,
            address: format!("{name}.lan"),
            port: None,
            order_key: opnterm_core::order::OrderKey("a".into()),
            settings: Default::default(),
        }
    }

    fn sample(n: u128, at: i64, status: HostStatus, probe: Option<ProbeResult>) -> HostSample {
        HostSample {
            host: HostId(Uuid::from_u128(n)),
            at_ms: at,
            source: SampleSource::Server,
            status,
            rtt_ms: None,
            probe,
            refused: false,
            issue: None,
        }
    }

    fn probe(cpu: f32) -> ProbeResult {
        ProbeResult {
            cpu_percent: Some(cpu),
            mem: Some(Mem {
                total_kib: 1000,
                used_kib: 925,
                swap_total_kib: 0,
                swap_used_kib: 0,
            }),
            disks: vec![
                Disk {
                    fs_type: None,
                    mount: "/".into(),
                    total_kib: 100,
                    used_kib: 50,
                },
                Disk {
                    fs_type: None,
                    mount: "/data".into(),
                    total_kib: 300,
                    used_kib: 270,
                },
            ],
            ..ProbeResult::default()
        }
    }

    fn ws(hosts: Vec<Host>) -> WorkspaceView {
        WorkspaceView {
            workspace: Some(Workspace {
                id: WorkspaceId(Uuid::nil()),
                name: "W".into(),
                kind: WorkspaceKind::Local,
                defaults: Default::default(),
            }),
            hosts,
            ..WorkspaceView::default()
        }
    }

    #[test]
    fn dashboard_rows_counts_and_order() {
        let now = 10_000_000;
        let w = ws(vec![
            host(1, "web"),
            host(2, "db"),
            host(3, "nas"),
            host(4, "printer"),
        ]);
        let m = ServerMetrics {
            hosts: vec![
                HostMetrics {
                    latest: sample(1, now - 30_000, HostStatus::Up, Some(probe(5.0))),
                    attention: vec![],
                    alert_since_ms: None,
                },
                HostMetrics {
                    latest: sample(2, now - 30_000, HostStatus::Up, Some(probe(5.0))),
                    attention: vec![Attention::MemHigh],
                    alert_since_ms: Some(now - 60_000),
                },
                HostMetrics {
                    latest: sample(3, now - STALE_AFTER_MS - 1, HostStatus::Down, None),
                    attention: vec![Attention::Down],
                    alert_since_ms: None,
                },
                // Another workspace's host: not shown.
                HostMetrics {
                    latest: sample(9, now, HostStatus::Up, None),
                    attention: vec![],
                    alert_since_ms: None,
                },
            ],
            ..ServerMetrics::default()
        };
        let d = dashboard(&w, &m, "", now);
        let names: Vec<&str> = d.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["nas", "db", "web"]);
        assert_eq!((d.online, d.attention, d.not_checked), (2, 2, 1));
        assert_eq!(d.unchecked.len(), 1);
        assert!(d.rows[0].stale);
        let db = &d.rows[1];
        assert_eq!(db.attention, ["Memory 92 %"]);
        assert_eq!((db.mem, db.disk), (Some(92), Some(80)));
        assert_eq!(db.fullest, Some(("/data".into(), 90)));
        assert_eq!(db.address, "db.lan");
        // The filter matches names and addresses.
        assert_eq!(dashboard(&w, &m, "WEB.l", now).rows.len(), 1);
    }

    #[test]
    fn metrics_off_and_ignored_mounts_scope_the_alerts_and_the_disk_ring() {
        use opnterm_core::model::Inheritable;
        let now = 10_000_000;
        let full = |mount: &str, fs: Option<&str>| Disk {
            fs_type: fs.map(Into::into),
            mount: mount.into(),
            total_kib: 100,
            used_kib: 100,
        };
        let p = ProbeResult {
            disks: vec![
                full("/rom", Some("squashfs")),
                Disk {
                    fs_type: None,
                    mount: "/".into(),
                    total_kib: 100,
                    used_kib: 40,
                },
            ],
            ..probe(5.0)
        };
        let disk_alert = Attention::DiskHigh {
            mount: "/rom".into(),
            percent: 100,
            critical: true,
        };
        let mut quiet = host(1, "quiet");
        quiet.settings.metrics = Inheritable::Value(false);
        let mut router = host(2, "router");
        router.settings.ignore_mounts = Inheritable::Value(vec!["/rom".into()]);
        let busy = host(3, "busy");
        let mut mains = host(4, "mains");
        mains.settings.main_mount = Inheritable::Value(Some("/".into()));
        mains.settings.container_alerts = Inheritable::Value(false);
        let w = ws(vec![quiet, router, busy, mains]);
        let m = ServerMetrics {
            hosts: (1..=4)
                .map(|n| HostMetrics {
                    latest: sample(n, now, HostStatus::Up, Some(p.clone())),
                    attention: vec![disk_alert.clone(), Attention::CpuHigh],
                    alert_since_ms: Some(now - 1),
                })
                .collect(),
            ..ServerMetrics::default()
        };
        let d = dashboard(&w, &m, "", now);
        let row = |n: &str| d.rows.iter().find(|r| r.name == n).unwrap();
        // Metrics off: no alert (the server has not heard yet).
        assert!(row("quiet").attention.is_empty());
        // An ignored mount: the CPU alert stays, the /rom one goes, and
        // the DISK ring is the fullest of the rest.
        assert_eq!(row("router").attention, ["CPU 5 % for 5 min"]);
        assert_eq!(row("router").fullest, Some(("/".into(), 40)));
        // Nothing ignored: as the server said.
        assert_eq!(row("busy").attention.len(), 2);
        assert_eq!(row("busy").fullest, Some(("/rom".into(), 100)));
        // A main disk replaces the fullest as the ring (main_mount_drives_disk_ring).
        assert_eq!(row("mains").fullest, Some(("/".into(), 40)));
        assert_eq!(d.attention, 3);
    }

    #[test]
    fn grouped_by_folder_with_counts() {
        use opnterm_core::ids::FolderId;
        use opnterm_core::model::Folder;
        let now = 10_000_000;
        let servers = FolderId(Uuid::from_u128(100));
        let mut w = ws(vec![host(1, "web"), host(2, "db"), host(3, "nas")]);
        w.folders.push(Folder {
            id: servers,
            workspace: WorkspaceId(Uuid::nil()),
            parent: None,
            name: "Servers".into(),
            sort_mode: opnterm_core::model::SortMode::Custom,
            order_key: opnterm_core::order::OrderKey("a".into()),
            defaults: Default::default(),
        });
        w.hosts[0].folder = Some(servers);
        w.hosts[1].folder = Some(servers);
        let m = ServerMetrics {
            hosts: vec![
                HostMetrics {
                    latest: sample(1, now, HostStatus::Up, Some(probe(5.0))),
                    attention: vec![],
                    alert_since_ms: None,
                },
                HostMetrics {
                    latest: sample(2, now, HostStatus::Down, None),
                    attention: vec![Attention::Down],
                    alert_since_ms: None,
                },
            ],
            ..ServerMetrics::default()
        };
        let groups = group_by_folder(&w, dashboard(&w, &m, "", now));
        let titles: Vec<&str> = groups.iter().map(|g| g.title.as_str()).collect();
        // "nas" is in no folder and not checked; Servers has both others.
        assert_eq!(titles, ["W", "Servers"]);
        assert_eq!(groups[0].unchecked.len(), 1);
        let s = &groups[1];
        assert_eq!((s.total, s.online, s.down, s.attention), (2, 1, 1, 1));
        assert_eq!(
            s.counts(),
            [
                ("1/2 online".to_string(), false),
                ("1 down".to_string(), true),
                ("1 needs attention".to_string(), true),
            ]
        );
        assert_eq!(s.key, format!("f:{}", servers.0));
    }

    #[test]
    fn folds_round_trip_in_the_browser() {
        let f = opnterm_core::folds::Folds {
            start_collapsed: true,
            collapsed: vec!["f:a".into()],
            expanded: vec!["w:b".into()],
        };
        assert_eq!(folds_from_json(&folds_to_json(&f)), f);
        assert_eq!(folds_from_json("not json"), Default::default());
        let wild = folds_from_json(r#"{"start_collapsed": 3, "collapsed": [1, "ok"]}"#);
        assert!(!wild.start_collapsed);
        assert_eq!(wild.collapsed, ["ok"]);
    }

    #[test]
    fn why_a_host_is_not_checked() {
        use opnterm_core::model::Inheritable;
        use opnterm_metrics::api::Waiting;
        let mut nobody = host(6, "no login");
        nobody.settings.metrics = Inheritable::Value(true);
        let watched = |n, name| {
            let mut h = host(n, name);
            h.settings.metrics = Inheritable::Value(true);
            h.settings.credential = opnterm_core::model::CredentialChoice::Own(Box::new(
                opnterm_core::model::Credential {
                    id: opnterm_core::ids::CredentialId(Uuid::from_u128(90 + n)),
                    workspace: h.workspace,
                    name: String::new(),
                    username: "root".into(),
                    domain: None,
                    kind: opnterm_core::model::CredentialKind::VaultPassword {
                        password: "pw-made-up".into(),
                    },
                    notes: String::new(),
                },
            ));
            h
        };
        // On by default: off for this one.
        let mut plain = host(1, "plain");
        plain.settings.metrics = Inheritable::Value(false);
        let w = ws(vec![
            plain,
            watched(2, "new"),
            watched(3, "blocked"),
            watched(4, "listed"),
            Host {
                protocol: Protocol::Rdp,
                ..watched(5, "windows")
            },
            nobody,
        ]);
        let mut m = ServerMetrics {
            waiting: vec![
                Waiting {
                    host: HostId(Uuid::from_u128(3)),
                    refused: Some("10.0.0.0/8 is not allowed".into()),
                },
                Waiting {
                    host: HostId(Uuid::from_u128(4)),
                    refused: None,
                },
            ],
            ..ServerMetrics::default()
        };
        let why = |m: &ServerMetrics| -> Vec<(String, Unchecked)> {
            dashboard(&w, m, "", 0)
                .unchecked
                .into_iter()
                .map(|(_, n, u)| (n, u))
                .collect()
        };
        assert_eq!(
            why(&m),
            [
                (
                    "blocked".into(),
                    Unchecked::Refused("10.0.0.0/8 is not allowed".into())
                ),
                ("listed".into(), Unchecked::FirstCheck),
                ("new".into(), Unchecked::FirstCheck),
                ("no login".into(), Unchecked::NoLogin),
                ("plain".into(), Unchecked::Settings),
                ("windows".into(), Unchecked::Protocol),
            ]
        );
        // A reason for the whole server comes before each host's own.
        m.not_checking = Some(NotChecking::NotAllowed);
        let all = why(&m);
        assert_eq!(all[0].1, Unchecked::Server(NotChecking::NotAllowed));
        assert_eq!(all[4].1, Unchecked::Settings);
        assert!(all[0].1.text().contains("Update it"));
        m.not_checking = Some(NotChecking::NotMoved);
        assert!(why(&m)[0].1.text().ends_with(NOT_MOVED));
        // Monitoring turned off (#83), with server sessions allowed.
        m.not_checking = None;
        m.monitoring_off = true;
        let all = why(&m);
        assert_eq!(all[0].1, Unchecked::MonitoringOff);
        assert_eq!(all[4].1, Unchecked::Settings);
        assert!(all[0].1.text().contains("Update it"));
    }

    #[test]
    fn texts() {
        assert_eq!(age_text(30_000), "just now");
        assert_eq!(age_text(5 * 60_000), "5 min ago");
        assert_eq!(uptime_text(3 * 86_400 + 4 * 3600), "3 d 4 h");
        assert_eq!(size_text(8 * 1024 * 1024), "8.0 GiB");
        assert_eq!(percent_text(Some(42.9)), "42 %");
        assert_eq!(percent_text(None), "\u{2014}");
        assert_eq!(
            attention_text(&Attention::CpuHigh, Some(97.6), None),
            "CPU 97 % for 5 min"
        );
    }

    #[test]
    fn graphs_bucket_and_break_at_holes() {
        let span = Span::Hour;
        let now = 100 * span.bucket_ms() + 1;
        let start = span.start_ms(now);
        let p = |at: i64, cpu: f32| HistoryPoint {
            at_ms: at,
            cpu: Some(cpu),
            ..HistoryPoint::default()
        };
        let pts = [
            p(start - 1, 99.0), // before the range
            p(start, 10.0),
            p(start + 1, 30.0),
            p(start + 60 * span.bucket_ms(), 50.0),
        ];
        let b = buckets(&pts, Figure::Cpu, span, now);
        assert_eq!(b.len(), BUCKETS);
        assert_eq!(b[0], Some(20.0));
        assert_eq!(b[60], Some(50.0));
        assert_eq!(b.iter().flatten().count(), 2);
        // 60 buckets apart: two lines; close together: one.
        assert_eq!(lines(&b, span.bridge_buckets(), 119.0, 100.0).len(), 2);
        let near = [Some(0.0), None, Some(100.0)];
        assert_eq!(lines(&near, 5, 2.0, 100.0), ["0.0,100.0 2.0,0.0"]);
    }

    #[test]
    fn history_fetches_full_then_new() {
        let mut h = History::default();
        assert_eq!(h.since(1_000), 1_000);
        h.add(1_000, &[sample(1, 2_000, HostStatus::Up, Some(probe(1.0)))]);
        assert_eq!(h.since(1_000), 2_001);
        h.add(
            2_001,
            &[
                sample(1, 3_000, HostStatus::Down, None),
                sample(1, 4_000, HostStatus::Up, Some(probe(2.0))),
            ],
        );
        assert_eq!(h.points().len(), 2, "a down sample gives no point");
        assert_eq!(h.since(1_500), 4_001);
        // A longer range: everything again, replacing.
        assert_eq!(h.since(500), 500);
        h.add(500, &[sample(1, 600, HostStatus::Up, Some(probe(3.0)))]);
        assert_eq!(h.points().len(), 1);
    }

    #[test]
    fn disks_fullest_first_system_mounts_last() {
        const G: u64 = 1024 * 1024;
        let d = |mount: &str, used: u64, total: u64| Disk {
            fs_type: None,
            mount: mount.into(),
            used_kib: used * G,
            total_kib: total * G,
        };
        let lines = disk_lines(&[
            d("/", 78, 100),
            d("/boot/efi", 0, 1),
            d("/mnt/media", 67, 100),
            d("/boot", 30, 100),
            d("/srv", 95, 100),
            d("/empty", 0, 0),
        ]);
        let order: Vec<(&str, Option<u8>, bool)> = lines
            .iter()
            .map(|l| (l.mount.as_str(), l.percent, l.system))
            .collect();
        assert_eq!(
            order,
            [
                ("/srv", Some(95), false),
                ("/", Some(78), false),
                ("/mnt/media", Some(67), false),
                ("/empty", None, false),
                ("/boot", Some(30), true),
                ("/boot/efi", Some(0), true),
            ]
        );
        assert_eq!(
            [
                percent_tone(Some(95)),
                percent_tone(Some(78)),
                percent_tone(Some(74))
            ],
            ["err", "warn", "ok"]
        );
        assert_eq!(percent_tone(None), "ok");
    }

    #[test]
    fn load_and_system_texts() {
        let l = [0.0, 0.03, 0.031];
        assert_eq!(load_text(l, None), "0.00 \u{b7} 0.03 \u{b7} 0.03");
        assert_eq!(
            load_text(l, Some(8)),
            "0.00 \u{b7} 0.03 \u{b7} 0.03 on 8 cores"
        );
        assert_eq!(
            load_text(l, Some(1)),
            "0.00 \u{b7} 0.03 \u{b7} 0.03 on 1 core"
        );
        assert_eq!(
            system_text(Some("Ubuntu 24.04.5 LTS"), Some("Linux 6.8.0")).as_deref(),
            Some("Ubuntu 24.04.5 LTS \u{b7} Linux 6.8.0")
        );
        assert_eq!(
            system_text(None, Some("Linux 6.8.0")).as_deref(),
            Some("Linux 6.8.0")
        );
        assert_eq!(system_text(None, None), None);
    }

    #[test]
    fn graph_times() {
        // 2024-03-03 14:05:30 UTC.
        let at = 1_709_474_730_000;
        assert_eq!(time_text(at, 0, Span::Hour), "14:05");
        assert_eq!(time_text(at, 60, Span::Day), "15:05");
        assert_eq!(time_text(at, 0, Span::Week), "Mar 3, 14:05");
        // West of UTC, across midnight and a month.
        assert_eq!(
            time_text(1_709_251_200_000, -300, Span::Month),
            "Feb 29, 19:00"
        );
        let now = 10 * Span::Hour.bucket_ms() + 5;
        assert_eq!(
            bucket_start_ms(Span::Hour, now, 1) - bucket_start_ms(Span::Hour, now, 0),
            Span::Hour.bucket_ms()
        );
        assert_eq!(
            bucket_start_ms(Span::Hour, now, 0),
            Span::Hour.start_ms(now)
        );
    }

    #[test]
    fn views_read_the_old_layout_keys() {
        assert_eq!(DashView::from_key("cards"), DashView::Blocks);
        assert_eq!(DashView::from_key("table"), DashView::List);
        assert_eq!(DashView::from_key("attention"), DashView::Attention);
        assert_eq!(DashView::from_key("??"), DashView::Blocks);
        for v in DashView::ALL {
            assert_eq!(DashView::from_key(v.key()), v);
        }
        for s in DashSort::ALL {
            assert_eq!(DashSort::from_key(s.key()), s);
        }
        assert_eq!(DashSort::from_key("sidebar"), DashSort::Status);
    }

    #[test]
    fn rings_status_and_attention_first() {
        let now = 10_000_000;
        let w = ws(vec![host(1, "web"), host(2, "db"), host(3, "nas")]);
        let hm = |n, status, probe, attention| HostMetrics {
            latest: sample(n, now - 30_000, status, probe),
            attention,
            alert_since_ms: None,
        };
        let m = ServerMetrics {
            hosts: vec![
                hm(1, HostStatus::Up, Some(probe(5.0)), vec![]),
                hm(
                    2,
                    HostStatus::Up,
                    Some(probe(5.0)),
                    vec![
                        Attention::MemHigh,
                        Attention::DiskHigh {
                            mount: "/data".into(),
                            percent: 90,
                            critical: false,
                        },
                    ],
                ),
                hm(3, HostStatus::Down, None, vec![Attention::Down]),
            ],
            ..ServerMetrics::default()
        };
        let d = dashboard(&w, &m, "", now);
        let by = |n: &str| d.rows.iter().find(|r| r.name == n).unwrap().clone();
        let (web, db, nas) = (by("web"), by("db"), by("nas"));
        // The disk ring is the fullest mount; a host with no probe has none.
        assert_eq!(
            rings(&db),
            [("CPU", Some(5)), ("MEM", Some(92)), ("DISK", Some(90))]
        );
        assert_eq!(rings(&nas), [("CPU", None), ("MEM", None), ("DISK", None)]);
        assert_eq!(status_text(&web), "Up");
        assert_eq!(status_text(&nas), "Not answering");
        // The worst of several reasons: a high disk before high memory.
        assert_eq!(status_text(&db), "Disk high");
        assert_eq!(reason_parts(&db), ("90 %".into(), "Disk /data".into(), 2));
        assert_eq!(reason_parts(&nas).0, "Not answering");
        assert!(is_critical(&nas) && !is_critical(&db) && !is_critical(&web));
        assert_eq!(docker_text(&web), None);
        assert_eq!(
            [
                ring_tone(None),
                ring_tone(Some(89)),
                ring_tone(Some(90)),
                ring_tone(Some(95))
            ],
            ["accent", "accent", "warn", "err"]
        );

        // Attention first: the two hosts that need it, down first, are out
        // of the group; the calm one stays.
        let groups = group_by_folder(&w, d);
        let (urgent, rest) = attention_first(groups);
        let names: Vec<&str> = urgent.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["nas", "db"]);
        assert_eq!(rest.len(), 1);
        let calm: Vec<&str> = rest[0].rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(calm, ["web"]);
    }

    #[test]
    fn sorting_and_the_summary_line() {
        let now = 10_000_000;
        let w = ws(vec![host(1, "web"), host(2, "db")]);
        let m = ServerMetrics {
            hosts: vec![
                HostMetrics {
                    latest: sample(1, now, HostStatus::Up, Some(probe(50.0))),
                    attention: vec![],
                    alert_since_ms: None,
                },
                HostMetrics {
                    latest: sample(2, now, HostStatus::Up, Some(probe(5.0))),
                    attention: vec![],
                    alert_since_ms: None,
                },
            ],
            ..ServerMetrics::default()
        };
        let mut rows = dashboard(&w, &m, "", now).rows;
        sort_rows(&mut rows, DashSort::Cpu);
        assert_eq!(rows[0].name, "web");
        sort_rows(&mut rows, DashSort::Name);
        assert_eq!(rows[0].name, "db");

        assert_eq!(
            summary_line(14, 16, 2, Some(12_000)),
            "14 / 16 hosts online \u{b7} 2 need attention \u{b7} 12 s since last update"
        );
        assert_eq!(
            summary_line(1, 1, 1, None),
            "1 / 1 hosts online \u{b7} 1 needs attention"
        );
        assert!(summary_line(1, 1, 0, Some(120_000)).ends_with("2 min since last update"));
        assert_eq!(attention_title(0), "No host needs attention");
        assert_eq!(attention_title(4), "4 hosts need attention");
    }
}
