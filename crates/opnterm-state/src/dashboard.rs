// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dashboard's view model (Task 4 of the Dashboard plan). Pure: no
//! GPUI, no I/O, no clock; the caller passes the hosts in view, the samples
//! it knows, the device's activity log and the time.
//!
//! Rules:
//!
//! - Only hosts in the current data (the [`HostView`]s) get a row; samples
//!   of deleted hosts that are still on the device are ignored.
//! - `samples` may hold several samples per host (the newest is shown, the
//!   older ones are its history for the thresholds), in any order.
//! - **Down after two failures:** the collector saves a Down sample after a
//!   single failed check. A Down sample whose previous sample is not Down
//!   shows that previous state, with its age, until the next check fails
//!   too. A first Down sample with nothing before it shows Unknown until
//!   the next check. A Down sample read from the device store counts as
//!   confirmed, as the collector counts it: add it with [`seed_history`].
//! - **Device offline** ([`device_offline`], shared with the collector):
//!   decided over every checked host of every unlocked workspace, not just
//!   the scope. Never while any host answered in the last up/down
//!   interval; every checked host must be failing, and at least
//!   [`OFFLINE_MIN_HOSTS`] of them, and most of them, must have begun
//!   failing within one round ([`offline_window_ms`], which allows for
//!   rounds of timeouts with many hosts). Then: no Down alerts, each row shows its last known state
//!   (the last reachable sample, or the figures a Down sample carries) with
//!   its age and a neutral "Last known" badge, and [`Summary::offline`]
//!   asks for the note "Offline — showing last known values".
//! - Hosts that are not checked (a routed Telnet host, a routed SSH host
//!   with metrics off, serial lines) show "Not checked", never Unknown or
//!   Down. RDP, VNC and hosts with metrics off get up/down only.
//! - Figures (CPU, memory, disk, Docker, uptime, load) are shown only for a
//!   host shown Up with metrics collected; otherwise the row has none (the
//!   list draws an empty track and "—").
//! - Summary cards count every host in scope, whatever the filter.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use opnterm_core::folds::{Folds, MAX_FOLD_KEY, MAX_FOLDS};
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::main_layout::HostAction;
use opnterm_core::metrics_store::Activity;
use opnterm_core::model::{Protocol, WorkspaceKind};
use opnterm_core::order::{NodeRef, sorted_children};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_metrics::{
    AlertScope, ContainerState, DockerState, ProbeResult, attention_in, ring_disk_in,
};
pub use opnterm_metrics::{Attention, HostSample, HostStatus, MetricsIssue};
use serde_json::{Value, json};

use crate::appdata::AppData;
use crate::collector::Limits;
use crate::host_draft::{effective, jump_hops};
use crate::sidebar::{SidebarScope, server_host};

/// How many activity entries the Dashboard shows.
pub const ACTIVITY_SHOWN: usize = 50;
/// History kept per host for the thresholds (CPU needs 5 minutes plus the
/// anchor's slack).
pub const HISTORY_MS: i64 = opnterm_metrics::attention::CPU_ANCHOR_MAX_AGE_MS;
/// At most this many samples of history per host.
pub const HISTORY_MAX: usize = 64;

/// The workspaces the Dashboard shows (the sidebar's account switcher).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    /// "All workspaces", "Local" or "email · host".
    pub name: String,
    pub workspaces: Vec<WorkspaceId>,
}

impl Scope {
    pub fn contains(&self, ws: WorkspaceId) -> bool {
        self.workspaces.contains(&ws)
    }
}

/// How much the app checks of a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Coverage {
    /// Up/down and metrics (SSH, "Collect metrics" on).
    Metrics,
    /// Up/down only (RDP, VNC, Telnet, SSH with metrics off).
    StatusOnly,
    /// Nothing: a routed Telnet host, a routed SSH host with metrics off,
    /// a serial line.
    NotChecked,
}

/// A host in view, in sidebar order.
#[derive(Clone, Debug, PartialEq)]
pub struct HostView {
    pub host: HostId,
    pub workspace: WorkspaceId,
    pub workspace_name: String,
    /// The host's folder (`None`: the workspace's top level).
    pub folder: Option<FolderId>,
    /// "Parent / Child" for a folder; empty at the top level.
    pub folder_path: String,
    pub name: String,
    pub address: String,
    pub protocol: Protocol,
    pub coverage: Coverage,
    /// Mounts and filesystem types that never raise a disk alert (#127),
    /// resolved host, folder, workspace, app.
    pub ignore_mounts: Vec<String>,
    /// Container alerts on (the host's "Container alerts" setting).
    pub container_alerts: bool,
    /// Scheduled job alerts on (the host's "Scheduled job alerts" setting).
    pub job_alerts: bool,
    /// The host's "Main disk": the mount the DISK ring shows.
    pub main_mount: Option<String>,
    /// The first host, in another workspace, that is the same machine
    /// (#59): in a scope with both, this one folds into that one's row.
    pub same_as: Option<HostId>,
    /// The other workspaces it is in too (set on the row shown).
    pub also_in: Vec<String>,
}

/// The order of the host list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HostSort {
    /// Sidebar order.
    #[default]
    Default,
    Name,
    /// Down hosts first, then those needing attention, then the rest.
    Status,
    /// Highest first; hosts without a figure last.
    Cpu,
    Memory,
    /// All the host's filesystems together.
    Disk,
    /// The fullest filesystem.
    Fullest,
}

impl HostSort {
    pub const ALL: [HostSort; 7] = [
        HostSort::Default,
        HostSort::Name,
        HostSort::Status,
        HostSort::Cpu,
        HostSort::Memory,
        HostSort::Disk,
        HostSort::Fullest,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HostSort::Default => "Sidebar order",
            HostSort::Name => "Name",
            HostSort::Status => "Status",
            HostSort::Cpu => "CPU",
            HostSort::Memory => "Memory",
            HostSort::Disk => "Disk",
            HostSort::Fullest => "Fullest disk",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            HostSort::Default => "default",
            HostSort::Name => "name",
            HostSort::Status => "status",
            HostSort::Cpu => "cpu",
            HostSort::Memory => "memory",
            HostSort::Disk => "disk",
            HostSort::Fullest => "fullest",
        }
    }

    pub fn from_key(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == s)
            .unwrap_or_default()
    }
}

/// How the host list is grouped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grouping {
    #[default]
    Folder,
    Workspace,
    None,
}

impl Grouping {
    pub const ALL: [Grouping; 3] = [Grouping::Folder, Grouping::Workspace, Grouping::None];

    pub fn label(self) -> &'static str {
        match self {
            Grouping::Folder => "Folder",
            Grouping::Workspace => "Workspace",
            Grouping::None => "None",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Grouping::Folder => "folder",
            Grouping::Workspace => "workspace",
            Grouping::None => "none",
        }
    }

    pub fn from_key(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == s)
            .unwrap_or_default()
    }
}

/// The filter box and the All / Needs attention chips.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Matches the name or the address, ignoring case.
    pub text: String,
    pub attention_only: bool,
}

/// Everything besides the data that shapes the model.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub sort: HostSort,
    pub grouping: Grouping,
    pub filter: Filter,
    /// Which groups are collapsed ([`HostGroup::key`]).
    pub folds: Folds,
    /// Intervals and parallel limits (for the offline rule).
    pub limits: Limits,
    /// A value older than this shows its age.
    pub fresh_ms: i64,
}

impl Default for Options {
    fn default() -> Self {
        Options::from_limits(Limits::default())
    }
}

impl Options {
    /// Default options for these intervals: fresh for two metrics
    /// intervals.
    pub fn from_limits(l: Limits) -> Self {
        let l = l.clamped();
        Options {
            sort: HostSort::Default,
            grouping: Grouping::Folder,
            filter: Filter::default(),
            folds: Folds::default(),
            limits: l,
            fresh_ms: 2 * i64::from(l.metrics_interval_s.max(l.status_interval_s)) * 1000,
        }
    }
}

/// Sync state of an account (filled in once sync status is wired; empty
/// until then).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncBadge {
    UpToDate,
    Syncing,
    Offline,
    Error,
}

