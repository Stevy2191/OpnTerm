// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dashboard's scheduler: which host to check when (owner decision 3 of
//! the Dashboard plan). Pure: it does no I/O and keeps no clock; the caller
//! passes the time in milliseconds, runs the jobs [`Collector::due`] hands
//! out and reports each back with [`Collector::done`].
//!
//! - Up/down checks ([`Job::Status`]) for every host, metrics probes
//!   ([`Job::Metrics`]) for SSH hosts with "Collect metrics" on.
//! - Each host has a fixed offset in the interval (a stable hash of its id),
//!   so checks are spread out instead of all starting at once.
//! - At most `status_parallel` checks and `metrics_parallel` probes are in
//!   flight, counted separately. A host's job of one kind never overlaps
//!   its previous one.
//! - More hosts than fit in an interval: the hosts waiting longest go
//!   first, so each one is checked a little less often and none is skipped.
//! - A failed job backs off for that host: 60 s, doubling to 5 min at most
//!   (never more often than the interval); a success resets it. The caller
//!   reports a Down up/down check as a success with a Down sample, so Down
//!   hosts keep being checked every interval (a TCP connection is cheap).
//! - A metrics probe that failed with [`ProbeError::NeedsSignIn`] or
//!   [`ProbeError::HostKeyChanged`] **parks** the host's metrics: no more
//!   sign-ins for it (a wrong saved password retried every few minutes
//!   would lock the account or get the computer banned) until
//!   [`Collector::unpark`] (the caller does this when the host's
//!   connection data changes), "Collect metrics" is turned off, or the host
//!   is forgotten (on lock). Its up/down checks go on.
//! - A host that answers but gives no metrics (a switch or router CLI, a
//!   refused command; see [`ProbeError::lasting`]) is **parked until** a
//!   time ([`Collector::park_until`], [`METRICS_RETRY_MS`] later): no
//!   sign-ins for it until then, so a switch is not logged into every
//!   minute; [`Collector::unpark`] ends it early. A network failure never
//!   parks.
//! - Paused (the workspace is locked) nothing is due. When more than an
//!   interval passed between two calls (paused, the computer slept, or the
//!   app was throttled), the hosts that missed a whole interval are
//!   rescheduled across the next interval: no burst on wake. Each is moved
//!   at most once until its job runs, so slow calls never starve a host.

use std::collections::{HashMap, HashSet};

use opnterm_core::ids::HostId;
use opnterm_core::inherit::{Source, Sourced};
use opnterm_core::model::Protocol;
pub use opnterm_metrics::{HostSample, ProbeError};

/// The first wait after a failure.
pub const BACKOFF_FIRST_MS: i64 = 60_000;
/// The longest wait after repeated failures.
pub const BACKOFF_MAX_MS: i64 = 5 * 60_000;

/// How long a host that gives no metrics waits before it is tried again
/// (its firmware may have changed).
pub const METRICS_RETRY_MS: i64 = 30 * 60_000;

/// Intervals and parallel limits (Settings → Dashboard).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Seconds between up/down checks of a host, 10–300.
    pub status_interval_s: u32,
    /// Seconds between metrics probes of a host, 30–600.
    pub metrics_interval_s: u32,
    /// Up/down checks at the same time, 1–64.
    pub status_parallel: u8,
    /// Metrics probes (SSH logins) at the same time, 1–16.
    pub metrics_parallel: u8,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            status_interval_s: 30,
            metrics_interval_s: 60,
            status_parallel: 16,
            metrics_parallel: 4,
        }
    }
}

impl Limits {
    /// The same limits with every value moved into its allowed range.
    pub fn clamped(self) -> Self {
        Limits {
            status_interval_s: self.status_interval_s.clamp(10, 300),
            metrics_interval_s: self.metrics_interval_s.clamp(30, 600),
            status_parallel: self.status_parallel.clamp(1, 64),
            metrics_parallel: self.metrics_parallel.clamp(1, 16),
        }
    }
}

/// A host to watch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Polled {
    pub host: HostId,
    pub address: String,
    pub port: u16,
    pub protocol: Protocol,
    /// "Collect metrics" (resolved through folders and the workspace).
    pub metrics: bool,
    /// "Status checks" (resolved through folders and the workspace): the
    /// seconds between sign-ins to the host, or `None` for Off. Off keeps
    /// only the TCP up/down check (no sign-in, no probe), like the server's
    /// Off. A host is probed no more often than the Dashboard's metrics
    /// interval, whatever it asks for.
    pub status_check_secs: Option<u32>,
}

