// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs the Dashboard's checks: the [`Collector`] (in `opnterm-state`)
//! says which host to check when; this runs the checks on the app's tokio
//! runtime and handles their results here, on the UI thread.
//!
//! - **Up/down:** an SSH host with a kept connection (below) is up while
//!   that connection is alive, so no bare connection is opened to it (sshd
//!   logs those, and sshguard or fail2ban may ban the computer for them).
//!   Other hosts: a TCP connection to the host's port (3 s timeout). A Down
//!   host is checked again every interval: that is cheap, so it does not
//!   back off.
//! - **Routed hosts** (SSH or Telnet through jump hosts or a proxy command)
//!   cannot be checked with a direct connection, which would test the
//!   wrong path. Their kept SSH connection says they are up; with "Collect
//!   metrics" on, the probe decides (a probe that cannot reach the host
//!   counts as Down). A routed Telnet host, or a routed SSH host with
//!   metrics off, gets no sample: the Dashboard shows it as not checked.
//!   RDP and VNC are never routed (terminals do not route them) and are
//!   checked directly.
//! - **Metrics:** signs in exactly as a terminal would (`open_client` with
//!   the host's route, jump hosts and trusted host keys), but with
//!   [`NeverPrompt`]: nothing is ever asked and no new host key is trusted
//!   or saved. Then runs [`PROBE_COMMAND`] (10 s timeout). The connection
//!   is kept for the next probe while the workspace is unlocked.
//! - **No repeated failed sign-ins:** a probe that needs the user (a wrong
//!   or missing password, an unknown key) or finds a changed host key
//!   parks the host's metrics in the [`Collector`]. It is unparked when
//!   anything about reaching the host changes (its address, credential,
//!   password or key, jump hosts, proxy command, algorithms or trusted
//!   keys), or at the next unlock. A broken jump host setup is parked the
//!   same way and shown as not supported.
//! - **Hosts without metrics:** a host that signs in but gives no metrics
//!   (SSH opens a switch or router command line rather than a Unix shell,
//!   the command is refused or times out, no common SSH algorithm; see
//!   [`opnterm_connect::run_probe`]) is shown as up/down only, with the
//!   reason ([`MetricsIssue`]) kept on its samples for the row's tooltip.
//!   Its metrics are parked for [`METRICS_RETRY_MS`] (unparked earlier when
//!   its connection data changes, and at the next unlock a stored reason
//!   parks it again), so it is not signed in to every minute. A network
//!   failure never parks.
//! - **Results** go to [`CollectorRunner::latest`], its subscribers and
//!   observers of this global every time. They are stored as the host's
//!   latest sample (device-local) when the status changes, a probe ran, or
//!   the stored one is older than [`SAVE_EVERY_MS`]; writes are gathered
//!   and made once per [`collector_tick`], in one transaction. Up/down
//!   changes go to the activity log in the same transaction (no text, no
//!   names): a "host down" waits one round and is dropped if the computer
//!   turns out to be offline (the Dashboard's rule, `device_offline`), and
//!   more than a few changes at once become one entry with a count.
//! - **Locking** stops the checks, closes the kept connections and drops
//!   the results of checks still running and writes not made yet: nothing
//!   is written after a lock. Nothing is written for a host deleted
//!   meanwhile either.
//!
//! - **The server's samples** (its monitoring) are asked for every
//!   [`SERVER_POLL_MS`] per signed-in server workspace and shown for a
//!   host when they are newer and the app hasn't checked it itself lately
//!   ([`use_server_sample`]). They are shown only: never stored or logged
//!   here (the server keeps their history).
//! - **Metrics page detail:** while a Metrics tab of a host is shown it
//!   holds a [`DetailWatch`]; the host's [`DETAIL_COMMAND`] then runs every
//!   5 s ([`DetailScheduler`]) on the same kept connection (one sign-in per
//!   host at a time, shared with the probe), never while its previous run
//!   is outstanding, and never for a host that is locked, parked, has
//!   metrics off or gives no metrics ([`detail_block`]): the page says why.
//!   Each result updates the host's in-memory live ring, adds a history
//!   point to the next write and is stored as the host's latest detail at
//!   most every [`SAVE_DETAIL_EVERY_MS`]. A lock stops it like the checks.
//!
//! Command output and connection errors are never logged or stored: only
//! the parsed figures and a [`ProbeError`] without text.
//!
//! [`DETAIL_COMMAND`]: opnterm_metrics::DETAIL_COMMAND

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use gpui::{App, AsyncApp, BorrowAppContext, Entity, Global};
use opnterm_connect::{
    Client, Dialer, NeverPrompt, Target, open_client, probe_error, run_detail, run_probe_scoped,
    tcp_check_via,
};
use opnterm_core::hub_target::server_only;
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential};
use opnterm_core::metrics_store::NewActivity;
use opnterm_core::model::{Credential, CredentialKind, Host, Protocol, Route};
use opnterm_metrics::{
    CheckError, CpuCounters, HistoryPoint, HostDetail, HostSample, HostStatus, MetricsIssue,
    ProbeError, ProbeResult, SampleSource, tcp_check,
};
use opnterm_state::approvals::Approvals;
use opnterm_state::collector::METRICS_RETRY_MS;
use opnterm_state::dashboard::{
    Liveness, device_offline, offline_window_ms, server_vouches, use_server_sample,
};
use opnterm_state::metrics_page::{
    DetailBlock, DetailInputs, DetailScheduler, LivePoint, LiveRing, SAVE_DETAIL_EVERY_MS,
    detail_block, interval_cpu,
};
use opnterm_state::{AppData, Collector, ConnectPlan, Job, Limits, Polled, connect_plan, now_ms};

use crate::offload::spawn_async;

/// How long an up/down check may take.
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(3);
/// How long the probe command may run.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the Metrics page's detail command may run (about 1 s, plus
/// `df` and `docker` with 5 s limits each).
pub const DETAIL_TIMEOUT: Duration = Duration::from_secs(20);
/// An upper bound on a sign-in, jump hosts included (each hop has its own
/// 15 s limit in `opnterm-connect`).
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(45);
/// How long closing a connection may take before it is abandoned.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// A sample whose status did not change is stored again after this long,
/// so the stored one is never much older than what the Dashboard shows.
pub const SAVE_EVERY_MS: i64 = 5 * 60_000;
/// How often the server's samples are asked for (its monitoring).
pub const SERVER_POLL_MS: i64 = 60_000;
/// After the server refused (server sessions off, not allowed): ask again later.
const SERVER_POLL_BACKOFF_MS: i64 = 10 * 60_000;

/// Updates kept for a subscriber that does not read them; older ones are
/// dropped.
const SUBSCRIBER_BUFFER: usize = 1024;

/// A new sample of a host, for the Dashboard.
#[derive(Clone, Debug, PartialEq)]
pub struct HostUpdate {
    pub workspace: WorkspaceId,
    pub sample: HostSample,
}

/// A watched host: where it is and how its connection is told apart.
#[derive(Clone, Debug, PartialEq)]
struct Watched {
    workspace: WorkspaceId,
    /// The workspace's unlock its data came from.
    generation: u64,
    /// Changes whenever anything about reaching the host changes (and on
    /// every unlock): a kept connection with another token is dropped, and
    /// parked metrics are unparked.
    token: u64,
    /// SSH or Telnet through jump hosts or a proxy command.
    routed: bool,
    /// The jump hosts cannot be worked out (deleted, not SSH, a loop).
    broken_route: bool,
    protocol: Protocol,
    /// The first connection goes through a WireGuard network: the up/down
    /// check goes through it too.
    network: bool,
    /// Its sessions run on the server (Connect from): the server's
    /// recent sample stands in when the app can't reach it (#98).
    on_server: bool,
}

/// The SSH connections kept between probes, shared with the probes.
#[derive(Default)]
struct Kept {
    /// The token each watched host's connection must have.
    valid: HashMap<HostId, u64>,
    clients: HashMap<HostId, (u64, Arc<Client>)>,
    /// One sign-in per host at a time: a probe and a detail run that both
    /// find no connection sign in once, and the second uses the first's.
    gates: HashMap<HostId, Arc<tokio::sync::Mutex<()>>>,
}

type SharedKept = Arc<Mutex<Kept>>;

fn lock(k: &SharedKept) -> std::sync::MutexGuard<'_, Kept> {
    k.lock().unwrap_or_else(|p| p.into_inner())
}

impl Kept {
    /// The host's open connection, if it is still the right one. A closed
    /// or outdated one is forgotten and added to `stale`, for the caller to
    /// close.
    fn get(
        &mut self,
        host: HostId,
        token: u64,
        stale: &mut Vec<Arc<Client>>,
    ) -> Option<Arc<Client>> {
        match self.clients.get(&host) {
            Some((t, c)) if *t == token && !c.is_closed() => Some(c.clone()),
            Some(_) => {
                if let Some((_, c)) = self.clients.remove(&host) {
                    stale.push(c);
                }
                None
            }
            None => None,
        }
    }

    /// Keeps `client` for the host, unless the host is no longer watched
    /// with this token (locked meanwhile): then `false`, and the caller
    /// closes it.
    fn put(&mut self, host: HostId, token: u64, client: Arc<Client>) -> bool {
        if self.valid.get(&host) != Some(&token) {
            return false;
        }
        self.clients.insert(host, (token, client));
        true
    }

    /// Forgets `client` if it is the host's kept connection.
    fn drop_client(&mut self, host: HostId, client: &Arc<Client>) {
        if self
            .clients
            .get(&host)
            .is_some_and(|(_, c)| Arc::ptr_eq(c, client))
        {
            self.clients.remove(&host);
        }
    }

    /// The host's sign-in gate.
    fn gate(&mut self, host: HostId) -> Arc<tokio::sync::Mutex<()>> {
        self.gates.entry(host).or_default().clone()
    }

    /// Watches exactly `valid`; returns the connections to close.
    fn retain(&mut self, valid: HashMap<HostId, u64>) -> Vec<Arc<Client>> {
        self.gates.retain(|h, _| valid.contains_key(h));
        let mut gone = Vec::new();
        self.clients.retain(|h, (t, c)| {
            let keep = valid.get(h) == Some(t);
            if !keep {
                gone.push(c.clone());
            }
            keep
        });
        self.valid = valid;
        gone
    }
}

/// What a check found.
#[derive(Debug)]
// One lives per check, briefly: boxing the probe would only add noise.
#[allow(clippy::large_enum_variant)]
enum Outcome {
    /// The port answered (in this many ms, when measured), or the kept
    /// connection is alive.
    Reached(Option<u32>),
    /// The port did not answer; `true` when the host refused the
    /// connection (it answered, so the network works).
    Down(bool),
    /// The probe ran.
    Probed(ProbeResult),
    /// The probe did not run.
    Failed(ProbeError),
    /// The jump hosts cannot be worked out: nothing was tried.
    BrokenRoute,
    /// Nothing could be checked this way (a routed host with no kept
    /// connection): no sample.
    Unchecked,
}

/// Whether a host's up/down transitions were logged.
#[derive(Clone, Copy, Debug, Default)]
struct DownState {
    /// Down samples in a row.
    streak: u32,
    /// "host_down" was logged (or is waiting to be) and "host_up" not yet.
    logged: bool,
    /// What its checks say about the computer's network (the offline rule).
    live: Liveness,
}