/// The summary cards.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// Hosts that answer (up, or reachable but needing sign-in, a key
    /// check or not supporting metrics).
    pub online: usize,
    /// Every host in scope.
    pub total: usize,
    /// Hosts with at least one reason to look.
    pub attention: usize,
    pub sync: Vec<(String, SyncBadge)>,
    /// The newest sample of any host in scope.
    pub last_update_ms: Option<i64>,
    /// The computer looks offline (see the module docs).
    pub offline: bool,
}

/// What the row's last column says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Badge {
    Online,
    Down,
    /// "Sign in needed" (connect once from the app).
    SignIn,
    HostKeyChanged,
    /// Up, but metrics are not collected (not Linux).
    NotSupported,
    /// Up/down only (not SSH, or metrics off): up.
    Reachable,
    NotChecked,
    /// No sample yet.
    Unknown,
    /// The computer is offline: the last known state is shown.
    LastKnown,
}

impl Badge {
    pub fn text(self) -> &'static str {
        match self {
            Badge::Online => "Online",
            Badge::Down => "Down",
            Badge::SignIn => "Sign in needed",
            Badge::HostKeyChanged => "Host key changed",
            Badge::NotSupported => "Status only",
            Badge::Reachable => "Online",
            Badge::NotChecked => "Not checked",
            Badge::Unknown => "Unknown",
            Badge::LastKnown => "Last known",
        }
    }
}

/// One host of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct HostRow {
    pub host: HostId,
    pub workspace: WorkspaceId,
    pub name: String,
    pub address: String,
    pub protocol: Protocol,
    pub coverage: Coverage,
    /// The status shown (after the two-failures and offline rules).
    pub status: HostStatus,
    pub badge: Badge,
    pub cpu: Option<f32>,
    /// Used and total KiB.
    pub mem: Option<(u64, u64)>,
    /// Used and total KiB of all the host's filesystems together (each
    /// filesystem once). Space not in any filesystem, such as unallocated
    /// room in an LVM volume group, is not counted.
    pub disk_total: Option<(u64, u64)>,
    /// The fullest mount and its percent; of two equally full, the bigger.
    pub disk_worst: Option<(String, u8)>,
    /// Healthy (running or healthy) and total containers.
    pub docker: Option<(usize, usize)>,
    pub uptime: Option<u64>,
    pub load: Option<[f32; 3]>,
    pub rtt_ms: Option<u32>,
    /// `None` when fresh (or never seen); else how old the shown state is.
    pub age: Option<Duration>,
    /// The other workspaces in scope with the same machine (#59).
    pub also_in: Vec<String>,
    pub attention: Vec<Attention>,
    /// Why the host gives no metrics although they are collected for it
    /// (a switch or router CLI, a refused command…): it is then shown as
    /// up/down only, and this is the row's quiet explanation.
    pub issue: Option<MetricsIssue>,
    /// What is shown is the server's sample (it checks the host; this
    /// computer can't reach it, or hasn't checked it lately).
    pub from_server: bool,
    /// Index in sidebar order.
    order: usize,
}

impl HostRow {
    pub fn needs_attention(&self) -> bool {
        !self.attention.is_empty()
    }

    /// Memory in percent, floored.
    pub fn mem_percent(&self) -> Option<u8> {
        self.mem.and_then(|(u, t)| percent(u, t))
    }

    pub fn disk_percent(&self) -> Option<u8> {
        self.disk_total.and_then(|(u, t)| percent(u, t))
    }

    /// A plain-words note on the row's status for its tooltip: why a
    /// host is up/down only, or what a sign-in problem needs. `None` when
    /// there is nothing to explain.
    pub fn explanation(&self) -> Option<&'static str> {
        match (self.badge, self.issue) {
            (Badge::SignIn, _) => Some(
                "Sign in needed: connect once from the app. Background checks never ask for a password.",
            ),
            (Badge::HostKeyChanged, _) => Some(
                "Host key changed: connect from the app to check the new key. Background checks never trust a new key.",
            ),
            (_, Some(issue)) => Some(issue_text(issue)),
            (Badge::NotSupported, None) => {
                Some("No metrics for this host. Up/down is still checked.")
            }
            _ if self.from_server => Some(
                "From your server: it checks this host. This computer can\u{2019}t reach it, or hasn\u{2019}t checked it lately.",
            ),
            _ => None,
        }
    }
}

/// Why a host is up/down only, in plain words.
pub fn issue_text(issue: MetricsIssue) -> &'static str {
    match issue {
        MetricsIssue::NoUnixShell => {
            "Up/down only: this device's SSH opens a command-line interface, not a Unix shell (common on switches and routers), so no metrics can be read."
        }
        MetricsIssue::NotLinux => {
            "Up/down only: metrics are only read from Linux hosts for now, and this host is not Linux."
        }
        MetricsIssue::CommandRefused => {
            "Up/down only: the device refused to run a command over SSH, so no metrics can be read."
        }
        MetricsIssue::TimedOut => {
            "Up/down only: signing in worked, but the metrics command did not finish in time."
        }
        MetricsIssue::NoCommonAlgorithm => {
            "Up/down only: no SSH algorithm in common with this device. Turn on legacy SSH support for this host (host editor > Advanced) to collect metrics."
        }
        MetricsIssue::ProxyCommand => {
            "No metrics: the proxy command cannot be used or could not start."
        }
        MetricsIssue::BrokenRoute => {
            "No metrics: the jump hosts for this host cannot be worked out (deleted, not SSH, or a loop)."
        }
        MetricsIssue::Other => "Up/down only: the metrics check failed.",
    }
}

/// A group of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct HostGroup {
    /// Remembered per device for the collapsed state.
    pub key: String,
    pub title: String,
    /// Counted over every host of the group, filtered or not.
    pub online: usize,
    pub total: usize,
    pub down: usize,
    pub attention: usize,
    pub collapsed: bool,
    /// The group's rows that pass the filter, sorted.
    pub rows: Vec<HostRow>,
}

/// A group header's counts: "3/5 online", "1 down", "2 need attention";
/// `true` marks the ones shown as a problem (red), so collapsing a group
/// never hides a down host or one that needs attention.
pub fn group_counts(g: &HostGroup) -> Vec<(String, bool)> {
    let mut out = vec![(format!("{}/{} online", g.online, g.total), false)];
    if g.down > 0 {
        out.push((format!("{} down", g.down), true));
    }
    if g.attention > 0 {
        let verb = if g.attention == 1 { "needs" } else { "need" };
        out.push((format!("{} {verb} attention", g.attention), true));
    }
    out
}

/// One line of "Needs attention".
#[derive(Clone, Debug, PartialEq)]
pub struct AttentionRow {
    pub host: HostId,
    pub name: String,
    pub kind: Attention,
    /// "Disk / 93 %", "container nginx unhealthy".
    pub text: String,
    pub critical: bool,
}

/// One line of "Recent activity".
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityRow {
    pub at_ms: i64,
    pub host: Option<HostId>,
    /// "web-1 went down".
    pub text: String,
    /// "3 min ago".
    pub when: String,
}

/// Everything the Dashboard tab draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DashboardModel {
    pub scope: String,
    pub summary: Summary,
    pub attention: Vec<AttentionRow>,
    /// Every row that passes the filter, in list order (all groups).
    pub hosts: Vec<HostRow>,
    pub groups: Vec<HostGroup>,
    pub activity: Vec<ActivityRow>,
    /// No host in scope at all.
    pub no_hosts: bool,
    /// Every host in scope has metrics off (or is not SSH).
    pub all_metrics_off: bool,
}

/// [`build_with`] with the default options and `sort`.
pub fn build(
    scope: &Scope,
    hosts: &[HostView],
    samples: &[HostSample],
    activity: &[Activity],
    now_ms: i64,
    sort: HostSort,
) -> DashboardModel {
    let opts = Options {
        sort,
        ..Options::default()
    };
    build_with(scope, hosts, samples, activity, now_ms, &opts)
}