impl Polled {
    /// Metrics are collected for SSH hosts with the setting on, and status
    /// checks not Off.
    pub fn wants_metrics(&self) -> bool {
        self.metrics && self.protocol == Protocol::Ssh && self.status_check_secs.is_some()
    }
}

/// `Polled::status_check_secs` from the host's resolved "Status checks".
/// The built-in default (on, every 60 s) means "follow the Dashboard's
/// metrics interval", given as `Some(0)`, so a Dashboard set to 30 s keeps
/// probing every 30 s. Only an interval set on the host, a folder or the
/// workspace Host defaults slows the host down.
pub fn status_check_for(setting: &Sourced<Option<u32>>) -> Option<u32> {
    match setting.source {
        Source::App => setting.value.map(|_| 0),
        _ => setting.value,
    }
}

/// The seconds between two jobs of `kind` for `host`.
fn interval_of(limits: Limits, host: &Polled, kind: Kind) -> i64 {
    let s = match kind {
        Kind::Status => limits.status_interval_s,
        Kind::Metrics => limits
            .metrics_interval_s
            .max(host.status_check_secs.unwrap_or(0)),
    };
    i64::from(s) * 1000
}

/// One thing to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Job {
    /// The up/down check (a TCP connection to the host's port).
    Status(HostId),
    /// The metrics probe (an SSH login, then the probe command).
    Metrics(HostId),
}

impl Job {
    pub fn host(self) -> HostId {
        match self {
            Job::Status(h) | Job::Metrics(h) => h,
        }
    }