/// More up/down changes than this in one write become one entry with a
/// count ("12 hosts went down"), never a list of names.
const COALESCE_OVER: usize = 3;

/// The app's collector, a GPUI global. Drive it with [`collector_tick`].
pub struct CollectorRunner {
    collector: Collector,
    hosts: HashMap<HostId, Watched>,
    /// The data revision and unlocked workspaces (with their unlock) the
    /// host list was built from.
    built_from: Option<(u64, Vec<(WorkspaceId, u64)>)>,
    kept: SharedKept,
    latest: HashMap<HostId, HostSample>,
    /// The server's newest sample of each host (shown only, never stored).
    server_latest: HashMap<HostId, HostSample>,
    /// When the stored sample of each host was taken.
    saved_at: HashMap<HostId, i64>,
    /// Samples to store at the next tick, with the unlock they belong to.
    dirty: HashMap<HostId, (WorkspaceId, u64)>,
    down: HashMap<HostId, DownState>,
    /// "host_down" entries waiting one round ([`offline_window_ms`]): if the
    /// computer turns out to be offline meanwhile, they are dropped.
    pending_down: HashMap<HostId, (WorkspaceId, u64, i64)>,
    /// "host_up" entries for the next write.
    pending_up: Vec<(WorkspaceId, u64, HostId)>,
    /// Metrics history points for the next write: one per probe that ran.
    history: Vec<(WorkspaceId, u64, HostId, HistoryPoint)>,
    /// When history past seven days was last swept (at unlock, then hourly).
    last_sweep: Option<i64>,
    subscribers: Vec<async_channel::Sender<HostUpdate>>,
    /// Proxy commands approved on this computer (others are not run).
    approvals: Option<Arc<Approvals>>,
    /// Keys the connection tokens (which cover passwords and keys) with a
    /// secret of this run, so a token says nothing about them.
    keyed: RandomState,
    /// When to next ask each server workspace for its samples.
    server_poll: HashMap<WorkspaceId, i64>,
    /// The Metrics pages' detail runs.
    detail: DetailRuns,
    /// Each host's last CPU counters (from a probe or a detail run), so
    /// the next run records the share over the whole time between them.
    cpu_last: HashMap<HostId, (i64, CpuCounters)>,
    /// The same machine in other workspaces (#59): checked once, as the
    /// first copy, whose samples the others get too.
    twins: HashMap<HostId, Vec<HostId>>,
    /// Those copies as the collector would poll them: off its schedule,
    /// but their Metrics pages' detail runs use them.
    followers: HashMap<HostId, Polled>,
}

/// What the Metrics pages need from the runner.
#[derive(Default)]
struct DetailRuns {
    sched: DetailScheduler,
    /// Hosts the shown Metrics tabs watch (a watch ends when its
    /// [`DetailWatch`] is dropped).
    watchers: Vec<(HostId, Weak<()>)>,
    /// Live figures by host, since the unlock (memory only).
    hosts: HashMap<HostId, DetailState>,
    /// The latest detail to store per host, with its unlock.
    pending: HashMap<HostId, (WorkspaceId, u64, i64, Arc<HostDetail>)>,
    /// When each host's latest detail was last stored.
    saved_at: HashMap<HostId, i64>,
    subscribers: Vec<async_channel::Sender<HostId>>,
}

impl DetailRuns {
    /// Forgets the last detail failure of `hosts` (their connection data
    /// changed, or the user asked for a refresh).
    fn forget_errors(&mut self, hosts: &[HostId]) {
        for h in hosts {
            if let Some(st) = self.hosts.get_mut(h) {
                st.last_error = None;
            }
        }
    }
}

/// One host's live figures.
#[derive(Clone, Default)]
struct DetailState {
    ring: Arc<LiveRing>,
    latest: Option<(i64, Arc<HostDetail>)>,
    /// The last run's failure, while the last run failed.
    last_error: Option<(i64, ProbeError)>,
    /// What blocked it at the last tick (to tell its page of a change).
    block_seen: Option<Option<DetailBlock>>,
}

/// Keeps a host's detail running while held (by a shown Metrics tab).
pub struct DetailWatch {
    host: HostId,
    _alive: Arc<()>,
}

impl DetailWatch {
    pub fn host(&self) -> HostId {
        self.host
    }
}

/// What a Metrics page shows of a host, from the runner.
#[derive(Clone, Default)]
pub struct DetailPage {
    /// The live ring (5 s points, about 10 min).
    pub ring: Arc<LiveRing>,
    /// The latest detail of this unlock, with when it was taken.
    pub latest: Option<(i64, Arc<HostDetail>)>,
    /// The last run's failure, while the last run failed.
    pub last_error: Option<(i64, ProbeError)>,
    /// Why no detail runs now, if none may.
    pub block: Option<DetailBlock>,
    /// A run is in flight.
    pub running: bool,
    /// The host's latest Dashboard sample.
    pub sample: Option<HostSample>,
}

impl Global for CollectorRunner {}

impl Default for CollectorRunner {
    fn default() -> Self {
        CollectorRunner {
            collector: Collector::new(Limits::default()),
            hosts: HashMap::new(),
            built_from: None,
            kept: SharedKept::default(),
            latest: HashMap::new(),
            server_latest: HashMap::new(),
            saved_at: HashMap::new(),
            dirty: HashMap::new(),
            down: HashMap::new(),
            pending_down: HashMap::new(),
            pending_up: Vec::new(),
            history: Vec::new(),
            last_sweep: None,
            subscribers: Vec::new(),
            approvals: None,
            keyed: RandomState::new(),
            server_poll: HashMap::new(),
            detail: DetailRuns::default(),
            cpu_last: HashMap::new(),
            twins: HashMap::new(),
            followers: HashMap::new(),
        }
    }
}

impl CollectorRunner {
    fn ensure(cx: &mut App) {
        if !cx.has_global::<CollectorRunner>() {
            cx.set_global(CollectorRunner::default());
        }
    }

    /// New samples from now on, as they arrive. A subscriber that falls
    /// more than [`SUBSCRIBER_BUFFER`] updates behind loses the oldest.
    pub fn subscribe(cx: &mut App) -> async_channel::Receiver<HostUpdate> {
        let (tx, rx) = async_channel::bounded(SUBSCRIBER_BUFFER);
        cx.default_global::<CollectorRunner>().subscribers.push(tx);
        rx
    }

    /// The latest sample of `host` (taken since the workspace was unlocked,
    /// or the one stored before).
    pub fn latest(host: HostId, cx: &App) -> Option<HostSample> {
        cx.try_global::<CollectorRunner>()
            .and_then(|r| r.latest.get(&host).cloned())
    }

    /// Intervals and parallel limits (clamped into their ranges). The same
    /// limits again change nothing.
    pub fn set_limits(limits: Limits, cx: &mut App) {
        let r = cx.default_global::<CollectorRunner>();
        if r.collector.limits() != limits.clamped() {
            r.collector.set_limits(limits);
        }
    }

    /// Proxy commands approved on this computer may run for probes.
    pub fn set_approvals(approvals: Arc<Approvals>, cx: &mut App) {
        cx.default_global::<CollectorRunner>().approvals = Some(approvals);
    }

    /// Stops at once (a lock): no new checks, kept connections closed,
    /// results of running checks and writes not made yet dropped.
    /// [`collector_tick`] starts again once a workspace is unlocked.
    pub fn stop(cx: &mut App) {
        if !cx.has_global::<CollectorRunner>() {
            return;
        }
        let gone = cx.update_global::<CollectorRunner, _>(|r, _| r.stop_inner());
        close_all(gone, cx);
    }

    fn stop_inner(&mut self) -> Vec<Arc<Client>> {
        self.collector.pause();
        self.collector.set_hosts(Vec::new());
        self.hosts.clear();
        self.latest.clear();
        self.saved_at.clear();
        self.dirty.clear();
        self.down.clear();
        self.pending_down.clear();
        self.pending_up.clear();
        self.history.clear();
        self.last_sweep = None;
        self.built_from = None;
        // The tabs keep watching: their hosts run again after the unlock.
        self.detail.sched.clear();
        self.detail.hosts.clear();
        self.detail.pending.clear();
        self.detail.saved_at.clear();
        self.cpu_last.clear();
        self.notify_detail_all();
        lock(&self.kept).retain(HashMap::new())
    }

    pub(crate) fn prompter(&self) -> Arc<NeverPrompt> {
        Arc::new(match &self.approvals {
            Some(a) => {
                let a = a.clone();
                NeverPrompt::with_command_check(Arc::new(move |c: &str| a.command_approved(c)))
            }
            None => NeverPrompt::new(),
        })
    }

    /// Rebuilds the host list when the data changed.
    fn refresh(&mut self, data: &AppData) -> Vec<Arc<Client>> {
        let unlocked: Vec<(WorkspaceId, u64)> = data
            .workspaces()
            .iter()
            .filter_map(|w| data.unlock_generation(w.id).map(|g| (w.id, g)))
            .collect();
        let key = (data.revision(), unlocked.clone());
        if self.built_from.as_ref() == Some(&key) {
            return Vec::new();
        }
        self.built_from = Some(key);
        let mut polled = Vec::new();
        let mut hosts = HashMap::new();
        let mut changed = Vec::new();
        // Stored samples saying the host gives no metrics: not tried again
        // at once after an unlock.
        let mut no_metrics = Vec::new();
        let copies = same_machines(data, &unlocked);
        let mut twins: HashMap<HostId, Vec<HostId>> = HashMap::new();
        let mut followers = HashMap::new();
        for (copy, first) in &copies {
            twins.entry(*first).or_default().push(*copy);
        }
        for (ws, generation) in &unlocked {
            let (Some(w), Some(snap)) = (data.workspace(*ws), data.snapshot(*ws)) else {
                continue;
            };
            let fresh = !self.hosts.values().any(|h| h.workspace == *ws);
            for h in &snap.hosts {
                let Some(port) = h
                    .effective_port()
                    .filter(|_| h.protocol != Protocol::Serial)
                else {
                    continue;
                };
                let plan = connect_plan(h, snap, w);
                let watched = Watched {
                    workspace: *ws,
                    generation: *generation,
                    token: token(&plan, *generation, &self.keyed),
                    routed: routed(&plan),
                    broken_route: plan.jumps.is_err(),
                    protocol: h.protocol,
                    network: plan.network().is_some(),
                    on_server: plan.on_server,
                };
                if self
                    .hosts
                    .get(&h.id)
                    .is_some_and(|old| old.token != watched.token)
                {
                    changed.push(h.id);
                }
                hosts.insert(h.id, watched);
                // Someone else's host: only the server checks it.
                if server_only(*ws) {
                    continue;
                }
                let p = Polled {
                    host: h.id,
                    address: h.address.clone(),
                    port,
                    protocol: h.protocol,
                    metrics: plan.metrics,
                    status_check_secs: opnterm_state::collector::status_check_for(
                        &plan.settings.status_check_secs,
                    ),
                };
                if copies.contains_key(&h.id) {
                    followers.insert(h.id, p);
                } else {
                    polled.push(p);
                }
            }
            // The last samples stored on this device, until new ones come.
            if fresh && let Ok(stored) = data.store().samples::<HostSample>(*ws) {
                // A stored Down host counts as logged only if its "went down"
                // is in the log (not when it was dropped while offline).
                let logged: std::collections::HashSet<HostId> = data
                    .store()
                    .logged_down(*ws)
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                for s in stored {
                    if hosts.contains_key(&s.host) && !self.latest.contains_key(&s.host) {
                        let down = s.status == HostStatus::Down;
                        let mut live = Liveness::default();
                        live.observe(&s);
                        self.down.insert(
                            s.host,
                            DownState {
                                streak: if down { 2 } else { 0 },
                                logged: down && logged.contains(&s.host),
                                live,
                            },
                        );
                        self.saved_at.insert(s.host, s.at_ms);
                        if s.issue.is_some_and(MetricsIssue::lasting) {
                            no_metrics.push(s.host);
                        }
                        self.latest.insert(s.host, s);
                    }
                }
            }
        }
        self.latest.retain(|h, _| hosts.contains_key(h));
        self.saved_at.retain(|h, _| hosts.contains_key(h));
        self.dirty.retain(|h, _| hosts.contains_key(h));
        self.down.retain(|h, _| hosts.contains_key(h));
        self.pending_down.retain(|h, _| hosts.contains_key(h));
        self.pending_up.retain(|(_, _, h)| hosts.contains_key(h));
        self.detail.hosts.retain(|h, _| hosts.contains_key(h));
        self.detail.pending.retain(|h, _| hosts.contains_key(h));
        self.detail.saved_at.retain(|h, _| hosts.contains_key(h));
        self.cpu_last.retain(|h, _| hosts.contains_key(h));
        // Its connection data changed: the last detail failure is history.
        self.detail.forget_errors(&changed);
        let valid = hosts.iter().map(|(h, w)| (*h, w.token)).collect();
        self.hosts = hosts;
        self.twins = twins;
        self.followers = followers;
        self.collector.set_hosts(polled);
        let now = now_ms();
        for h in no_metrics {
            self.collector.park_until(h, now + METRICS_RETRY_MS);
        }
        // Its connection data changed (a new password, key, route…): one
        // more try.
        for h in changed {
            self.collector.unpark(h);
        }
        lock(&self.kept).retain(valid)
    }