fn percent(used: u64, total: u64) -> Option<u8> {
    if total == 0 {
        return None;
    }
    Some((used as u128 * 100 / total as u128).min(100) as u8)
}

/// What a host's samples say, after the two-failures rule.
struct Shown<'a> {
    /// The sample whose state is shown.
    sample: Option<&'a HostSample>,
    status: Option<HostStatus>,
    /// The newest sample is Down, confirmed (two in a row, or stored).
    confirmed_down: bool,
}

fn shown(history: &[HostSample]) -> Shown<'_> {
    let Some(latest) = history.last() else {
        return Shown {
            sample: None,
            status: None,
            confirmed_down: false,
        };
    };
    if latest.status != HostStatus::Down {
        return Shown {
            sample: Some(latest),
            status: Some(latest.status),
            confirmed_down: false,
        };
    }
    match history.len().checked_sub(2).map(|i| &history[i]) {
        // One failed check: the state before it, until a second one.
        Some(prev) if prev.status != HostStatus::Down => Shown {
            sample: Some(prev),
            status: Some(prev.status),
            confirmed_down: false,
        },
        Some(_) => Shown {
            sample: Some(latest),
            status: Some(HostStatus::Down),
            confirmed_down: true,
        },
        // A single failed check of a host never seen before.
        None => Shown {
            sample: Some(latest),
            status: Some(HostStatus::Unknown),
            confirmed_down: false,
        },
    }
}

/// The newest sample in `history` that is not Down.
fn last_reachable(history: &[HostSample]) -> Option<&HostSample> {
    history.iter().rev().find(|s| s.status != HostStatus::Down)
}

/// The first sample of the current run of Down samples (the newest
/// sample when it is not Down).
fn streak_start(history: &[HostSample]) -> Option<&HostSample> {
    let i = history
        .iter()
        .rposition(|s| s.status != HostStatus::Down)
        .map_or(0, |i| i + 1);
    history.get(i).or(history.last())
}

// --- Device offline ------------------------------------------------------

/// The fewest checked hosts that must fail together before the computer
/// is taken to be offline.
pub const OFFLINE_MIN_HOSTS: usize = 3;

/// What one host's checks say about the computer's network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Liveness {
    /// When the current run of failed checks began; `None` when the latest
    /// check did not fail.
    pub down_since: Option<i64>,
    /// When a check last got an answer (up, a changed host key, not
    /// supporting metrics, or a refused connection; "needs sign-in" can be
    /// decided offline, so it does not count).
    pub last_answer: Option<i64>,
}

impl Liveness {
    /// Takes the next sample of the host into account (in time order).
    pub fn observe(&mut self, s: &HostSample) {
        match s.status {
            HostStatus::Down => {
                self.down_since.get_or_insert(s.at_ms);
                // Refused: the host answered "nothing listens here", so
                // the network works.
                if s.refused {
                    self.last_answer = Some(self.last_answer.map_or(s.at_ms, |t| t.max(s.at_ms)));
                }
            }
            HostStatus::Unknown => self.down_since = None,
            // Decided without the network too (a credential that must be
            // typed): proves nothing either way.
            HostStatus::NeedsSignIn => {}
            _ => {
                self.down_since = None;
                self.last_answer = Some(self.last_answer.map_or(s.at_ms, |t| t.max(s.at_ms)));
            }
        }
    }

    /// The liveness a host's history (oldest first) shows; `None` for none.
    pub fn of(history: &[HostSample]) -> Option<Liveness> {
        if history.is_empty() {
            return None;
        }
        let mut l = Liveness::default();
        for s in history {
            l.observe(s);
        }
        Some(l)
    }
}

/// How long the app's own sample of a host wins over the server's: the app
/// sees the host from where the user is, so while it checks the host
/// itself, the server's samples (its monitoring) don't replace it.
pub const OWN_SAMPLE_WINS_MS: i64 = 3 * 60_000;

/// Whether the Dashboard shows `server`'s sample of a host instead of
/// `shown`: it is newer, and the app has not checked the host itself for
/// [`OWN_SAMPLE_WINS_MS`].
pub fn use_server_sample(
    shown: Option<&opnterm_metrics::HostSample>,
    server: &opnterm_metrics::HostSample,
    now_ms: i64,
) -> bool {
    match shown {
        None => true,
        Some(s) => {
            server.at_ms > s.at_ms
                && (s.source == opnterm_metrics::SampleSource::Server
                    || now_ms - s.at_ms > OWN_SAMPLE_WINS_MS)
        }
    }
}

/// How recent the server's sample of a host must be to stand in for the
/// app's failed check ([`server_vouches`]): a few of its polls.
pub const SERVER_VOUCHES_MS: i64 = 10 * 60_000;

/// Whether the server's sample stands in for `own`, the app's check of a
/// host that runs on the server (#98): the app found it down (from here it
/// may be out of reach, such as a private address seen from outside the
/// home network), while the server reached it lately. The server's sample
/// is then shown, and the app's failure is neither saved nor counted as
/// down.
pub fn server_vouches(
    own: &opnterm_metrics::HostSample,
    server: Option<&opnterm_metrics::HostSample>,
    now_ms: i64,
) -> bool {
    own.status == HostStatus::Down
        && server.is_some_and(|s| {
            s.status != HostStatus::Down
                && s.status != HostStatus::Unknown
                && now_ms - s.at_ms <= SERVER_VOUCHES_MS
        })
}

/// How far apart the failures of one round may begin: an up/down interval,
/// or longer when the checks of all `hosts` take longer to time out with
/// the parallel limit.
pub fn offline_window_ms(hosts: usize, limits: Limits) -> i64 {
    let l = limits.clamped();
    let interval = i64::from(l.status_interval_s) * 1000;
    let parallel = i64::from(l.status_parallel).max(1);
    let rounds = (hosts as i64 + parallel - 1) / parallel;
    let timeouts = rounds * opnterm_metrics::CHECK_TIMEOUT.as_millis() as i64;
    interval.max(timeouts)
}

/// Whether the computer looks offline, from every checked host of every
/// unlocked workspace (see the module docs). Pure, so the collector and the
/// Dashboard decide alike.
pub fn device_offline(hosts: &[Liveness], now_ms: i64, limits: Limits) -> bool {
    if hosts.len() < OFFLINE_MIN_HOSTS {
        return false;
    }
    let interval = i64::from(limits.clamped().status_interval_s) * 1000;
    // An answer in the last interval: the network works.
    if hosts
        .iter()
        .any(|h| h.last_answer.is_some_and(|t| t >= now_ms - interval))
    {
        return false;
    }
    // Every checked host is failing.
    let Some(starts) = hosts
        .iter()
        .map(|h| h.down_since)
        .collect::<Option<Vec<i64>>>()
    else {
        return false;
    };
    let window = offline_window_ms(hosts.len(), limits);
    let newest = starts.iter().copied().max().unwrap_or(0);
    // The failures of one round: at least three, and most hosts (a few
    // that were down long before do not stop the rule; failures spread
    // over a long time are not one event).
    let fresh: Vec<i64> = starts
        .into_iter()
        .filter(|t| *t >= newest - window)
        .collect();
    if fresh.len() < OFFLINE_MIN_HOSTS || fresh.len() * 2 < hosts.len() {
        return false;
    }
    // Nothing answered since that round began.
    let began = fresh.iter().copied().min().unwrap_or(newest);
    !hosts
        .iter()
        .any(|h| h.last_answer.is_some_and(|t| t >= began))
}

fn docker_counts(p: &ProbeResult) -> Option<(usize, usize)> {
    match &p.docker {
        DockerState::Containers(list) if !list.is_empty() => {
            let ok = list
                .iter()
                .filter(|c| matches!(c.state, ContainerState::Running | ContainerState::Healthy))
                .count();
            Some((ok, list.len()))
        }
        _ => None,
    }
}