    fn kind(self) -> Kind {
        match self {
            Job::Status(_) => Kind::Status,
            Job::Metrics(_) => Kind::Metrics,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Status,
    Metrics,
}

impl Kind {
    fn job(self, host: HostId) -> Job {
        match self {
            Kind::Status => Job::Status(host),
            Kind::Metrics => Job::Metrics(host),
        }
    }
}

/// The schedule of one kind of job for one host.
#[derive(Clone, Copy, Debug, Default)]
struct Track {
    /// When the job is due next; `None` until the first [`Collector::due`]
    /// after the host was added (it then gets its offset in the interval).
    next: Option<i64>,
    /// Failures in a row.
    failures: u32,
    /// Moved by a wake and not run since: not moved again.
    woken: bool,
    /// Metrics only: no probes until unparked (see the module docs).
    parked: bool,
    /// Metrics only: parked until `next` ([`Collector::park_until`]).
    resting: bool,
}

#[derive(Clone, Debug)]
struct Entry {
    polled: Polled,
    status: Track,
    metrics: Track,
}

impl Entry {
    fn track(&mut self, kind: Kind) -> &mut Track {
        match kind {
            Kind::Status => &mut self.status,
            Kind::Metrics => &mut self.metrics,
        }
    }
}

/// The scheduler. See the module documentation for the rules.
#[derive(Clone, Debug, Default)]
pub struct Collector {
    limits: Limits,
    hosts: HashMap<HostId, Entry>,
    /// Jobs handed out and not reported back yet (also for hosts removed
    /// since: their jobs still run).
    in_flight: HashSet<Job>,
    paused: bool,
    /// The last time [`Collector::due`] ran, to notice a sleep.
    last_seen: Option<i64>,
}

/// FNV-1a over the id's bytes: the same for a host on every run and
/// every computer (unlike `RandomState`).
fn stable_hash(host: HostId) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in host.0.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Where in an interval of `interval_ms` the host's jobs fall.
fn offset(host: HostId, interval_ms: i64) -> i64 {
    (stable_hash(host) % interval_ms.max(1) as u64) as i64
}

/// The wait after `failures` failures in a row (at least one).
fn backoff_ms(failures: u32) -> i64 {
    let doublings = failures.saturating_sub(1).min(16);
    (BACKOFF_FIRST_MS << doublings).min(BACKOFF_MAX_MS)
}

impl Collector {
    pub fn new(limits: Limits) -> Self {
        Collector {
            limits: limits.clamped(),
            ..Default::default()
        }
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Changes the limits (clamped into their ranges). Jobs already in
    /// flight keep running; a host due later than the new interval allows
    /// is moved up.
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits.clamped();
        let Some(seen) = self.last_seen else {
            return;
        };
        let limits = self.limits;
        for kind in [Kind::Status, Kind::Metrics] {
            for (id, e) in self.hosts.iter_mut() {
                let interval = interval_of(limits, &e.polled, kind);
                let t = e.track(kind);
                if t.failures == 0 && !t.resting && t.next.is_some_and(|n| n > seen + interval) {
                    t.next = Some(seen + offset(*id, interval));
                }
            }
        }
    }

    /// The hosts to watch. Hosts already known keep their schedule; new
    /// ones start at their offset in the next interval; removed ones are
    /// forgotten (a job of theirs still in flight counts until it is done).
    pub fn set_hosts(&mut self, hosts: Vec<Polled>) {
        let mut old = std::mem::take(&mut self.hosts);
        for p in hosts {
            let entry = match old.remove(&p.host) {
                Some(mut e) => {
                    if !p.wants_metrics() {
                        e.metrics = Track::default();
                    }
                    e.polled = p;
                    e
                }
                None => Entry {
                    polled: p,
                    status: Track::default(),
                    metrics: Track::default(),
                },
            };
            self.hosts.insert(entry.polled.host, entry);
        }
    }

    /// Stops the host's metrics probes until [`Collector::unpark`]. A probe
    /// that fails with [`ProbeError::NeedsSignIn`] or
    /// [`ProbeError::HostKeyChanged`] does this by itself.
    pub fn park(&mut self, host: HostId) {
        if let Some(e) = self.hosts.get_mut(&host) {
            e.metrics.parked = true;
        }
    }

    /// Stops the host's metrics probes until `until_ms` (or
    /// [`Collector::unpark`]): for a host that answers but gives no
    /// metrics. A probe already in flight still reports back.
    pub fn park_until(&mut self, host: HostId, until_ms: i64) {
        if let Some(e) = self.hosts.get_mut(&host) {
            e.metrics.next = Some(until_ms);
            e.metrics.resting = true;
            e.metrics.woken = false;
        }
    }

    /// When the host's metrics probes are parked until, if they are.
    pub fn parked_until(&self, host: HostId) -> Option<i64> {
        self.hosts
            .get(&host)
            .filter(|e| e.metrics.resting)
            .and_then(|e| e.metrics.next)
    }

    /// Lets the host's metrics probes run again (its connection data
    /// changed): the next one is due at its offset in the next interval,
    /// with no backoff left.
    pub fn unpark(&mut self, host: HostId) {
        if let Some(e) = self.hosts.get_mut(&host)
            && (e.metrics.parked || e.metrics.resting)
        {
            e.metrics = Track::default();
        }
    }

    /// Whether the host's metrics probes are parked.
    pub fn is_parked(&self, host: HostId) -> bool {
        self.hosts.get(&host).is_some_and(|e| e.metrics.parked)
    }

    /// The watched host `host`, if any.
    pub fn polled(&self, host: HostId) -> Option<&Polled> {
        self.hosts.get(&host).map(|e| &e.polled)
    }

    /// How many jobs are in flight (up/down checks, metrics probes).
    pub fn in_flight(&self) -> (usize, usize) {
        let metrics = self
            .in_flight
            .iter()
            .filter(|j| j.kind() == Kind::Metrics)
            .count();
        (self.in_flight.len() - metrics, metrics)
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Stops handing out jobs (the workspace locked). Jobs in flight are
    /// still reported back with [`Collector::done`].
    pub fn pause(&mut self) {
        self.paused = true;
    }

    /// Hands out jobs again. After more than an interval asleep, the hosts
    /// that missed a whole interval are rescheduled across the next one.
    pub fn resume(&mut self, now_ms: i64) {
        if !self.paused {
            return;
        }
        self.paused = false;
        self.wake(now_ms);
        self.last_seen = Some(now_ms);
    }

    fn cap(&self, kind: Kind) -> usize {
        usize::from(match kind {
            Kind::Status => self.limits.status_parallel,
            Kind::Metrics => self.limits.metrics_parallel,
        })
    }

    /// For each kind whose interval passed since [`Collector::due`] last
    /// ran: hosts that missed a whole interval are due again at their own
    /// place in the coming interval, not all at once. A host is moved at
    /// most once until its job runs (so calls that keep coming a little
    /// more than an interval apart still run every host). Hosts due later
    /// (backing off) keep their time. Hosts that came due during the gap
    /// but less than an interval ago run now, within the parallel limits.
    fn wake(&mut self, now_ms: i64) {
        let Some(seen) = self.last_seen else {
            return;
        };
        let asleep = now_ms - seen;
        let limits = self.limits;
        for kind in [Kind::Status, Kind::Metrics] {
            for e in self.hosts.values_mut() {
                let interval = interval_of(limits, &e.polled, kind);
                if asleep <= interval {
                    continue;
                }
                let t = e.track(kind);
                if let Some(n) = t.next
                    && !t.woken
                    && n + interval <= now_ms
                {
                    // The host's own slot in the coming interval: hosts
                    // keep their places, so they stay spread out.
                    t.next = Some(n + (now_ms - n + interval - 1) / interval * interval);
                    t.woken = true;
                }
            }
        }
    }

    /// The jobs to start now, within the parallel limits. Each is in flight
    /// until reported with [`Collector::done`]. Empty while paused.
    pub fn due(&mut self, now_ms: i64) -> Vec<Job> {
        if self.paused {
            return Vec::new();
        }
        // The computer slept (or the caller stalled) without a pause.
        self.wake(now_ms);
        self.last_seen = Some(now_ms);
        let mut jobs = Vec::new();
        let limits = self.limits;
        for kind in [Kind::Status, Kind::Metrics] {
            let cap = self.cap(kind);
            let running = self.in_flight.iter().filter(|j| j.kind() == kind).count();
            let mut ready: Vec<(i64, HostId)> = Vec::new();
            for (id, e) in self.hosts.iter_mut() {
                if kind == Kind::Metrics && (!e.polled.wants_metrics() || e.metrics.parked) {
                    continue;
                }
                let interval = interval_of(limits, &e.polled, kind);
                let t = e.track(kind);
                let next = *t.next.get_or_insert(now_ms + offset(*id, interval));
                if next <= now_ms && !self.in_flight.contains(&kind.job(*id)) {
                    ready.push((next, *id));
                }
            }
            // Waiting longest first; the id breaks ties so runs repeat.
            ready.sort_unstable();
            for (_, id) in ready.into_iter().take(cap.saturating_sub(running)) {
                let job = kind.job(id);
                self.in_flight.insert(job);
                jobs.push(job);
            }
        }
        jobs
    }

    /// Reports a job handed out by [`Collector::due`] as finished. A
    /// success schedules the next one an interval after this one was due
    /// (keeping the host's place in the interval when it ran late); a
    /// failure backs off, and a probe that needs the user parks the host's
    /// metrics. Unknown or repeated reports are ignored.
    pub fn done(&mut self, job: Job, result: Result<HostSample, ProbeError>, now_ms: i64) {
        if !self.in_flight.remove(&job) {
            return;
        }
        let kind = job.kind();
        let limits = self.limits;
        let Some(e) = self.hosts.get_mut(&job.host()) else {
            return;
        };
        let interval = interval_of(limits, &e.polled, kind);
        let t = e.track(kind);
        t.woken = false;
        t.resting = false;
        match result {
            Ok(_) => {
                t.failures = 0;
                let slot = t.next.unwrap_or(now_ms);
                // The host's first slot after now (the next one when on
                // time; a later one when the job ran late).
                let behind = (now_ms - slot).max(0);
                let slots = behind / interval + 1;
                t.next = Some(slot + slots * interval);
            }
            Err(e) => {
                t.failures = t.failures.saturating_add(1);
                t.next = Some(now_ms + backoff_ms(t.failures).max(interval));
                if kind == Kind::Metrics
                    && matches!(e, ProbeError::NeedsSignIn | ProbeError::HostKeyChanged)
                {
                    t.parked = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_to_five_minutes() {
        assert_eq!(backoff_ms(1), 60_000);
        assert_eq!(backoff_ms(2), 120_000);
        assert_eq!(backoff_ms(3), 240_000);
        assert_eq!(backoff_ms(4), 300_000);
        assert_eq!(backoff_ms(u32::MAX), 300_000);
    }

    #[test]
    fn hash_is_stable() {
        let id = HostId(uuid::Uuid::from_bytes([7; 16]));
        assert_eq!(stable_hash(id), stable_hash(id));
        // FNV-1a of sixteen 0x07 bytes, fixed so a change is noticed.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for _ in 0..16 {
            h ^= 7;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        assert_eq!(stable_hash(id), h);
        assert!(offset(id, 30_000) < 30_000);
    }
}