    /// Whether the computer looks offline, by the Dashboard's rule, from
    /// every watched host's checks.
    fn offline(&self, now: i64) -> bool {
        let live: Vec<Liveness> = self.down.values().map(|d| d.live).collect();
        device_offline(&live, now, self.collector.limits())
    }

    /// Stores the samples gathered since the last tick and the up/down
    /// changes that are due, one transaction per workspace, for workspaces
    /// still unlocked by the same unlock and hosts still watched.
    ///
    /// A "host_down" waits one round: when the computer is offline, the
    /// waiting ones are dropped (the hosts are not down, the network is).
    /// More than [`COALESCE_OVER`] changes of one kind in one write become
    /// one entry with a count.
    fn flush(&mut self, data: &AppData, now: i64) {
        let mut downs: HashMap<(WorkspaceId, u64), Vec<HostId>> = HashMap::new();
        if !self.pending_down.is_empty() {
            if self.offline(now) {
                for h in self.pending_down.keys() {
                    if let Some(d) = self.down.get_mut(h) {
                        d.logged = false;
                    }
                }
                self.pending_down.clear();
            } else {
                let window = offline_window_ms(self.down.len(), self.collector.limits());
                let ready: Vec<HostId> = self
                    .pending_down
                    .iter()
                    .filter(|(_, (_, _, at))| *at <= now - window)
                    .map(|(h, _)| *h)
                    .collect();
                for h in ready {
                    if let Some((ws, generation, _)) = self.pending_down.remove(&h) {
                        downs.entry((ws, generation)).or_default().push(h);
                    }
                }
            }
        }
        let mut ups: HashMap<(WorkspaceId, u64), Vec<HostId>> = HashMap::new();
        for (ws, generation, h) in self.pending_up.drain(..) {
            ups.entry((ws, generation)).or_default().push(h);
        }
        let mut points: HashMap<(WorkspaceId, u64), Vec<(HostId, HistoryPoint)>> = HashMap::new();
        for (ws, generation, h, p) in self.history.drain(..) {
            points.entry((ws, generation)).or_default().push((h, p));
        }
        if self.dirty.is_empty() && downs.is_empty() && ups.is_empty() && points.is_empty() {
            return;
        }
        let mut by_ws: HashMap<(WorkspaceId, u64), Vec<HostId>> = HashMap::new();
        for (host, key) in self.dirty.drain() {
            by_ws.entry(key).or_default().push(host);
        }
        for key in downs.keys().chain(ups.keys()).chain(points.keys()) {
            by_ws.entry(*key).or_default();
        }
        for ((ws, generation), hosts) in by_ws {
            if data.unlock_generation(ws) != Some(generation) {
                continue;
            }
            let watched = |h: &HostId| {
                self.hosts
                    .get(h)
                    .is_some_and(|w| w.workspace == ws && w.generation == generation)
            };
            let rows: Vec<(HostId, &HostSample)> = hosts
                .iter()
                .filter(|h| watched(h))
                .filter_map(|h| self.latest.get(h).map(|s| (*h, s)))
                .collect();
            let mut entries = Vec::new();
            for (kind, many, list) in [
                ("host_down", "hosts_down", downs.get(&(ws, generation))),
                ("host_up", "hosts_up", ups.get(&(ws, generation))),
            ] {
                let list: Vec<HostId> = list
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|h| watched(h))
                    .collect();
                if list.len() > COALESCE_OVER {
                    entries.push(NewActivity {
                        host: None,
                        kind: many.into(),
                        detail: Some(list.len().to_string()),
                    });
                } else {
                    entries.extend(list.into_iter().map(|h| NewActivity {
                        host: Some(h),
                        kind: kind.into(),
                        detail: None,
                    }));
                }
            }
            let history: Vec<(HostId, HistoryPoint)> = points
                .remove(&(ws, generation))
                .unwrap_or_default()
                .into_iter()
                .filter(|(h, _)| watched(h))
                .collect();
            // A failed write only loses these samples, entries and points.
            if data
                .store()
                .save_samples_logged_history(ws, &rows, &entries, &history, now)
                .is_ok()
            {
                for (h, s) in rows {
                    self.saved_at.insert(h, s.at_ms);
                }
            }
        }
    }
}

impl CollectorRunner {
    /// Drops history past seven days for every host (also those that get
    /// no new points), at the first tick after an unlock and then hourly.
    /// Indexed by time, so it only touches the rows it removes.
    fn sweep(&mut self, data: &AppData, now: i64) {
        if self.last_sweep.is_some_and(|t| now - t < SWEEP_EVERY_MS) {
            return;
        }
        self.last_sweep = Some(now);
        // A failure only leaves old rows until the next sweep.
        let _ = data.store().sweep_history(now);
    }
}

/// How often history past seven days is swept.
const SWEEP_EVERY_MS: i64 = 60 * 60 * 1000;

impl CollectorRunner {
    /// Runs `host`'s detail every 5 s while the returned watch is held (by
    /// a shown Metrics tab); dropping it stops them. The first run starts
    /// at the next tick (within a second).
    pub fn watch_detail(host: HostId, cx: &mut App) -> DetailWatch {
        let alive = Arc::new(());
        cx.default_global::<CollectorRunner>()
            .detail
            .watchers
            .push((host, Arc::downgrade(&alive)));
        DetailWatch {
            host,
            _alive: alive,
        }
    }

    /// The id of a host each time its live figures or detail state change
    /// (a lock included). A subscriber that falls behind loses the oldest.
    pub fn subscribe_detail(cx: &mut App) -> async_channel::Receiver<HostId> {
        let (tx, rx) = async_channel::bounded(SUBSCRIBER_BUFFER);
        cx.default_global::<CollectorRunner>()
            .detail
            .subscribers
            .push(tx);
        rx
    }

    /// The refresh button: the host's detail runs at the next tick (unless
    /// a run is in flight: that one is the fresh one).
    pub fn refresh_detail(host: HostId, cx: &mut App) {
        let d = &mut cx.default_global::<CollectorRunner>().detail;
        d.sched.refresh_now(host);
        d.forget_errors(&[host]);
        d.subscribers.retain(|s| s.force_send(host).is_ok());
    }

    /// What a Metrics page shows of `host` now (cheap: the ring is shared).
    pub fn detail_page(host: HostId, cx: &App) -> DetailPage {
        let Some(r) = cx.try_global::<CollectorRunner>() else {
            return DetailPage {
                block: Some(DetailBlock::Unavailable),
                ..DetailPage::default()
            };
        };
        let st = r.detail.hosts.get(&host).cloned().unwrap_or_default();
        DetailPage {
            ring: st.ring,
            latest: st.latest,
            last_error: st.last_error,
            block: r.detail_block(host, now_ms()),
            running: r.detail.sched.in_flight(host),
            sample: r.latest.get(&host).cloned(),
        }
    }

    /// How the collector polls `host`, or would (a copy checked through
    /// its twin).
    fn polled_any(&self, host: HostId) -> Option<&Polled> {
        self.collector
            .polled(host)
            .or_else(|| self.followers.get(&host))
    }

    /// Why `host`'s detail must not run now, if it must not.
    fn detail_block(&self, host: HostId, now: i64) -> Option<DetailBlock> {
        let w = self.hosts.get(&host);
        let p = self.polled_any(host);
        let s = self.latest.get(&host);
        let inputs = DetailInputs {
            available: w.is_some() && p.is_some(),
            ssh: p.is_some_and(|p| p.protocol == Protocol::Ssh),
            metrics: p.is_some_and(|p| p.metrics && p.status_check_secs.is_some()),
            broken_route: w.is_some_and(|w| w.broken_route),
            parked: self.collector.is_parked(host),
            parked_until: self.collector.parked_until(host),
            status: s.map(|s| s.status),
            issue: s.and_then(|s| s.issue),
            last_error: self
                .detail
                .hosts
                .get(&host)
                .and_then(|d| d.last_error)
                .map(|(_, e)| e),
        };
        detail_block(&inputs, now)
    }

    /// The CPU share to record for a run of `host` at `at`: over the whole
    /// time since its previous counters when known (see [`interval_cpu`]),
    /// else the run's one-second `window`. Remembers `counters`.
    fn cpu_since_last(
        &mut self,
        host: HostId,
        at: i64,
        counters: Option<CpuCounters>,
        window: Option<f32>,
    ) -> Option<f32> {
        let cpu = interval_cpu(self.cpu_last.get(&host).copied(), at, counters, window);
        match counters {
            Some(c) => {
                self.cpu_last.insert(host, (at, c));
            }
            None => {
                self.cpu_last.remove(&host);
            }
        }
        cpu
    }

    fn notify_detail(&mut self, host: HostId) {
        self.detail
            .subscribers
            .retain(|s| s.force_send(host).is_ok());
    }

    /// Tells every watching page (a lock, an unlock).
    fn notify_detail_all(&mut self) {
        let hosts: std::collections::HashSet<HostId> = self
            .detail
            .watchers
            .iter()
            .filter(|(_, w)| w.strong_count() > 0)
            .map(|(h, _)| *h)
            .collect();
        for h in hosts {
            self.notify_detail(h);
        }
    }