fn badge(coverage: Coverage, status: Option<HostStatus>) -> Badge {
    if coverage == Coverage::NotChecked {
        return Badge::NotChecked;
    }
    match status {
        None | Some(HostStatus::Unknown) => Badge::Unknown,
        Some(HostStatus::Up) if coverage == Coverage::Metrics => Badge::Online,
        Some(HostStatus::Up) => Badge::Reachable,
        Some(HostStatus::Down) => Badge::Down,
        Some(HostStatus::NeedsSignIn) => Badge::SignIn,
        Some(HostStatus::HostKeyChanged) => Badge::HostKeyChanged,
        Some(HostStatus::NotSupported) => Badge::NotSupported,
    }
}

fn is_online(b: Badge) -> bool {
    matches!(
        b,
        Badge::Online
            | Badge::Reachable
            | Badge::SignIn
            | Badge::HostKeyChanged
            | Badge::NotSupported
    )
}

/// Order of attention reasons: worst first.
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

fn critical(a: &Attention) -> bool {
    matches!(
        a,
        Attention::Down | Attention::HostKeyChanged | Attention::DiskHigh { critical: true, .. }
    )
}

/// The text of an attention line.
pub fn attention_text(a: &Attention, row: Option<&HostRow>) -> String {
    match a {
        Attention::Down => "Down".into(),
        Attention::CpuHigh => {
            let c = row.and_then(|r| r.cpu).map_or(90.0, |c| c.floor());
            format!("CPU {c:.0} % for 5 min")
        }
        Attention::MemHigh => match row.and_then(HostRow::mem_percent) {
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
            format!("container {name} {what}")
        }
        Attention::Job { name, exit } => match exit {
            Some(code) => format!("job {name} failed (exit {code})"),
            None => format!("job {name} failed"),
        },
        Attention::NeedsSignIn => "Sign in needed".into(),
        Attention::HostKeyChanged => "Host key changed".into(),
    }
}

/// Sort rank for [`HostSort::Status`]: down first, then attention, then
/// sign-in problems, then the rest; not checked last.
fn status_rank(r: &HostRow) -> u8 {
    match r.badge {
        Badge::Down => 0,
        Badge::HostKeyChanged => 1,
        _ if r.needs_attention() => 2,
        Badge::SignIn => 3,
        Badge::Unknown | Badge::LastKnown => 4,
        Badge::NotSupported => 5,
        Badge::Online | Badge::Reachable => 6,
        Badge::NotChecked => 7,
    }
}

fn sort_rows(rows: &mut [HostRow], sort: HostSort) {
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
        HostSort::Default => rows.sort_by_key(|r| r.order),
        HostSort::Name => rows.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.order.cmp(&b.order))
        }),
        HostSort::Status => rows.sort_by(|a, b| {
            status_rank(a)
                .cmp(&status_rank(b))
                .then(a.order.cmp(&b.order))
        }),
        HostSort::Cpu => rows.sort_by(|a, b| desc(a.cpu, b.cpu).then(a.order.cmp(&b.order))),
        HostSort::Memory => {
            rows.sort_by(|a, b| desc(a.mem_percent(), b.mem_percent()).then(a.order.cmp(&b.order)))
        }
        HostSort::Disk => rows
            .sort_by(|a, b| desc(a.disk_percent(), b.disk_percent()).then(a.order.cmp(&b.order))),
        HostSort::Fullest => rows.sort_by(|a, b| {
            desc(
                a.disk_worst.as_ref().map(|d| d.1),
                b.disk_worst.as_ref().map(|d| d.1),
            )
            .then(a.order.cmp(&b.order))
        }),
    }
}

fn matches(r: &HostRow, filter: &Filter, needle: &str) -> bool {
    if filter.attention_only && !r.needs_attention() {
        return false;
    }
    needle.is_empty()
        || r.name.to_lowercase().contains(needle)
        || r.address.to_lowercase().contains(needle)
}

/// Builds the model from samples in any order (grouped and sorted here).
/// See the module docs for the rules.
pub fn build_with(
    scope: &Scope,
    hosts: &[HostView],
    samples: &[HostSample],
    activity: &[Activity],
    now_ms: i64,
    opts: &Options,
) -> DashboardModel {
    let wanted: HashSet<HostId> = hosts.iter().map(|h| h.host).collect();
    let mut by_host: HashMap<HostId, Vec<HostSample>> = HashMap::with_capacity(wanted.len());
    for s in samples {
        if wanted.contains(&s.host) {
            by_host.entry(s.host).or_default().push(s.clone());
        }
    }
    for v in by_host.values_mut() {
        v.sort_by_key(|s| s.at_ms);
    }
    build_from_history(scope, hosts, &by_host, activity, now_ms, opts)
}

/// Builds the model from each host's history, oldest first (as
/// [`push_history`] keeps it), without copying it.
///
/// `hosts` are the hosts of every unlocked workspace, so the offline rule
/// sees them all; only those in `scope` get rows and count in the summary.
pub fn build_from_history(
    scope: &Scope,
    hosts: &[HostView],
    history: &HashMap<HostId, Vec<HostSample>>,
    activity: &[Activity],
    now_ms: i64,
    opts: &Options,
) -> DashboardModel {
    build_from_history_with(
        scope,
        hosts,
        history,
        &HashMap::new(),
        activity,
        now_ms,
        opts,
    )
}