    /// Follows the watches and hands out the detail runs due now. A host
    /// that becomes blocked or unblocked tells its page.
    fn detail_due(&mut self, now: i64) -> Vec<HostId> {
        self.detail.watchers.retain(|(_, w)| w.strong_count() > 0);
        let watched: Vec<HostId> = self.detail.watchers.iter().map(|(h, _)| *h).collect();
        self.detail.sched.set_watched(watched.iter().copied());
        let mut blocked = std::collections::HashSet::new();
        let mut changed = Vec::new();
        for h in self.detail.sched.watched().collect::<Vec<_>>() {
            let block = self.detail_block(h, now);
            if block.is_some() {
                blocked.insert(h);
            }
            let st = self.detail.hosts.entry(h).or_default();
            if st.block_seen != Some(block) {
                st.block_seen = Some(block);
                changed.push(h);
            }
        }
        for h in changed {
            self.notify_detail(h);
        }
        self.detail.sched.due(now, |h| blocked.contains(&h))
    }

    /// Stores the latest detail of each host that got one, at most every
    /// [`SAVE_DETAIL_EVERY_MS`], for workspaces still unlocked by the same
    /// unlock and hosts still watched and in the data.
    fn flush_details(&mut self, data: &AppData, now: i64) {
        let due: Vec<HostId> = self
            .detail
            .pending
            .keys()
            .filter(|h| {
                self.detail
                    .saved_at
                    .get(h)
                    .is_none_or(|t| now - t >= SAVE_DETAIL_EVERY_MS)
            })
            .copied()
            .collect();
        for h in due {
            let Some((ws, generation, at, d)) = self.detail.pending.remove(&h) else {
                continue;
            };
            let current = data.unlock_generation(ws) == Some(generation)
                && self
                    .hosts
                    .get(&h)
                    .is_some_and(|w| w.workspace == ws && w.generation == generation)
                && data
                    .snapshot(ws)
                    .is_some_and(|s| s.hosts.iter().any(|x| x.id == h));
            if !current {
                continue;
            }
            // A failed write only loses this copy; a later one is tried
            // after the same wait.
            let _ = data.store().save_host_detail(ws, h, at, &*d);
            self.detail.saved_at.insert(h, now);
        }
    }
}

/// SSH or Telnet through jump hosts or a proxy command (a direct TCP check
/// would test the wrong path). Terminals route nothing else.
fn routed(plan: &ConnectPlan) -> bool {
    matches!(plan.host.protocol, Protocol::Ssh | Protocol::Telnet)
        && (plan.settings.proxy_command.value.is_some()
            || !matches!(&plan.jumps, Ok(j) if j.is_empty()))
}

/// Tells connections apart: everything that decides how the host is
/// reached (address, port, credential with its password or key, route,
/// algorithms, keepalive, proxy command, each jump host the same way, and
/// the trusted keys of exactly those addresses) and the unlock. Not the
/// host's name or place in the list. Kept in memory only, keyed with this
/// run's `keyed`.
fn token(plan: &ConnectPlan, generation: u64, keyed: &RandomState) -> u64 {
    let mut h = keyed.build_hasher();
    generation.hash(&mut h);
    hash_endpoint(&plan.host, &plan.settings, &mut h);
    let mut addresses = vec![(plan.host.address.to_lowercase(), plan.host.effective_port())];
    match &plan.jumps {
        Ok(hops) => {
            0u8.hash(&mut h);
            hops.len().hash(&mut h);
            for hop in hops {
                hash_endpoint(&hop.host, &hop.settings, &mut h);
                addresses.push((hop.host.address.to_lowercase(), hop.host.effective_port()));
            }
        }
        Err(e) => {
            1u8.hash(&mut h);
            e.to_string().hash(&mut h);
        }
    }
    for k in &plan.known_hosts {
        let host = k.host.to_lowercase();
        if addresses
            .iter()
            .any(|(a, p)| *a == host && *p == Some(k.port))
        {
            host.hash(&mut h);
            k.port.hash(&mut h);
            k.algorithm.hash(&mut h);
            k.fingerprint_sha256.hash(&mut h);
        }
    }
    // The network the first connection goes through, as it is set (not
    // its name).
    match plan.network() {
        None => 0u8.hash(&mut h),
        Some(n) => {
            1u8.hash(&mut h);
            n.id.0.hash(&mut h);
            format!("{:?} {:?} {:?} {}", n.addresses, n.dns, n.peer, n.mtu).hash(&mut h);
        }
    }
    h.finish()
}

/// One connection of the way: the host and the settings used to sign in.
fn hash_endpoint(host: &Host, s: &EffectiveSettings, h: &mut impl Hasher) {
    host.protocol.hash(h);
    host.address.hash(h);
    host.effective_port().hash(h);
    match &s.credential.value {
        ResolvedCredential::Saved(c) => {
            0u8.hash(h);
            hash_credential(c, h);
        }
        ResolvedCredential::Own(c) => {
            1u8.hash(h);
            hash_credential(c, h);
        }
        ResolvedCredential::AskEveryTime => 2u8.hash(h),
        ResolvedCredential::MissingSaved(id) => {
            3u8.hash(h);
            id.hash(h);
        }
    }
    matches!(s.route.value, Route::Direct).hash(h);
    s.algorithms.value.legacy_enabled.hash(h);
    for a in &s.algorithms.value.enabled {
        a.hash(h);
    }
    s.keepalive_secs.value.hash(h);
    s.proxy_command.value.hash(h);
}

/// A credential, its secrets included (hashed straight from the vault's
/// copy, never copied or printed).
fn hash_credential(c: &Credential, h: &mut impl Hasher) {
    c.id.hash(h);
    c.username.hash(h);
    c.domain.hash(h);
    match &c.kind {
        CredentialKind::Agent { socket, key_hint } => {
            0u8.hash(h);
            socket.hash(h);
            key_hint.hash(h);
        }
        CredentialKind::VaultKey {
            private_key,
            passphrase,
        } => {
            1u8.hash(h);
            private_key.expose().hash(h);
            passphrase.as_ref().map(|p| p.expose()).hash(h);
        }
        CredentialKind::VaultPassword { password } => {
            2u8.hash(h);
            password.expose().hash(h);
        }
        CredentialKind::AskEveryTime => 3u8.hash(h),
    }
}

/// The target a terminal tab would open for `plan` (as the app's
/// `connect::target(plan, None)`): same host, settings, trusted keys, jump
/// hosts and network; no command, no port forwards.
fn target(plan: &ConnectPlan, dialer: Dialer) -> Target {
    Target::Remote {
        host: plan.host.clone(),
        settings: plan.settings.clone(),
        known_hosts: plan.known_hosts.clone(),
        command: None,
        forwards: Vec::new(),
        jumps: plan.jumps.clone(),
        dialer,
    }
}

/// `host`'s plan and dialer, from the data it is watched with.
fn plan_of(
    data: &Entity<AppData>,
    w: &Watched,
    host: HostId,
    cx: &App,
) -> Option<(ConnectPlan, Dialer)> {
    let d = data.read(cx);
    let plan = d
        .workspace(w.workspace)
        .zip(d.snapshot(w.workspace))
        .and_then(|(ws, snap)| {
            snap.hosts
                .iter()
                .find(|h| h.id == host)
                .map(|h| connect_plan(h, snap, ws))
        })?;
    let dialer = crate::networks::dialer(d, &plan);
    Some((plan, dialer))
}

/// Closes `client`, giving up after [`CLOSE_TIMEOUT`].
async fn close_quietly(client: Arc<Client>) {
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, client.close()).await;
}

/// Closes `client` in the background, so a hung disconnect holds nothing.
/// Outside a tokio runtime it is only dropped.
fn close_later(client: Arc<Client>) {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(close_quietly(client));
    }
}

fn close_all(clients: Vec<Arc<Client>>, cx: &App) {
    if clients.is_empty() {
        return;
    }
    let _ = spawn_async(cx, async move {
        for c in clients {
            close_later(c);
        }
    });
}

/// Called about every second by the window: follows locks and unlocks,
/// stores the samples gathered since the last call and starts the checks
/// that are due.
pub fn collector_tick(data: &Entity<AppData>, cx: &mut App) {
    CollectorRunner::ensure(cx);
    let now = now_ms();
    let (gone, jobs, details) = cx.update_global::<CollectorRunner, _>(|r, cx| {
        let d = data.read(cx);
        if !d.any_unlocked() {
            let gone = if r.collector.is_paused() {
                Vec::new()
            } else {
                r.stop_inner()
            };
            return (gone, Vec::new(), Vec::new());
        }
        let gone = r.refresh(d);
        r.flush(d, now);
        r.flush_details(d, now);
        r.sweep(d, now);
        r.collector.resume(now);
        let details = r.detail_due(now);
        (gone, r.collector.due(now), details)
    });
    close_all(gone, cx);
    for job in jobs {
        start(data, job, cx);
    }
    for host in details {
        start_detail(data, host, cx);
    }
    poll_servers(data, now, cx);
}

/// Asks each signed-in server workspace with watched hosts for the
/// server's samples, when due.
fn poll_servers(data: &Entity<AppData>, now: i64, cx: &mut App) {
    let due: Vec<WorkspaceId> = {
        let r = cx.global::<CollectorRunner>();
        let mut ws: Vec<WorkspaceId> = r.hosts.values().map(|w| w.workspace).collect();
        ws.sort_unstable_by_key(|w| w.0);
        ws.dedup();
        ws.into_iter()
            .filter(|w| r.server_poll.get(w).is_none_or(|t| *t <= now))
            .collect()
    };
    for ws in due {
        let Some(rx) =
            crate::server_sessions::session_call(data, ws, cx, |client, shared| async move {
                opnterm_sync::hub_work::server_metrics(&client, &shared).await
            })
        else {
            continue;
        };
        cx.global_mut::<CollectorRunner>()
            .server_poll
            .insert(ws, now + SERVER_POLL_MS);
        cx.spawn(async move |cx| {
            let r = rx.recv().await;
            cx.update(|cx| {
                let parsed = match r {
                    Ok(Ok(v)) => {
                        serde_json::from_value::<opnterm_metrics::api::ServerMetrics>(v).ok()
                    }
                    _ => None,
                };
                match parsed {
                    Some(m) => {
                        merge_server(ws, m.hosts.into_iter().map(|h| h.latest).collect(), cx)
                    }
                    None => {
                        if cx.has_global::<CollectorRunner>() {
                            cx.global_mut::<CollectorRunner>()
                                .server_poll
                                .insert(ws, now_ms() + SERVER_POLL_BACKOFF_MS);
                        }
                    }
                }
            });
        })
        .detach();
    }
}

/// Shows the server's samples of `ws`'s hosts where they are newer than
/// what the app has (see [`use_server_sample`]). Not stored.
pub fn merge_server(ws: WorkspaceId, samples: Vec<HostSample>, cx: &mut App) {
    let now = now_ms();
    if !cx.has_global::<CollectorRunner>() {
        return;
    }
    let r = cx.global_mut::<CollectorRunner>();
    for mut s in samples {
        if !r.hosts.get(&s.host).is_some_and(|w| w.workspace == ws) {
            continue;
        }
        s.source = SampleSource::Server;
        r.server_latest.insert(s.host, s.clone());
        // A host that runs on the server and that the app found down
        // (out of its reach): the server's sample shows at once (#98).
        let vouched = r.hosts.get(&s.host).is_some_and(|w| w.on_server)
            && r.latest.get(&s.host).is_some_and(|own| {
                own.source == SampleSource::App && server_vouches(own, Some(&s), now)
            });
        if !vouched && !use_server_sample(r.latest.get(&s.host), &s, now) {
            continue;
        }
        r.latest.insert(s.host, s.clone());
        let update = HostUpdate {
            workspace: ws,
            sample: s,
        };
        r.subscribers
            .retain(|tx| tx.force_send(update.clone()).is_ok());
    }
}

/// Starts one detail run of `host` on the runtime; its result comes back
/// to [`finish_detail`].
fn start_detail(data: &Entity<AppData>, host: HostId, cx: &mut App) {
    let found = {
        let r = cx.global::<CollectorRunner>();
        r.hosts
            .get(&host)
            .cloned()
            .map(|w| (w, r.kept.clone(), r.prompter()))
    };
    let plan = found
        .as_ref()
        .and_then(|(w, _, _)| plan_of(data, w, host, cx));
    let (Some((w, kept, prompter)), Some((plan, dialer))) = (found, plan) else {
        cx.update_global::<CollectorRunner, _>(|r, _| r.detail.sched.done(host, false, now_ms()));
        return;
    };
    let target = target(&plan, dialer);
    let rx = spawn_async(cx, detail(host, w.token, w.routed, target, kept, prompter));
    let data = data.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        // A panicked run counts as failed.
        let result = rx.recv().await.unwrap_or(Err(ProbeError::Failed));
        cx.update(|cx| finish_detail(&data, host, &w, result, cx));
    })
    .detach();
}

/// Handles a finished detail run on the UI thread: tells the scheduler,
/// then (only if the workspace is still unlocked by the same unlock, the
/// host still exists and is watched the same way) updates the live ring,
/// queues a history point and the latest detail for the next write, or
/// keeps the failure for the page. A failure that needs the user parks
/// the host's metrics as the probe's does; one that says the host gives
/// no metrics parks them for a while.
fn finish_detail(
    data: &Entity<AppData>,
    host: HostId,
    w: &Watched,
    result: Result<HostDetail, ProbeError>,
    cx: &mut App,
) {
    let now = now_ms();
    let (unlock, exists) = {
        let d = data.read(cx);
        let exists = d
            .snapshot(w.workspace)
            .is_some_and(|s| s.hosts.iter().any(|h| h.id == host));
        (d.unlock_generation(w.workspace), exists)
    };
    cx.update_global::<CollectorRunner, _>(|r, _| {
        r.detail.sched.done(host, result.is_ok(), now);
        let current = unlock == Some(w.generation)
            && exists
            && r.hosts
                .get(&host)
                .is_some_and(|x| x.workspace == w.workspace && x.generation == w.generation);
        if !current {
            return;
        }
        match result {
            Ok(d) => {
                let d = Arc::new(d);
                let cpu = d.cpu.as_ref();
                let avg = r.cpu_since_last(
                    host,
                    now,
                    cpu.and_then(|c| c.counters),
                    cpu.and_then(|c| c.total).map(|t| t.busy),
                );
                let mut live = LivePoint::from_detail(&d, now);
                live.point.cpu = avg;
                let point = live.point;
                let st = r.detail.hosts.entry(host).or_default();
                Arc::make_mut(&mut st.ring).push(live);
                st.latest = Some((now, d.clone()));
                st.last_error = None;
                r.history.push((w.workspace, w.generation, host, point));
                r.detail
                    .pending
                    .insert(host, (w.workspace, w.generation, now, d));
            }
            Err(e) => {
                r.detail.hosts.entry(host).or_default().last_error = Some((now, e));
                match e {
                    ProbeError::NeedsSignIn | ProbeError::HostKeyChanged => r.collector.park(host),
                    // The detail is slower than the probe: a timeout here
                    // says nothing about the Dashboard's metrics.
                    e if e.lasting() && e != ProbeError::TimedOut => {
                        r.collector.park_until(host, now + METRICS_RETRY_MS)
                    }
                    _ => {}
                }
            }
        }
        r.notify_detail(host);
    });
}

/// Starts one job on the runtime; its result comes back to [`finish`].
fn start(data: &Entity<AppData>, job: Job, cx: &mut App) {
    let host = job.host();
    let found = {
        let r = cx.global::<CollectorRunner>();
        r.hosts
            .get(&host)
            .cloned()
            .zip(r.polled_any(host).cloned())
            .map(|(w, p)| (w, p, r.kept.clone(), r.prompter()))
    };
    let Some((w, p, kept, prompter)) = found else {
        // Not watched any more: report it at once.
        fail_now(job, cx);
        return;
    };
    // Behind a network, the up/down check goes through it.
    let via = match w.network {
        true => plan_of(data, &w, host, cx).map(|(_, d)| d),
        false => None,
    };
    let rx = match job {
        Job::Status(_) if w.routed || w.protocol == Protocol::Ssh => {
            let mut stale = Vec::new();
            let alive = lock(&kept).get(host, w.token, &mut stale).is_some();
            close_all(stale, cx);
            let routed = w.routed;
            spawn_async(cx, async move {
                if alive {
                    Outcome::Reached(None)
                } else if routed {
                    Outcome::Unchecked
                } else {
                    tcp_status(&p, via.as_ref()).await
                }
            })
        }
        Job::Status(_) => spawn_async(cx, async move { tcp_status(&p, via.as_ref()).await }),
        Job::Metrics(_) if w.broken_route => spawn_async(cx, async { Outcome::BrokenRoute }),
        Job::Metrics(_) => {
            let Some((plan, dialer)) = plan_of(data, &w, host, cx) else {
                fail_now(job, cx);
                return;
            };
            let target = target(&plan, dialer);
            let watch = plan.monitor.watch_paths.clone();
            let jobs = plan.monitor.job_alerts;
            spawn_async(
                cx,
                probe(host, w.token, w.routed, target, kept, prompter, watch, jobs),
            )
        }
    };
    let data = data.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        // A panicked check counts as failed.
        let outcome = rx
            .recv()
            .await
            .unwrap_or(Outcome::Failed(ProbeError::Failed));
        cx.update(|cx| finish(&data, job, &w, outcome, cx));
    })
    .detach();
}

/// The bare TCP up/down check, through the host's network when `via` is
/// one. A network this device has no key for yet cannot say: unchecked.
async fn tcp_status(p: &Polled, via: Option<&Dialer>) -> Outcome {
    let checked = match via {
        Some(Dialer::Network { key: None, .. }) => return Outcome::Unchecked,
        Some(d) => tcp_check_via(d, &p.address, p.port, STATUS_TIMEOUT).await,
        None => tcp_check(&p.address, p.port, STATUS_TIMEOUT).await,
    };
    match checked {
        Ok(took) => Outcome::Reached(Some(took.as_millis().min(u32::MAX as u128) as u32)),
        Err(e) => Outcome::Down(e == CheckError::Refused),
    }
}

/// Reports `job` as failed without running it.
fn fail_now(job: Job, cx: &mut App) {
    cx.update_global::<CollectorRunner, _>(|r, _| {
        r.collector.done(job, Err(ProbeError::Failed), now_ms())
    });
}

/// Signs in (or reuses the kept connection) and runs the probe.
/// Connections are closed in the background, so a hung disconnect never
/// holds a probe slot. A routed host that gives no metrics keeps its
/// connection all the same: it is what says the host is up.
#[allow(clippy::too_many_arguments)]
async fn probe(
    host: HostId,
    token: u64,
    routed: bool,
    target: Target,
    kept: SharedKept,
    prompter: Arc<NeverPrompt>,
    watch: Vec<String>,
    jobs: bool,
) -> Outcome {
    // A kept connection may have died unnoticed (the computer slept): then
    // sign in again once, at once.
    let mut stale = Vec::new();
    let reused = lock(&kept).get(host, token, &mut stale);
    stale.into_iter().for_each(close_later);
    if let Some(client) = reused {
        match run_probe_scoped(&client, PROBE_TIMEOUT, &watch, jobs).await {
            Ok(p) => return Outcome::Probed(p),
            // The connection is fine: only this run failed. It stays kept
            // (a page's detail may be using it).
            Err(e) if keeps_connection(e) && !client.is_closed() => return Outcome::Failed(e),
            // The output says it: no need to sign in again.
            Err(e @ (ProbeError::NoUnixShell | ProbeError::NotLinux)) => {
                if !routed {
                    lock(&kept).drop_client(host, &client);
                    close_later(client);
                }
                return Outcome::Failed(e);
            }
            Err(_) => {
                lock(&kept).drop_client(host, &client);
                close_later(client);
            }
        }
    }
    let (client, keep) = match sign_in(host, token, &target, &kept, prompter).await {
        Ok(c) => c,
        Err(e) => return Outcome::Failed(e),
    };
    let result = run_probe_scoped(&client, PROBE_TIMEOUT, &watch, jobs).await;
    let alive = match &result {
        Ok(_) => true,
        Err(e) => !client.is_closed() && (keeps_connection(*e) || (routed && e.host_answered())),
    };
    if !keep || !alive {
        lock(&kept).drop_client(host, &client);
        close_later(client);
    }
    match result {
        Ok(p) => Outcome::Probed(p),
        Err(e) => Outcome::Failed(e),
    }
}

/// A run that failed this way on a connection still open leaves the
/// connection alone: the command timed out or was refused, the session is
/// fine (and may be shared by a probe and a page's detail).
fn keeps_connection(e: ProbeError) -> bool {
    matches!(e, ProbeError::TimedOut | ProbeError::CommandRefused)
}

/// Signs in to `host` for a probe or a detail run, one sign-in per host
/// at a time: one that waited for another uses its connection. The bool
/// says whether the connection is the host's kept one (`false` when the
/// host is no longer watched with this token: the caller closes it).
async fn sign_in(
    host: HostId,
    token: u64,
    target: &Target,
    kept: &SharedKept,
    prompter: Arc<NeverPrompt>,
) -> Result<(Arc<Client>, bool), ProbeError> {
    let gate = lock(kept).gate(host);
    let _turn = gate.lock().await;
    let mut stale = Vec::new();
    let reused = lock(kept).get(host, token, &mut stale);
    stale.into_iter().for_each(close_later);
    if let Some(client) = reused {
        return Ok((client, true));
    }
    let signed_in = tokio::time::timeout(SIGN_IN_TIMEOUT, open_client(target, prompter)).await;
    // NeverPrompt trusts no new host key, so there is never one to save
    // (and none is saved here).
    let client = match signed_in {
        Ok(Ok((client, _no_new_key))) => Arc::new(client),
        Ok(Err(e)) => return Err(probe_error(&e)),
        Err(_) => return Err(ProbeError::Unreachable),
    };
    let keep = lock(kept).put(host, token, client.clone());
    Ok((client, keep))
}