/// [`build_from_history`] where a host in `verdicts` takes those alerts as
/// they are, instead of working them out from its history. The phone has
/// one stored sample per host, too few for the rules that need minutes of
/// readings (CPU high), so it passes what the server already decided.
pub fn build_from_history_with(
    scope: &Scope,
    hosts: &[HostView],
    history: &HashMap<HostId, Vec<HostSample>>,
    verdicts: &HashMap<HostId, Vec<Attention>>,
    activity: &[Activity],
    now_ms: i64,
    opts: &Options,
) -> DashboardModel {
    let empty: Vec<HostSample> = Vec::new();
    let history_of = |h: &HostView| -> &[HostSample] {
        if h.coverage == Coverage::NotChecked {
            &empty
        } else {
            history.get(&h.host).unwrap_or(&empty)
        }
    };

    let live: Vec<Liveness> = hosts
        .iter()
        .filter_map(|h| Liveness::of(history_of(h)))
        .collect();
    let offline = device_offline(&live, now_ms, opts.limits);

    let all_in_scope: Vec<(usize, &HostView)> = hosts
        .iter()
        .enumerate()
        .filter(|(_, h)| scope.contains(h.workspace))
        .collect();
    // The same machine in several workspaces of the scope: one row, the
    // first in order, naming the others (#59).
    let mut also: HashMap<HostId, (HostId, Vec<String>)> = HashMap::new();
    let mut in_scope: Vec<(usize, &HostView)> = Vec::with_capacity(all_in_scope.len());
    for (i, h) in all_in_scope {
        let machine = h.same_as.unwrap_or(h.host);
        match also.get_mut(&machine) {
            Some((_, names)) => {
                if !names.contains(&h.workspace_name) {
                    names.push(h.workspace_name.clone());
                }
            }
            None => {
                also.insert(machine, (h.host, Vec::new()));
                in_scope.push((i, h));
            }
        }
    }
    let also_in: HashMap<HostId, Vec<String>> = also.into_values().collect();

    let mut rows: Vec<HostRow> = Vec::with_capacity(in_scope.len());
    for (order, h) in &in_scope {
        let history = history_of(h);
        let mut s = shown(history);
        let mut last_known = false;
        if offline && s.confirmed_down {
            // The last known state, not N Down alerts: the last reachable
            // sample, or the figures the run of Down samples carries.
            last_known = true;
            s = match last_reachable(history) {
                Some(last) => Shown {
                    sample: Some(last),
                    status: Some(last.status),
                    confirmed_down: false,
                },
                None => Shown {
                    sample: streak_start(history),
                    status: Some(HostStatus::Down),
                    confirmed_down: false,
                },
            };
        }
        let status = s.status;
        // A host that gives no metrics (a switch CLI, a refused command…)
        // is shown like an up/down-only host.
        let issue = s.sample.and_then(|x| x.metrics_issue());
        let coverage = match (h.coverage, issue) {
            (Coverage::Metrics, Some(_)) => Coverage::StatusOnly,
            (c, _) => c,
        };
        let b = if last_known {
            Badge::LastKnown
        } else {
            badge(coverage, status)
        };
        let figures = (b == Badge::Online
            || (b == Badge::LastKnown && coverage == Coverage::Metrics))
            .then(|| s.sample.and_then(|x| x.probe.as_ref()))
            .flatten();
        let mut row = HostRow {
            host: h.host,
            workspace: h.workspace,
            name: h.name.clone(),
            address: h.address.clone(),
            protocol: h.protocol,
            coverage,
            status: status.unwrap_or(HostStatus::Unknown),
            badge: b,
            cpu: figures.and_then(|p| p.cpu_percent),
            mem: figures.and_then(|p| p.mem.as_ref().map(|m| (m.used_kib, m.total_kib))),
            disk_total: figures.and_then(|p| {
                let (used, total) = p.disks.iter().fold((0u64, 0u64), |(u, t), d| {
                    (u.saturating_add(d.used_kib), t.saturating_add(d.total_kib))
                });
                (total > 0).then_some((used, total))
            }),
            // An ignored mount (a read-only /rom) is not the host's fullest
            // disk: no full ring, no disk sort, no alert. The host's main
            // mount, when set and reported, is the ring instead.
            disk_worst: figures.and_then(|p| {
                ring_disk_in(
                    &p.disks,
                    &p.watched,
                    &h.ignore_mounts,
                    h.main_mount.as_deref(),
                )
            }),
            docker: figures.and_then(docker_counts),
            uptime: figures.and_then(|p| p.uptime_secs),
            load: figures.and_then(|p| p.load),
            rtt_ms: (is_online(b))
                .then(|| s.sample.and_then(|x| x.rtt_ms))
                .flatten(),
            age: s.sample.and_then(|x| {
                let age = now_ms - x.at_ms;
                (age >= opts.fresh_ms || last_known)
                    .then(|| Duration::from_millis(age.max(0) as u64))
            }),
            also_in: also_in
                .get(&h.host)
                .map(|names| {
                    names
                        .iter()
                        .filter(|n| **n != h.workspace_name)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            attention: Vec::new(),
            issue: issue.filter(|_| h.coverage == Coverage::Metrics),
            from_server: !last_known
                && s.sample
                    .is_some_and(|x| x.source == opnterm_metrics::SampleSource::Server),
            order: *order,
        };
        if coverage != Coverage::NotChecked
            && !last_known
            && let Some(sample) = s.sample
        {
            row.attention = if s.confirmed_down {
                vec![Attention::Down]
            } else if status != Some(HostStatus::Down) {
                // `attention_in` itself only looks at earlier samples. With
                // metrics off (or unreadable) only up/down is checked.
                let scope = AlertScope {
                    probe: coverage == Coverage::Metrics,
                    ignore_mounts: &h.ignore_mounts,
                    containers: h.container_alerts,
                    jobs: h.job_alerts,
                    main_mount: h.main_mount.as_deref(),
                };
                match verdicts.get(&h.host) {
                    Some(v) => v.clone(),
                    None => attention_in(sample, history, now_ms, &scope),
                }
                .into_iter()
                .filter(|a| !matches!(a, Attention::Down))
                .collect()
            } else {
                Vec::new()
            };
        }
        rows.push(row);
    }

    let mut summary = Summary {
        online: rows.iter().filter(|r| is_online(r.badge)).count(),
        total: rows.len(),
        attention: rows.iter().filter(|r| r.needs_attention()).count(),
        sync: Vec::new(),
        last_update_ms: in_scope
            .iter()
            .filter_map(|(_, h)| history_of(h).last().map(|s| s.at_ms))
            .max(),
        offline,
    };
    if offline {
        summary.online = 0;
    }

    let mut attention_rows: Vec<AttentionRow> = rows
        .iter()
        .flat_map(|r| {
            r.attention.iter().map(move |a| AttentionRow {
                host: r.host,
                name: r.name.clone(),
                kind: a.clone(),
                text: attention_text(a, Some(r)),
                critical: critical(a),
            })
        })
        .collect();
    attention_rows.sort_by(|a, b| {
        severity(&a.kind)
            .cmp(&severity(&b.kind))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    // Groups, in sidebar order of their first host.
    // Folders of several workspaces may share a name: say whose.
    let several = in_scope
        .iter()
        .any(|(_, h)| h.workspace != in_scope[0].1.workspace);
    let group_of = |h: &HostView| -> (String, String) {
        match opts.grouping {
            Grouping::Folder => match h.folder {
                Some(f) if several => (
                    format!("f:{}", f.0),
                    format!("{} / {}", h.workspace_name, h.folder_path),
                ),
                Some(f) => (format!("f:{}", f.0), h.folder_path.clone()),
                None => (format!("w:{}", h.workspace.0), h.workspace_name.clone()),
            },
            Grouping::Workspace => (format!("w:{}", h.workspace.0), h.workspace_name.clone()),
            Grouping::None => ("all".into(), String::new()),
        }
    };
    let mut groups: Vec<HostGroup> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let needle = opts.filter.text.trim().to_lowercase();
    for ((_, h), row) in in_scope.iter().zip(rows) {
        let (key, title) = group_of(h);
        let i = *index.entry(key.clone()).or_insert_with(|| {
            groups.push(HostGroup {
                collapsed: opts.folds.is_collapsed(&key),
                key,
                title,
                online: 0,
                total: 0,
                down: 0,
                attention: 0,
                rows: Vec::new(),
            });
            groups.len() - 1
        });
        let g = &mut groups[i];
        g.total += 1;
        if is_online(row.badge) && !offline {
            g.online += 1;
        }
        if row.badge == Badge::Down && !offline {
            g.down += 1;
        }
        if row.needs_attention() {
            g.attention += 1;
        }
        if matches(&row, &opts.filter, &needle) {
            g.rows.push(row);
        }
    }
    groups.retain(|g| !g.rows.is_empty());
    for g in &mut groups {
        sort_rows(&mut g.rows, opts.sort);
    }
    let flat: Vec<HostRow> = groups.iter().flat_map(|g| g.rows.iter().cloned()).collect();

    let names: HashMap<HostId, &str> = hosts.iter().map(|h| (h.host, h.name.as_str())).collect();
    let activity_rows = activity
        .iter()
        .filter(|a| a.workspace.is_none_or(|w| scope.contains(w)))
        .filter_map(|a| {
            let name = a
                .host
                .map(|h| names.get(&h).copied().unwrap_or("A removed host"));
            activity_text(&a.kind, name, a.detail.as_deref()).map(|text| ActivityRow {
                at_ms: a.at_ms,
                host: a.host,
                text,
                when: age_text(Duration::from_millis((now_ms - a.at_ms).max(0) as u64)),
            })
        })
        .take(ACTIVITY_SHOWN)
        .collect();

    let checked_any = in_scope
        .iter()
        .any(|(_, h)| h.coverage == Coverage::Metrics);
    DashboardModel {
        scope: scope.name.clone(),
        no_hosts: summary.total == 0,
        all_metrics_off: summary.total > 0 && !checked_any,
        summary,
        attention: attention_rows,
        hosts: flat,
        groups,
        activity: activity_rows,
    }
}

/// The text of an activity entry; `None` for kinds this version does not
/// know.
fn activity_text(kind: &str, host: Option<&str>, detail: Option<&str>) -> Option<String> {
    let h = host.unwrap_or("A host");
    let text = match kind {
        "host_down" => format!("{h} went down"),
        "host_up" => format!("{h} is back up"),
        "hosts_down" => match detail {
            Some(n) => format!("{n} hosts went down"),
            None => "Several hosts went down".into(),
        },
        "hosts_up" => match detail {
            Some(n) => format!("{n} hosts are back up"),
            None => "Several hosts are back up".into(),
        },
        "connected" if detail == Some("Files") => format!("Opened files on {h}"),
        "disconnected" if detail == Some("Files") => format!("Closed files on {h}"),
        "connected" => format!("Connected to {h}"),
        "disconnected" => format!("Disconnected from {h}"),
        "transfer" => format!("File transfer with {h} finished"),
        _ => return None,
    };
    Some(text)
}

/// "just now", "3 min ago", "2 h ago", "yesterday", "5 days ago".
pub fn age_text(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        86_400..172_800 => "yesterday".into(),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// KiB as GiB (or TiB from 1024 GiB), one decimal: "7.8 GiB", "1.5 TiB".
pub fn bytes_text(kib: u64) -> String {
    let gib = kib as f64 / (1024.0 * 1024.0);
    if gib >= 1024.0 {
        format!("{:.1} TiB", gib / 1024.0)
    } else {
        format!("{gib:.1} GiB")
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

/// Keeps a host's sample history for the thresholds: newest last, at most
/// [`HISTORY_MAX`], nothing older than [`HISTORY_MS`] before the newest,
/// except the two newest (for the two-failures rule) and the newest
/// reachable one (the last known state offline).
pub fn push_history(history: &mut Vec<HostSample>, sample: HostSample) {
    if history
        .last()
        .is_some_and(|l| l.at_ms == sample.at_ms && *l == sample)
    {
        return;
    }
    let pos = history.partition_point(|s| s.at_ms <= sample.at_ms);
    history.insert(pos, sample);
    let newest = history.last().map_or(0, |s| s.at_ms);
    let keep_from = history
        .iter()
        .position(|s| s.at_ms >= newest - HISTORY_MS)
        .unwrap_or(0)
        .max(history.len().saturating_sub(HISTORY_MAX))
        .min(history.len().saturating_sub(2));
    // The newest reachable sample is kept whatever its age (offline, it is
    // the host's last known state); with none, the first Down sample (when
    // the host went down, and the figures it carried).
    let reachable = history
        .iter()
        .rposition(|s| s.status != HostStatus::Down)
        .or((!history.is_empty()).then_some(0))
        .filter(|i| *i < keep_from)
        .map(|i| history[i].clone());
    history.drain(..keep_from);
    if let Some(r) = reachable {
        history.insert(0, r);
        if history.len() > HISTORY_MAX {
            history.remove(1);
        }
    }
    // Older samples only matter for their status and CPU reading: drop
    // the rest, so copying the history stays cheap.
    // The newest reachable sample stays whole too: offline, it is the last
    // known state.
    let full_from = history.len().saturating_sub(2);
    let reachable = history[..full_from]
        .iter()
        .rposition(|s| s.status != HostStatus::Down);
    for (i, s) in history[..full_from].iter_mut().enumerate() {
        if Some(i) == reachable {
            continue;
        }
        if let Some(p) = &mut s.probe
            && (p.os.is_some() || !p.disks.is_empty() || p.mem.is_some())
        {
            *p = ProbeResult {
                cpu_percent: p.cpu_percent,
                ..ProbeResult::default()
            };
        }
    }
}

/// Adds a sample read from the device store. A stored Down sample is the
/// host's confirmed state (the collector loads it so too), so it goes in
/// twice: the two-failures rule then shows it as Down.
pub fn seed_history(history: &mut Vec<HostSample>, stored: HostSample) {
    if stored.status == HostStatus::Down && history.is_empty() {
        let mut before = stored.clone();
        before.at_ms -= 1;
        history.push(before);
    }
    push_history(history, stored);
}

// --- Building the inputs from the app's data ---------------------------

/// The scope for the sidebar's switcher choice, over the unlocked
/// workspaces.
pub fn scope_of(data: &AppData, scope: SidebarScope) -> Scope {
    let name = match scope {
        SidebarScope::All => "All workspaces".to_string(),
        SidebarScope::Local => "Local".to_string(),
        SidebarScope::Account(a) => data.account(a).map_or_else(
            || "All workspaces".to_string(),
            |a| format!("{} \u{b7} {}", a.email, server_host(&a.url)),
        ),
    };
    // An account no longer on this computer falls back to everything.
    let scope = match scope {
        SidebarScope::Account(a) if data.account(a).is_none() => SidebarScope::All,
        s => s,
    };
    let workspaces = data
        .workspaces()
        .iter()
        .filter(|w| data.is_unlocked(w.id))
        .filter(|w| match scope {
            SidebarScope::All => true,
            SidebarScope::Local => matches!(w.kind, WorkspaceKind::Local),
            SidebarScope::Account(a) => data.account_of(w.id) == Some(a),
        })
        .map(|w| w.id)
        .collect();
    Scope { name, workspaces }
}

/// What the app checks of `host` (as the collector runner decides it).
pub fn coverage_of(
    host: &opnterm_core::model::Host,
    snap: &WorkspaceSnapshot,
    ws: &opnterm_core::model::Workspace,
) -> Coverage {
    if host.protocol == Protocol::Serial || host.effective_port().is_none() {
        return Coverage::NotChecked;
    }
    let settings = effective(host, snap, ws);
    let metrics = settings.metrics.value;
    let routed = matches!(host.protocol, Protocol::Ssh | Protocol::Telnet)
        && (settings.proxy_command.value.is_some()
            || !matches!(jump_hops(host, snap, ws), Ok(j) if j.is_empty()));
    match (host.protocol, routed, metrics) {
        (Protocol::Ssh, _, true) => Coverage::Metrics,
        (Protocol::Ssh, false, false) => Coverage::StatusOnly,
        (_, true, _) => Coverage::NotChecked,
        _ => Coverage::StatusOnly,
    }
}

/// Every host of the unlocked workspaces in `scope`, in sidebar order
/// (workspaces of one account together, folders before hosts, nested
/// folders as "Parent / Child").
pub fn host_views(data: &AppData, scope: &Scope) -> Vec<HostView> {
    let mut out = Vec::new();
    // The workspaces of an account stay together, where it first appears.
    let mut order: Vec<&opnterm_core::model::Workspace> = Vec::new();
    for w in data.workspaces() {
        if order.iter().any(|o| o.id == w.id) {
            continue;
        }
        order.push(w);
        if let Some(a) = data.account_of(w.id) {
            for o in data.workspaces() {
                if o.id != w.id && data.account_of(o.id) == Some(a) {
                    order.push(o);
                }
            }
        }
    }
    for w in order {
        if !scope.contains(w.id) {
            continue;
        }
        let Some(snap) = data.snapshot(w.id) else {
            continue;
        };
        let mut seen = HashSet::new();
        walk(
            snap,
            w,
            None,
            opnterm_core::model::SortMode::Custom,
            String::new(),
            &mut seen,
            &mut out,
        );
    }
    link_same_machines(data, &mut out);
    out
}

/// Sets `same_as` on each host that is a machine already listed from
/// another workspace (#59): same address, port, user and route.
fn link_same_machines(data: &AppData, views: &mut [HostView]) {
    use opnterm_core::same_machine::{Space, machine_key, twins};
    let keyed: Vec<_> = views
        .iter()
        .filter_map(|v| {
            let w = data.workspace(v.workspace)?;
            let snap = data.snapshot(v.workspace)?;
            let h = snap.hosts.iter().find(|h| h.id == v.host)?;
            let space = Space {
                workspace: w,
                folders: &snap.folders,
                hosts: &snap.hosts,
                credentials: &snap.credentials,
            };
            Some((v.host, v.workspace, machine_key(&space, h)))
        })
        .collect();
    let t = twins(keyed);
    for v in views {
        v.same_as = t.get(&v.host).copied();
    }
}

fn walk(
    snap: &WorkspaceSnapshot,
    ws: &opnterm_core::model::Workspace,
    parent: Option<FolderId>,
    mode: opnterm_core::model::SortMode,
    path: String,
    seen: &mut HashSet<FolderId>,
    out: &mut Vec<HostView>,
) {
    for node in sorted_children(&snap.folders, &snap.hosts, parent, mode) {
        match node {
            NodeRef::Folder(fid) => {
                if !seen.insert(fid) {
                    continue;
                }
                let Some(f) = snap.folders.iter().find(|f| f.id == fid) else {
                    continue;
                };
                let p = if path.is_empty() {
                    f.name.clone()
                } else {
                    format!("{path} / {}", f.name)
                };
                walk(snap, ws, Some(fid), f.sort_mode, p, seen, out);
            }
            NodeRef::Host(hid) => {
                let Some(h) = snap.hosts.iter().find(|h| h.id == hid) else {
                    continue;
                };
                let scope = opnterm_core::inherit::monitor_scope(h, &snap.folders, &ws.defaults);
                out.push(HostView {
                    host: h.id,
                    workspace: ws.id,
                    workspace_name: ws.name.clone(),
                    folder: h.folder,
                    folder_path: path.clone(),
                    name: h.name.clone(),
                    address: h.address.clone(),
                    protocol: h.protocol,
                    coverage: coverage_of(h, snap, ws),
                    ignore_mounts: scope.ignore_mounts,
                    container_alerts: scope.containers,
                    job_alerts: scope.job_alerts,
                    main_mount: scope.main_mount,
                    same_as: None,
                    also_in: Vec::new(),
                });
            }
        }
    }
}

// --- Settings -----------------------------------------------------------

/// Settings → General → "On start, open".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartScreen {
    #[default]
    Dashboard,
    /// The tabs and panes that were open when the app closed (#147).
    LastTabs,
    LocalShell,
    Nothing,
}

impl StartScreen {
    pub const ALL: [StartScreen; 4] = [
        StartScreen::Dashboard,
        StartScreen::LastTabs,
        StartScreen::LocalShell,
        StartScreen::Nothing,
    ];

    pub fn key(self) -> &'static str {
        match self {
            StartScreen::Dashboard => "dashboard",
            StartScreen::LastTabs => "last-tabs",
            StartScreen::LocalShell => "local-shell",
            StartScreen::Nothing => "nothing",
        }
    }

    pub fn from_key(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == s)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            StartScreen::Dashboard => "Dashboard",
            StartScreen::LastTabs => "Where I left off",
            StartScreen::LocalShell => "Local shell",
            StartScreen::Nothing => "Nothing",
        }
    }
}

/// Settings → Dashboard, and the list's choices remembered per device.
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardPrefs {
    pub limits: Limits,
    pub compact: bool,
    pub grouping: Grouping,
    pub sort: HostSort,
    pub attention_only: bool,
    /// How groups start, and the groups opened or collapsed by hand.
    pub folds: Folds,
    /// Blocks, List or Attention first. Per device.
    pub view: DashboardView,
}

impl Default for DashboardPrefs {
    fn default() -> Self {
        DashboardPrefs {
            limits: Limits::default(),
            compact: false,
            grouping: Grouping::Folder,
            sort: HostSort::Default,
            attention_only: false,
            folds: Folds::default(),
            view: DashboardView::default(),
        }
    }
}

impl DashboardPrefs {
    /// Reads the `dashboard` object of the settings file leniently: a
    /// missing or invalid field keeps its default; limits are clamped.
    pub fn from_json(v: Option<&Value>) -> Self {
        let d = DashboardPrefs::default();
        let Some(o) = v.and_then(Value::as_object) else {
            return d;
        };
        let num = |k: &str, def: u32| {
            o.get(k)
                .and_then(Value::as_u64)
                .map_or(def, |n| n.min(u64::from(u32::MAX)) as u32)
        };
        let flag = |k: &str, def: bool| o.get(k).and_then(Value::as_bool).unwrap_or(def);
        let limits = Limits {
            status_interval_s: num("status_interval_s", d.limits.status_interval_s),
            metrics_interval_s: num("metrics_interval_s", d.limits.metrics_interval_s),
            status_parallel: num("status_parallel", u32::from(d.limits.status_parallel)).min(255)
                as u8,
            metrics_parallel: num("metrics_parallel", u32::from(d.limits.metrics_parallel)).min(255)
                as u8,
        }
        .clamped();
        DashboardPrefs {
            limits,
            compact: flag("compact", d.compact),
            grouping: o
                .get("group_by")
                .and_then(Value::as_str)
                .map_or(d.grouping, Grouping::from_key),
            sort: o
                .get("sort")
                .and_then(Value::as_str)
                .map_or(d.sort, HostSort::from_key),
            attention_only: flag("attention_only", d.attention_only),
            folds: Folds {
                start_collapsed: o.get("groups_start").and_then(Value::as_str) == Some("collapsed"),
                collapsed: keys(o.get("collapsed")),
                expanded: keys(o.get("expanded")),
            },
            view: o
                .get("view")
                .and_then(Value::as_str)
                .map_or(d.view, DashboardView::from_key),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "status_interval_s": self.limits.status_interval_s,
            "metrics_interval_s": self.limits.metrics_interval_s,
            "status_parallel": self.limits.status_parallel,
            "metrics_parallel": self.limits.metrics_parallel,
            "compact": self.compact,
            "group_by": self.grouping.key(),
            "sort": self.sort.key(),
            "attention_only": self.attention_only,
            "groups_start": if self.folds.start_collapsed { "collapsed" } else { "open" },
            "collapsed": self.folds.collapsed,
            "expanded": self.folds.expanded,
            "view": self.view.key(),
        })
    }
}

/// How the Dashboard draws its hosts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DashboardView {
    /// Host cards with CPU, MEM and DISK rings.
    #[default]
    Blocks,
    /// The table.
    List,
    /// The hosts that need attention first, then the rest.
    Attention,
}

impl DashboardView {
    pub const ALL: [DashboardView; 3] = [
        DashboardView::Blocks,
        DashboardView::List,
        DashboardView::Attention,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DashboardView::Blocks => "Blocks",
            DashboardView::List => "List",
            DashboardView::Attention => "Attention first",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            DashboardView::Blocks => "blocks",
            DashboardView::List => "list",
            DashboardView::Attention => "attention",
        }
    }

    /// Also reads the web's old layout keys: `cards` is Blocks and `table`
    /// is List. Anything else is Blocks.
    pub fn from_key(s: &str) -> Self {
        match s {
            "list" | "table" => DashboardView::List,
            "attention" => DashboardView::Attention,
            _ => DashboardView::Blocks,
        }
    }
}