/// Runs the Metrics page's detail on the kept connection (signing in
/// first when there is none, as [`probe`] does). Only the parsed detail or
/// a [`ProbeError`] without text comes back.
async fn detail(
    host: HostId,
    token: u64,
    routed: bool,
    target: Target,
    kept: SharedKept,
    prompter: Arc<NeverPrompt>,
) -> Result<HostDetail, ProbeError> {
    let mut stale = Vec::new();
    let reused = lock(&kept).get(host, token, &mut stale);
    stale.into_iter().for_each(close_later);
    if let Some(client) = reused {
        match run_detail(&client, DETAIL_TIMEOUT).await {
            Ok(d) => return Ok(d),
            Err(e) if keeps_connection(e) && !client.is_closed() => return Err(e),
            Err(e @ (ProbeError::NoUnixShell | ProbeError::NotLinux)) => {
                if !routed {
                    lock(&kept).drop_client(host, &client);
                    close_later(client);
                }
                return Err(e);
            }
            Err(_) => {
                lock(&kept).drop_client(host, &client);
                close_later(client);
            }
        }
    }
    let (client, keep) = sign_in(host, token, &target, &kept, prompter).await?;
    let result = run_detail(&client, DETAIL_TIMEOUT).await;
    let alive = match &result {
        Ok(_) => true,
        Err(e) => !client.is_closed() && (keeps_connection(*e) || (routed && e.host_answered())),
    };
    if !keep || !alive {
        lock(&kept).drop_client(host, &client);
        close_later(client);
    }
    result
}

/// The sample to store for `outcome`, given the previous one. An up/down
/// check keeps the last probe figures (the Dashboard keeps showing them);
/// a "needs sign-in", "host key changed" or "not supported" stays until a
/// probe succeeds, as long as metrics are collected for the host. For a
/// routed host the probe is the only way to tell it is down, so a probe
/// that cannot reach it says Down.
///
/// A host that answers but gives no metrics ([`ProbeError::issue`]) is up
/// (its sign-in reached it), with no figures and the reason as its
/// sample's `issue`; the reason stays on its up/down samples until a probe
/// succeeds, so it keeps being shown as up/down only. A failure that says
/// nothing about reaching the host (the proxy command, anything else)
/// keeps the last up/down state, with the reason.
fn sample_for(
    host: HostId,
    outcome: &Outcome,
    prev: Option<&HostSample>,
    wants_metrics: bool,
    routed: bool,
    now: i64,
) -> Option<HostSample> {
    let prev_issue = prev.and_then(|p| p.issue).filter(|_| wants_metrics);
    // A host without metrics shows no (old) figures.
    let prev_probe = prev
        .and_then(|p| p.probe.clone())
        .filter(|_| prev_issue.is_none());
    let prev_rtt = prev.and_then(|p| p.rtt_ms);
    let (status, rtt_ms, probe, issue) = match outcome {
        Outcome::Reached(rtt) => {
            let sticky = prev.map(|p| p.status).filter(|s| {
                wants_metrics
                    && matches!(
                        s,
                        HostStatus::NeedsSignIn
                            | HostStatus::HostKeyChanged
                            | HostStatus::NotSupported
                    )
            });
            (
                sticky.unwrap_or(HostStatus::Up),
                rtt.or(prev_rtt),
                prev_probe,
                prev_issue,
            )
        }
        Outcome::Down(_) => (HostStatus::Down, None, prev_probe, prev_issue),
        Outcome::Probed(p) if p.found_anything() => {
            (HostStatus::Up, prev_rtt, Some(p.clone()), None)
        }
        // No figures (the runner reports this as a failure).
        Outcome::Probed(p) => (
            HostStatus::Up,
            prev_rtt,
            None,
            Some(opnterm_metrics::no_figures(p.os.as_deref())),
        ),
        Outcome::Failed(ProbeError::Unreachable) if routed => {
            (HostStatus::Down, None, prev_probe, prev_issue)
        }
        Outcome::Failed(e) => match e.issue() {
            Some(issue) if e.host_answered() => (HostStatus::Up, prev_rtt, None, Some(issue)),
            Some(issue) => {
                let status = match (e, prev.map(|p| p.status)) {
                    // Routed through it: nothing was reached.
                    (ProbeError::ProxyCommand, _) => HostStatus::Unknown,
                    (_, Some(s @ (HostStatus::Up | HostStatus::Down))) => s,
                    _ => HostStatus::Unknown,
                };
                (status, prev_rtt, None, Some(issue))
            }
            None => (e.status()?, prev_rtt, prev_probe, None),
        },
        Outcome::BrokenRoute => (
            HostStatus::NotSupported,
            None,
            prev_probe,
            Some(MetricsIssue::BrokenRoute),
        ),
        Outcome::Unchecked => return None,
    };
    Some(HostSample {
        refused: matches!(outcome, Outcome::Down(true)),
        host,
        at_ms: now,
        source: SampleSource::App,
        status,
        rtt_ms,
        probe,
        issue,
    })
}

/// What happens to a finished check's sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keep {
    /// Nothing: the workspace was locked (or unlocked again) meanwhile, or
    /// the host was deleted or changed workspace.
    Drop,
    /// Shown (latest, subscribers), not stored: nothing new to store.
    Show,
    /// Shown and stored at the next tick.
    Save,
}

/// Decides [`Keep`] for `sample`, from a check started for `started`.
/// `unlock` is the workspace's unlock now, `watched` the host as watched
/// now, `exists` whether the host is still in the workspace's data,
/// `saved_at` when its stored sample was taken.
#[allow(clippy::too_many_arguments)]
fn keep(
    started: &Watched,
    unlock: Option<u64>,
    watched: Option<&Watched>,
    exists: bool,
    sample: &HostSample,
    prev: Option<&HostSample>,
    probed: bool,
    saved_at: Option<i64>,
) -> Keep {
    let current = unlock == Some(started.generation)
        && exists
        && watched.is_some_and(|w| {
            w.workspace == started.workspace && w.generation == started.generation
        });
    if !current {
        return Keep::Drop;
    }
    let changed = prev.is_none_or(|p| p.status != sample.status || p.issue != sample.issue);
    let stale = saved_at.is_none_or(|t| sample.at_ms - t >= SAVE_EVERY_MS);
    if changed || probed || stale {
        Keep::Save
    } else {
        Keep::Show
    }
}

/// Handles a finished job on the UI thread: tells the collector, then
/// (only if the workspace is still unlocked by the same unlock and the
/// host still exists) records the sample, logs an up/down change and
/// tells the subscribers.
fn finish(data: &Entity<AppData>, job: Job, w: &Watched, outcome: Outcome, cx: &mut App) {
    let host = job.host();
    let now = now_ms();
    let (unlock, exists) = {
        let d = data.read(cx);
        let exists = d
            .snapshot(w.workspace)
            .is_some_and(|s| s.hosts.iter().any(|h| h.id == host));
        (d.unlock_generation(w.workspace), exists)
    };
    cx.update_global::<CollectorRunner, _>(|r, _| {
        // The Dashboard's CPU (shown and recorded): the share over the
        // whole time since the host's previous run, not just one second.
        let outcome = match outcome {
            Outcome::Probed(mut p) => {
                p.cpu_percent = r.cpu_since_last(host, now, p.cpu_counters, p.cpu_percent);
                Outcome::Probed(p)
            }
            other => other,
        };
        let wants_metrics = r.collector.polled(host).is_some_and(Polled::wants_metrics);
        let sample = sample_for(
            host,
            &outcome,
            r.latest.get(&host),
            wants_metrics,
            w.routed,
            now,
        );
        let result = match (&outcome, &sample) {
            (Outcome::Failed(e), _) => Err(*e),
            (Outcome::BrokenRoute, _) => Err(ProbeError::Failed),
            (_, Some(s)) => Ok(s.clone()),
            // Unchecked: nothing was wrong with the host.
            (_, None) => Ok(HostSample {
                refused: false,
                host,
                at_ms: now,
                source: SampleSource::App,
                status: HostStatus::Unknown,
                rtt_ms: None,
                probe: None,
                issue: None,
            }),
        };
        r.collector.done(job, result, now);
        match outcome {
            // Nothing to try until the route is fixed (that unparks it).
            Outcome::BrokenRoute => r.collector.park(host),
            // Answers, but gives no metrics: not signed in to again for a
            // while (sooner if its connection data changes).
            Outcome::Failed(e) if e.lasting() => {
                r.collector.park_until(host, now + METRICS_RETRY_MS)
            }
            _ => {}
        }
        let Some(sample) = sample else {
            return;
        };
        let decision = keep(
            w,
            unlock,
            r.hosts.get(&host),
            exists,
            &sample,
            r.latest.get(&host),
            matches!(outcome, Outcome::Probed(_)),
            r.saved_at.get(&host).copied(),
        );
        if decision == Keep::Drop {
            return;
        }
        // A host that runs on the server, out of this computer's reach
        // (a private address seen from outside its network), that the
        // server reached lately: the server's sample is shown instead, and
        // this failure is neither saved nor counted as down (#98).
        if w.on_server
            && let Some(server) = r
                .server_latest
                .get(&host)
                .filter(|s| server_vouches(&sample, Some(s), now))
                .cloned()
        {
            if let Some(st) = r.down.get_mut(&host) {
                st.streak = 0;
                // A "host_down" logged before the server's sample came: it
                // is up, as for a host coming back.
                if st.logged {
                    st.logged = false;
                    if r.pending_down.remove(&host).is_none() {
                        r.pending_up.push((w.workspace, w.generation, host));
                    }
                }
            }
            r.latest.insert(host, server.clone());
            let update = HostUpdate {
                workspace: w.workspace,
                sample: server,
            };
            r.subscribers
                .retain(|s| s.force_send(update.clone()).is_ok());
            return;
        }
        if decision == Keep::Save {
            r.dirty.insert(host, (w.workspace, w.generation));
        }
        // Only checks that reached for the host say whether it is up: a
        // probe that stopped at the credential (needs sign-in) or a broken
        // route can happen offline, and changes neither the log nor the
        // offline rule.
        let says_updown = match outcome {
            Outcome::BrokenRoute => false,
            Outcome::Failed(e) => e == ProbeError::Unreachable || e.host_answered(),
            _ => true,
        };
        let st = r.down.entry(host).or_default();
        if says_updown && sample.status == HostStatus::Down {
            st.live.observe(&sample);
            st.streak = st.streak.saturating_add(1);
            // Down after two failed checks in a row, as the Dashboard
            // shows; written at a later tick unless the computer is offline.
            if st.streak >= 2 && !st.logged {
                st.logged = true;
                r.pending_down
                    .insert(host, (w.workspace, w.generation, sample.at_ms));
            }
        } else if says_updown {
            st.live.observe(&sample);
            st.streak = 0;
            if st.logged {
                st.logged = false;
                // Back before its "host_down" was written: neither is.
                if r.pending_down.remove(&host).is_none() {
                    r.pending_up.push((w.workspace, w.generation, host));
                }
            }
        }
        if decision == Keep::Save
            && let Outcome::Probed(p) = &outcome
            && p.found_anything()
        {
            r.history.push((
                w.workspace,
                w.generation,
                host,
                p.history_point(sample.at_ms),
            ));
        }
        r.latest.insert(host, sample.clone());
        let probed = match &outcome {
            Outcome::Probed(p) if decision == Keep::Save && p.found_anything() => Some(p),
            _ => None,
        };
        let mut updates = vec![HostUpdate {
            workspace: w.workspace,
            sample: sample.clone(),
        }];
        // The same machine in other workspaces gets the same sample.
        for twin in r.twins.get(&host).cloned().unwrap_or_default() {
            let Some((tw, tg)) = r.hosts.get(&twin).map(|t| (t.workspace, t.generation)) else {
                continue;
            };
            let s = HostSample {
                host: twin,
                ..sample.clone()
            };
            if decision == Keep::Save {
                r.dirty.insert(twin, (tw, tg));
            }
            if let Some(p) = probed {
                r.history.push((tw, tg, twin, p.history_point(s.at_ms)));
            }
            r.latest.insert(twin, s.clone());
            updates.push(HostUpdate {
                workspace: tw,
                sample: s,
            });
        }
        // A full channel drops its oldest update; a closed one is gone.
        for update in updates {
            r.subscribers
                .retain(|s| s.force_send(update.clone()).is_ok());
        }
    });
}