/// One ring of a host card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ring {
    /// "CPU", "MEM" or "DISK".
    pub label: &'static str,
    /// Whole percent, floored; `None` while the host has no figure (the
    /// ring is empty and shows "—", never 0 %).
    pub percent: Option<u8>,
}

/// What a host card in the Blocks view shows.
#[derive(Clone, Debug, PartialEq)]
pub struct HostCard {
    pub host: HostId,
    pub name: String,
    pub address: String,
    /// CPU, MEM, DISK. DISK is the fullest mount that is not ignored.
    pub rings: [Ring; 3],
    /// "Up", "Not answering", or the host's worst reason to look
    /// ("Disk full", "Memory high"…).
    pub status_text: String,
    pub attention: bool,
    /// "Docker N": the containers that are up.
    pub docker_text: Option<String>,
    /// "11d", "5h", "20m".
    pub uptime_text: Option<String>,
    pub actions: Vec<HostAction>,
    /// The host's quick actions, as chips on the card (set by the caller
    /// from the host's settings).
    pub quick: Vec<opnterm_core::model::QuickAction>,
}

fn ring_percent(v: f32) -> u8 {
    v.floor().clamp(0.0, 100.0) as u8
}

fn short_status(a: &Attention) -> &'static str {
    match a {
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
}