/// The hosts that are a machine already watched from another workspace,
/// mapped to the first copy (#59), in the order of the workspaces.
fn same_machines(data: &AppData, unlocked: &[(WorkspaceId, u64)]) -> HashMap<HostId, HostId> {
    use opnterm_core::same_machine::{Space, machine_key, twins};
    let mut keyed = Vec::new();
    for (ws, _) in unlocked.iter().filter(|(ws, _)| !server_only(*ws)) {
        let (Some(w), Some(snap)) = (data.workspace(*ws), data.snapshot(*ws)) else {
            continue;
        };
        let space = Space {
            workspace: w,
            folders: &snap.folders,
            hosts: &snap.hosts,
            credentials: &snap.credentials,
        };
        for h in &snap.hosts {
            keyed.push((h.id, *ws, machine_key(&space, h)));
        }
    }
    twins(keyed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_metrics::DockerState;

    fn probe() -> ProbeResult {
        ProbeResult {
            os: Some("Linux 6.8".into()),
            uptime_secs: Some(100),
            load: Some([0.1, 0.2, 0.3]),
            cpu_percent: Some(12.0),
            mem: None,
            disks: Vec::new(),
            watched: Vec::new(),
            docker: DockerState::default(),
            cpu_counters: None,
            cores: None,
            os_name: None,
            failed_jobs: Vec::new(),
        }
    }

    fn prev(status: HostStatus) -> HostSample {
        HostSample {
            refused: false,
            host: HostId::new(),
            at_ms: 1,
            source: SampleSource::App,
            status,
            rtt_ms: Some(4),
            probe: Some(probe()),
            issue: None,
        }
    }

    #[test]
    fn status_only_update_keeps_last_figures() {
        let p = prev(HostStatus::Up);
        let s = sample_for(
            p.host,
            &Outcome::Reached(Some(7)),
            Some(&p),
            true,
            false,
            10,
        )
        .unwrap();
        assert_eq!(s.status, HostStatus::Up);
        assert_eq!(s.rtt_ms, Some(7));
        assert_eq!(s.probe, p.probe);
        assert_eq!(s.at_ms, 10);
        // Down still says Down, with the last figures for display.
        let s = sample_for(p.host, &Outcome::Down(false), Some(&p), true, false, 11).unwrap();
        assert!(!s.refused);
        // Refused: still Down, but marked (the network works).
        let r = sample_for(p.host, &Outcome::Down(true), Some(&p), true, false, 11).unwrap();
        assert_eq!(r.status, HostStatus::Down);
        assert!(r.refused);
        assert_eq!(s.status, HostStatus::Down);
        assert_eq!(s.rtt_ms, None);
        assert_eq!(s.probe, p.probe);
    }

    #[test]
    fn sign_in_needed_stays_until_a_probe_works() {
        let p = prev(HostStatus::NeedsSignIn);
        let s = sample_for(
            p.host,
            &Outcome::Reached(Some(1)),
            Some(&p),
            true,
            false,
            10,
        )
        .unwrap();
        assert_eq!(s.status, HostStatus::NeedsSignIn);
        // Metrics off: only up/down counts.
        let s = sample_for(
            p.host,
            &Outcome::Reached(Some(1)),
            Some(&p),
            false,
            false,
            10,
        )
        .unwrap();
        assert_eq!(s.status, HostStatus::Up);
        let s = sample_for(p.host, &Outcome::Probed(probe()), Some(&p), true, false, 12).unwrap();
        assert_eq!(s.status, HostStatus::Up);
        assert_eq!(s.rtt_ms, Some(4));
    }

    #[test]
    fn failures_and_unsupported_hosts() {
        let p = prev(HostStatus::Up);
        let s = sample_for(
            p.host,
            &Outcome::Failed(ProbeError::HostKeyChanged),
            Some(&p),
            true,
            false,
            10,
        )
        .unwrap();
        assert_eq!(s.status, HostStatus::HostKeyChanged);
        assert_eq!(s.probe, p.probe);
        // A network failure of the probe is left to the up/down check.
        assert!(
            sample_for(
                p.host,
                &Outcome::Failed(ProbeError::Unreachable),
                Some(&p),
                true,
                false,
                10
            )
            .is_none()
        );
        assert!(sample_for(p.host, &Outcome::Unchecked, Some(&p), true, false, 10).is_none());
        // Output with nothing we recognise: up/down only, and why.
        let s = sample_for(
            p.host,
            &Outcome::Probed(ProbeResult::default()),
            None,
            true,
            false,
            10,
        )
        .unwrap();
        assert_eq!(s.status, HostStatus::Up);
        assert_eq!(s.issue, Some(MetricsIssue::NoUnixShell));
        assert_eq!(s.probe, None);
    }

    #[test]
    fn hosts_without_metrics_are_up_down_only_with_the_reason() {
        let p = prev(HostStatus::Up);
        for (e, issue) in [
            (ProbeError::NoUnixShell, MetricsIssue::NoUnixShell),
            (ProbeError::NotLinux, MetricsIssue::NotLinux),
            (ProbeError::CommandRefused, MetricsIssue::CommandRefused),
            (ProbeError::TimedOut, MetricsIssue::TimedOut),
            (
                ProbeError::NoCommonAlgorithm,
                MetricsIssue::NoCommonAlgorithm,
            ),
        ] {
            for routed in [false, true] {
                let s =
                    sample_for(p.host, &Outcome::Failed(e), Some(&p), true, routed, 10).unwrap();
                // It answered: up, no (old) figures, and why.
                assert_eq!(s.status, HostStatus::Up, "{e:?}");
                assert_eq!(s.issue, Some(issue));
                assert_eq!(s.probe, None);
                assert_eq!(s.rtt_ms, p.rtt_ms);
            }
        }
        // The reason stays on the up/down samples that follow…
        let s = sample_for(
            p.host,
            &Outcome::Failed(ProbeError::NoUnixShell),
            Some(&p),
            true,
            false,
            10,
        )
        .unwrap();
        let up = sample_for(
            p.host,
            &Outcome::Reached(Some(2)),
            Some(&s),
            true,
            false,
            11,
        )
        .unwrap();
        assert_eq!(up.status, HostStatus::Up);
        assert_eq!(up.issue, Some(MetricsIssue::NoUnixShell));
        assert_eq!(up.probe, None);
        let down = sample_for(p.host, &Outcome::Down(false), Some(&up), true, false, 12).unwrap();
        assert_eq!(down.status, HostStatus::Down);
        assert_eq!(down.issue, Some(MetricsIssue::NoUnixShell));
        let back = sample_for(
            p.host,
            &Outcome::Reached(None),
            Some(&down),
            true,
            false,
            13,
        )
        .unwrap();
        assert_eq!(back.status, HostStatus::Up);
        assert_eq!(back.issue, Some(MetricsIssue::NoUnixShell));
        // …until metrics are turned off (pure up/down) or a probe works.
        let off = sample_for(p.host, &Outcome::Reached(None), Some(&up), false, false, 14).unwrap();
        assert_eq!(off.issue, None);
        let ok = sample_for(
            p.host,
            &Outcome::Probed(probe()),
            Some(&up),
            true,
            false,
            15,
        )
        .unwrap();
        assert_eq!(ok.status, HostStatus::Up);
        assert_eq!(ok.issue, None);
        assert!(ok.probe.is_some());

        // A failure that says nothing about reaching the host keeps the
        // up/down state, with the reason; the proxy command reached nothing.
        let s = sample_for(
            p.host,
            &Outcome::Failed(ProbeError::Failed),
            Some(&down),
            true,
            false,
            16,
        )
        .unwrap();
        assert_eq!(s.status, HostStatus::Down);
        assert_eq!(s.issue, Some(MetricsIssue::Other));
        let s = sample_for(
            p.host,
            &Outcome::Failed(ProbeError::ProxyCommand),
            Some(&p),
            true,
            true,
            16,
        )
        .unwrap();
        assert_eq!(s.status, HostStatus::Unknown);
        assert_eq!(s.issue, Some(MetricsIssue::ProxyCommand));
        // Sign-in problems carry no issue.
        let s = sample_for(
            p.host,
            &Outcome::Failed(ProbeError::NeedsSignIn),
            Some(&up),
            true,
            false,
            17,
        )
        .unwrap();
        assert_eq!(s.status, HostStatus::NeedsSignIn);
        assert_eq!(s.issue, None);
    }

    #[test]
    fn which_failures_park_metrics() {
        // Answers but gives no metrics: parked for a while.
        for e in [
            ProbeError::NoUnixShell,
            ProbeError::CommandRefused,
            ProbeError::TimedOut,
            ProbeError::NoCommonAlgorithm,
            ProbeError::ProxyCommand,
        ] {
            assert!(e.lasting(), "{e:?}");
        }
        // A network failure (or anything unknown) never parks: it is
        // retried with the usual backoff.
        assert!(!ProbeError::Unreachable.lasting());
        assert!(!ProbeError::Failed.lasting());
        // The reason stored across an unlock parks again only when lasting.
        assert!(MetricsIssue::NoUnixShell.lasting());
        assert!(!MetricsIssue::Other.lasting());
        assert!(!MetricsIssue::BrokenRoute.lasting());
    }

    #[test]
    fn a_new_reason_is_stored() {
        let w = watched(1);
        let old = prev(HostStatus::Up);
        let new = HostSample {
            at_ms: 31_000,
            issue: Some(MetricsIssue::CommandRefused),
            probe: None,
            ..old.clone()
        };
        // Same status, stored recently, but now with a reason: stored, so
        // it is not probed again after the next unlock.
        assert_eq!(
            keep(
                &w,
                Some(1),
                Some(&w),
                true,
                &new,
                Some(&old),
                false,
                Some(30_000)
            ),
            Keep::Save
        );
    }

    #[test]
    fn kept_connections_follow_the_watched_hosts() {
        let mut k = Kept::default();
        let h = HostId::new();
        assert!(k.retain(HashMap::from([(h, 1)])).is_empty());
        let mut stale = Vec::new();
        assert!(k.get(h, 1, &mut stale).is_none());
        assert!(stale.is_empty());
        assert_eq!(k.valid.get(&h), Some(&1));
        // Locked: nothing is watched, so nothing can be kept.
        assert!(k.retain(HashMap::new()).is_empty());
        assert!(k.valid.is_empty());
    }

    #[test]
    fn a_changed_or_refreshed_host_forgets_its_last_failure() {
        let mut d = DetailRuns::default();
        let (a, b) = (HostId::new(), HostId::new());
        for h in [a, b] {
            d.hosts.entry(h).or_default().last_error = Some((1, ProbeError::NeedsSignIn));
        }
        d.forget_errors(&[a]);
        assert!(d.hosts[&a].last_error.is_none());
        assert!(d.hosts[&b].last_error.is_some());
        // Unknown hosts are no problem.
        d.forget_errors(&[HostId::new()]);
        // Timeouts and refused commands keep a live connection.
        assert!(keeps_connection(ProbeError::TimedOut));
        assert!(keeps_connection(ProbeError::CommandRefused));
        assert!(!keeps_connection(ProbeError::NoUnixShell));
        assert!(!keeps_connection(ProbeError::Unreachable));
    }

    #[test]
    fn one_sign_in_gate_per_watched_host() {
        let mut k = Kept::default();
        let (a, b) = (HostId::new(), HostId::new());
        k.retain(HashMap::from([(a, 1), (b, 1)]));
        let g1 = k.gate(a);
        // The same gate for the same host, so sign-ins wait for each other.
        assert!(Arc::ptr_eq(&g1, &k.gate(a)));
        assert!(!Arc::ptr_eq(&g1, &k.gate(b)));
        // Unwatched (or locked): its gate goes.
        k.retain(HashMap::from([(b, 1)]));
        assert!(!k.gates.contains_key(&a));
        assert!(k.gates.contains_key(&b));
        k.retain(HashMap::new());
        assert!(k.gates.is_empty());
    }

    #[test]
    fn routed_hosts_down_when_the_probe_cannot_reach_them() {
        let p = prev(HostStatus::Up);
        let unreachable = Outcome::Failed(ProbeError::Unreachable);
        let s = sample_for(p.host, &unreachable, Some(&p), true, true, 10).unwrap();
        assert_eq!(s.status, HostStatus::Down);
        assert_eq!(s.probe, p.probe);
        // Direct hosts leave it to the up/down check.
        assert!(sample_for(p.host, &unreachable, Some(&p), true, false, 10).is_none());
        // A broken jump host setup shows as not supported, and stays so.
        let s = sample_for(p.host, &Outcome::BrokenRoute, Some(&p), true, true, 10).unwrap();
        assert_eq!(s.status, HostStatus::NotSupported);
        let s = sample_for(p.host, &Outcome::Reached(None), Some(&s), true, true, 11).unwrap();
        assert_eq!(s.status, HostStatus::NotSupported);
    }

    fn watched(generation: u64) -> Watched {
        Watched {
            workspace: WorkspaceId::new(),
            generation,
            token: 1,
            routed: false,
            broken_route: false,
            protocol: Protocol::Ssh,
            network: false,
            on_server: false,
        }
    }

    #[test]
    fn a_copy_checked_through_its_twin_still_gets_its_metrics_page() {
        // #59: the copy isn't on the collector's schedule, but its Metrics
        // page's detail runs must not read it as unavailable.
        let mut r = CollectorRunner::default();
        let (first, copy) = (HostId::new(), HostId::new());
        let polled = |host| Polled {
            host,
            address: "nas.lan".into(),
            port: 22,
            protocol: Protocol::Ssh,
            metrics: true,
            status_check_secs: Some(60),
        };
        r.collector.set_hosts(vec![polled(first)]);
        r.hosts.insert(first, watched(1));
        r.hosts.insert(copy, watched(1));
        r.followers.insert(copy, polled(copy));
        assert_eq!(r.detail_block(copy, 0), None);
        assert_eq!(r.polled_any(copy).map(|p| p.host), Some(copy));
    }

    #[test]
    fn nothing_written_after_lock_or_for_deleted_hosts() {
        let w = watched(3);
        let old = prev(HostStatus::Up);
        let new = HostSample {
            refused: false,
            status: HostStatus::Down,
            at_ms: 10,
            ..old.clone()
        };
        let save = |unlock, now: Option<&Watched>, exists| {
            keep(&w, unlock, now, exists, &new, Some(&old), false, Some(1))
        };
        assert_eq!(save(Some(3), Some(&w), true), Keep::Save);
        // Locked, or locked and unlocked again.
        assert_eq!(save(None, None, true), Keep::Drop);
        assert_eq!(save(Some(4), Some(&watched(4)), true), Keep::Drop);
        assert_eq!(save(Some(3), Some(&watched(4)), true), Keep::Drop);
        // Deleted (not even rebuilt yet), or no longer watched.
        assert_eq!(save(Some(3), Some(&w), false), Keep::Drop);
        assert_eq!(save(Some(3), None, true), Keep::Drop);
        // Moved to another workspace.
        let moved = Watched {
            workspace: WorkspaceId::new(),
            ..w.clone()
        };
        assert_eq!(save(Some(3), Some(&moved), true), Keep::Drop);
    }

    #[test]
    fn stored_only_when_something_changed() {
        let w = watched(1);
        let old = HostSample {
            refused: false,
            at_ms: 1_000,
            ..prev(HostStatus::Up)
        };
        let at = |ms: i64| HostSample {
            refused: false,
            at_ms: ms,
            ..old.clone()
        };
        let k = |s: &HostSample, probed, saved| {
            keep(&w, Some(1), Some(&w), true, s, Some(&old), probed, saved)
        };
        // Same status, stored recently: shown only.
        assert_eq!(k(&at(31_000), false, Some(1_000)), Keep::Show);
        // A probe result, a status change, an old or no stored sample.
        assert_eq!(k(&at(31_000), true, Some(1_000)), Keep::Save);
        let down = HostSample {
            refused: false,
            status: HostStatus::Down,
            ..at(31_000)
        };
        assert_eq!(k(&down, false, Some(1_000)), Keep::Save);
        assert_eq!(
            k(&at(1_000 + SAVE_EVERY_MS), false, Some(1_000)),
            Keep::Save
        );
        assert_eq!(k(&at(31_000), false, None), Keep::Save);
        assert_eq!(
            keep(
                &w,
                Some(1),
                Some(&w),
                true,
                &at(31_000),
                None,
                false,
                Some(1_000)
            ),
            Keep::Save
        );
    }

    mod tokens {
        use super::*;
        use opnterm_core::ids::CredentialId;
        use opnterm_core::model::{CredentialChoice, HostSettings, Workspace, WorkspaceKind};
        use opnterm_core::order::OrderKey;
        use opnterm_core::repo::{KnownHostEntry, WorkspaceSnapshot};
        use opnterm_core::secret::Secret;

        fn setup() -> (Workspace, WorkspaceSnapshot) {
            let ws = Workspace {
                id: WorkspaceId::new(),
                name: "W".into(),
                kind: WorkspaceKind::Local,
                defaults: HostSettings::default(),
            };
            let cred = Credential {
                notes: String::new(),
                id: CredentialId::new(),
                workspace: ws.id,
                name: "admin".into(),
                username: "admin".into(),
                domain: None,
                kind: CredentialKind::VaultPassword {
                    password: Secret::from("first"),
                },
            };
            let settings = HostSettings {
                credential: CredentialChoice::Saved(cred.id),
                ..Default::default()
            };
            let host = Host {
                id: HostId::new(),
                workspace: ws.id,
                folder: None,
                name: "nas".into(),
                protocol: Protocol::Ssh,
                address: "10.0.0.5".into(),
                port: None,
                order_key: OrderKey::first(),
                settings,
            };
            let snap = WorkspaceSnapshot {
                hosts: vec![host],
                credentials: vec![cred],
                known_hosts: vec![KnownHostEntry {
                    host: "10.0.0.9".into(),
                    port: 22,
                    algorithm: "ssh-ed25519".into(),
                    fingerprint_sha256: "AAA".into(),
                }],
                ..Default::default()
            };
            (ws, snap)
        }

        fn tok(ws: &Workspace, snap: &WorkspaceSnapshot, keyed: &RandomState) -> u64 {
            token(&connect_plan(&snap.hosts[0], snap, ws), 1, keyed)
        }

        #[test]
        fn token_follows_what_reaches_the_host() {
            let keyed = RandomState::new();
            let (ws, mut snap) = setup();
            let base = tok(&ws, &snap, &keyed);
            assert_eq!(base, tok(&ws, &snap, &keyed));
            // Renamed or moved in the list: the same connection.
            snap.hosts[0].name = "storage".into();
            snap.hosts[0].order_key = OrderKey("zz".into());
            assert_eq!(tok(&ws, &snap, &keyed), base);
            // Another address's trusted key: the same.
            snap.known_hosts.push(KnownHostEntry {
                host: "10.0.0.10".into(),
                port: 22,
                algorithm: "ssh-rsa".into(),
                fingerprint_sha256: "BBB".into(),
            });
            assert_eq!(tok(&ws, &snap, &keyed), base);
            // The host's own trusted key changed: different.
            snap.known_hosts.push(KnownHostEntry {
                host: "10.0.0.5".into(),
                port: 22,
                algorithm: "ssh-ed25519".into(),
                fingerprint_sha256: "CCC".into(),
            });
            let with_key = tok(&ws, &snap, &keyed);
            assert_ne!(with_key, base);
            // A new password (that unparks the host): different.
            snap.credentials[0].kind = CredentialKind::VaultPassword {
                password: Secret::from("second"),
            };
            let new_password = tok(&ws, &snap, &keyed);
            assert_ne!(new_password, with_key);
            // A new port: different. Another unlock: different.
            snap.hosts[0].port = Some(2222);
            assert_ne!(tok(&ws, &snap, &keyed), new_password);
            let plan = connect_plan(&snap.hosts[0], &snap, &ws);
            assert_ne!(token(&plan, 1, &keyed), token(&plan, 2, &keyed));

            // Through a network: different, and again when the network's
            // endpoint changes, but not when it is only renamed.
            let direct = tok(&ws, &snap, &keyed);
            let mut home = opnterm_core::network::Network {
                id: opnterm_core::ids::NetworkId::new(),
                workspace: ws.id,
                name: "Home".into(),
                addresses: vec!["10.99.0.2/32".parse().unwrap()],
                dns: Vec::new(),
                mtu: 1420,
                peer: opnterm_core::network::Peer {
                    public_key: "x".into(),
                    endpoint: "home.example:51820".into(),
                    allowed_ips: vec!["10.0.0.0/24".parse().unwrap()],
                    persistent_keepalive: None,
                },
                use_when: Default::default(),
            };
            snap.networks = vec![home.clone()];
            snap.hosts[0].settings.network = opnterm_core::model::Inheritable::Value(Some(home.id));
            let through = tok(&ws, &snap, &keyed);
            assert_ne!(through, direct);
            home.name = "House".into();
            snap.networks = vec![home.clone()];
            assert_eq!(tok(&ws, &snap, &keyed), through);
            home.peer.endpoint = "other.example:51820".into();
            snap.networks = vec![home];
            assert_ne!(tok(&ws, &snap, &keyed), through);
        }

        #[test]
        fn rdp_and_vnc_are_never_routed() {
            let (ws, mut snap) = setup();
            snap.hosts[0].settings.proxy_command =
                opnterm_core::model::Inheritable::Value(Some("nc %h %p".into()));
            let plan = connect_plan(&snap.hosts[0], &snap, &ws);
            assert!(routed(&plan));
            for p in [Protocol::Rdp, Protocol::Vnc] {
                snap.hosts[0].protocol = p;
                assert!(!routed(&connect_plan(&snap.hosts[0], &snap, &ws)));
            }
            snap.hosts[0].protocol = Protocol::Telnet;
            assert!(routed(&connect_plan(&snap.hosts[0], &snap, &ws)));
        }
    }
}