/// The card of one host row. `actions` come from
/// `opnterm_core::main_layout::card_actions`.
pub fn host_card(row: &HostRow, actions: Vec<HostAction>) -> HostCard {
    let status_text = if row.badge == Badge::Down || row.attention.contains(&Attention::Down) {
        "Not answering".to_string()
    } else if let Some(a) = row.attention.iter().min_by_key(|a| severity(a)) {
        short_status(a).to_string()
    } else {
        match row.badge {
            Badge::Online | Badge::Reachable | Badge::NotSupported => "Up".to_string(),
            b => b.text().to_string(),
        }
    };
    let uptime_text = row.uptime.map(|s| match s {
        86_400.. => format!("{}d", s / 86_400),
        3600.. => format!("{}h", s / 3600),
        _ => format!("{}m", s / 60),
    });
    HostCard {
        host: row.host,
        name: row.name.clone(),
        address: row.address.clone(),
        rings: [
            Ring {
                label: "CPU",
                percent: row.cpu.map(ring_percent),
            },
            Ring {
                label: "MEM",
                percent: row.mem_percent(),
            },
            Ring {
                label: "DISK",
                percent: row.disk_worst.as_ref().map(|d| d.1),
            },
        ],
        status_text,
        attention: row.needs_attention(),
        docker_text: row.docker.map(|(up, _)| format!("Docker {up}")),
        uptime_text,
        actions,
        quick: Vec::new(),
    }
}

/// "Attention first": the hosts that need attention, most urgent first
/// (the Status sort), then the groups without those hosts. Groups left
/// empty are dropped.
pub fn attention_first(model: &DashboardModel) -> (Vec<HostRow>, Vec<HostGroup>) {
    let mut urgent: Vec<HostRow> = model
        .groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .filter(|r| r.needs_attention())
        .cloned()
        .collect();
    sort_rows(&mut urgent, HostSort::Status);
    let groups = model
        .groups
        .iter()
        .filter_map(|g| {
            let mut g = g.clone();
            g.rows.retain(|r| !r.needs_attention());
            (!g.rows.is_empty()).then_some(g)
        })
        .collect();
    (urgent, groups)
}

/// "14 / 16 hosts online · 4 need attention · 12 s since last update".
pub fn summary_line(s: &Summary, since: Option<Duration>) -> String {
    let verb = if s.attention == 1 { "needs" } else { "need" };
    let mut out = format!(
        "{} / {} hosts online \u{b7} {} {verb} attention",
        s.online, s.total, s.attention
    );
    if let Some(d) = since {
        let secs = d.as_secs();
        let ago = match secs {
            0..60 => format!("{secs} s"),
            60..3600 => format!("{} min", secs / 60),
            _ => format!("{} h", secs / 3600),
        };
        out.push_str(&format!(" \u{b7} {ago} since last update"));
    }
    out
}

/// One entry of the Dashboard's View menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMenuItem {
    View(DashboardView),
    Group(Grouping),
    Sort(HostSort),
    Compact(bool),
    StartCollapsed(bool),
    CollapseAll,
    ExpandAll,
    Columns,
}

/// The View menu, in order: the views, Group by, Sort by, Compact rows,
/// Start groups collapsed, Collapse all, Expand all, Columns…. The
/// flag says which entry is checked now. `Compact` and `StartCollapsed`
/// carry the value choosing them would set.
pub fn view_menu(prefs: &DashboardPrefs) -> Vec<(ViewMenuItem, bool)> {
    let mut out = Vec::new();
    out.extend(
        DashboardView::ALL
            .into_iter()
            .map(|v| (ViewMenuItem::View(v), v == prefs.view)),
    );
    out.extend(
        Grouping::ALL
            .into_iter()
            .map(|g| (ViewMenuItem::Group(g), g == prefs.grouping)),
    );
    out.extend(
        HostSort::ALL
            .into_iter()
            .map(|s| (ViewMenuItem::Sort(s), s == prefs.sort)),
    );
    out.push((ViewMenuItem::Compact(!prefs.compact), prefs.compact));
    out.push((
        ViewMenuItem::StartCollapsed(!prefs.folds.start_collapsed),
        prefs.folds.start_collapsed,
    ));
    out.push((ViewMenuItem::CollapseAll, false));
    out.push((ViewMenuItem::ExpandAll, false));
    out.push((ViewMenuItem::Columns, false));
    out
}

/// Group keys from a saved list: strings no longer than a key may be, at
/// most [`MAX_FOLDS`].
fn keys(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|s| s.len() <= MAX_FOLD_KEY)
                .take(MAX_FOLDS)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_clamp() {
        let p = DashboardPrefs {
            compact: true,
            grouping: Grouping::Workspace,
            sort: HostSort::Disk,
            folds: Folds {
                start_collapsed: true,
                collapsed: vec!["f:x".into()],
                expanded: vec!["w:y".into()],
            },
            ..Default::default()
        };
        assert_eq!(DashboardPrefs::from_json(Some(&p.to_json())), p);
        let wild = json!({"status_interval_s": 1, "metrics_parallel": 900, "group_by": 3});
        let r = DashboardPrefs::from_json(Some(&wild));
        assert_eq!(r.limits.status_interval_s, 10);
        assert_eq!(r.limits.metrics_parallel, 16);
        assert_eq!(r.grouping, Grouping::Folder);
        assert_eq!(
            StartScreen::from_key("local-shell"),
            StartScreen::LocalShell
        );
        assert_eq!(StartScreen::from_key("??"), StartScreen::Dashboard);
    }

    fn s(at: i64, status: HostStatus) -> HostSample {
        HostSample {
            refused: false,
            host: HostId(uuid::Uuid::nil()),
            at_ms: at,
            source: opnterm_metrics::SampleSource::App,
            status,
            rtt_ms: None,
            probe: None,
            issue: None,
        }
    }

    #[test]
    fn history_is_bounded() {
        let mut h = Vec::new();
        for i in 0..200 {
            push_history(&mut h, s(i * 1000, HostStatus::Up));
        }
        assert!(h.len() <= HISTORY_MAX);
        assert_eq!(h.last().unwrap().at_ms, 199_000);
        // Old samples go, but the two newest always stay.
        let mut h = vec![s(0, HostStatus::Up)];
        push_history(&mut h, s(HISTORY_MS * 10, HostStatus::Down));
        assert_eq!(h.len(), 2);
        // Out of order arrivals are sorted in.
        push_history(&mut h, s(HISTORY_MS * 10 - 5, HostStatus::Up));
        assert_eq!(h.last().unwrap().status, HostStatus::Down);
    }

    #[test]
    fn server_samples_fill_in_when_the_app_does_not_check() {
        use opnterm_metrics::{HostSample, HostStatus, SampleSource};
        let at = |at_ms, source| HostSample {
            host: HostId::new(),
            at_ms,
            source,
            status: HostStatus::Up,
            rtt_ms: None,
            probe: None,
            refused: false,
            issue: None,
        };
        let now = 10_000_000;
        let server = at(now - 1000, SampleSource::Server);
        assert!(use_server_sample(None, &server, now));
        // The app checked a minute ago: its own sample stays.
        let own = at(now - 60_000, SampleSource::App);
        assert!(!use_server_sample(Some(&own), &server, now));
        // Not for a while: the server's newer one is shown.
        let old = at(now - OWN_SAMPLE_WINS_MS - 1, SampleSource::App);
        assert!(use_server_sample(Some(&old), &server, now));
        // Server samples replace older server samples, never newer ones.
        let shown = at(now - 30_000, SampleSource::Server);
        assert!(use_server_sample(Some(&shown), &server, now));
        assert!(!use_server_sample(Some(&server), &shown, now));
    }

    /// #98: a host that runs on the server, checked from outside its
    /// network: the app's Down gives way to the server's recent Up.
    #[test]
    fn the_server_vouches_for_a_host_the_app_cannot_reach() {
        use opnterm_metrics::{HostSample, HostStatus, SampleSource};
        let at = |at_ms, source, status| HostSample {
            host: HostId::new(),
            at_ms,
            source,
            status,
            rtt_ms: None,
            probe: None,
            refused: false,
            issue: None,
        };
        let now = 10_000_000;
        let down = at(now, SampleSource::App, HostStatus::Down);
        let up = at(now - 60_000, SampleSource::Server, HostStatus::Up);
        assert!(server_vouches(&down, Some(&up), now));
        // Nothing to go on: no sample, an old one, or the server can't
        // reach it either.
        assert!(!server_vouches(&down, None, now));
        let old = at(
            now - SERVER_VOUCHES_MS - 1,
            SampleSource::Server,
            HostStatus::Up,
        );
        assert!(!server_vouches(&down, Some(&old), now));
        let server_down = at(now - 1000, SampleSource::Server, HostStatus::Down);
        assert!(!server_vouches(&down, Some(&server_down), now));
        // The app reached it: its own sample stays.
        let own_up = at(now, SampleSource::App, HostStatus::Up);
        assert!(!server_vouches(&own_up, Some(&up), now));
    }
}
