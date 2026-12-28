// SPDX-License-Identifier: AGPL-3.0-or-later
//! Monitoring on the server: the Dashboard's probe (`opnterm_metrics`),
//! run every minute for each host of the workspaces the server was handed
//! with "Collect metrics" on, so its status and metrics are current when
//! no device is on. The apps show, per host, whichever sample is newer
//! (theirs or the server's).
//!
//! Each host is checked at its own interval (the "Status checks" setting,
//! 30 s to an hour, 60 s unless an app says otherwise). With status checks
//! off the server never signs in: it only checks that the host answers,
//! like it does for a Telnet host, so hosts running Fail2Ban are left in
//! peace.
//!
//! Like the apps: one kept SSH connection per host, at most
//! [`PROBES_AT_ONCE`] probes at a time, nothing asked, an unknown or
//! changed host key never trusted. Telnet hosts get up/down only.
//!
//! Samples are kept 30 days: every one for a day, then one per 15
//! minutes. Alerts are the "needs attention" rules, served with the
//! metrics and shown in the apps (webhook and email alerts are for a later
//! release).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State as S};
use opnterm_core::ids::HostId;
use opnterm_core::inherit::{MonitorScope, monitor_scope};
use opnterm_core::model::{Host, Protocol};
use opnterm_metrics::api::{
    HISTORY_SECS, HostMetrics, MetricsHistory, NotChecking, ServerMetrics, Waiting,
};
use opnterm_metrics::{
    AlertScope, CHECK_TIMEOUT, HostSample, HostStatus, SampleSource, attention_in, parse_probe,
    probe_command_in, tcp_check_addrs,
};
use opnterm_proto::ErrorCode;
use opnterm_ssh::client::SshClient;
use opnterm_sync::snapshot::OpenedWorkspace;
use rusqlite::params;
use serde::Deserialize;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::connect::Failure;
use super::whose::{self, Whose};
use super::work::{self, Mark, WorkError};
use crate::api::{AuthUser, State};
use crate::error::AppError;
use crate::hub::open;
use crate::shared::guests;

/// How often the monitor looks for hosts that are due. A host's own
/// interval (30 s and up) is a multiple of it in practice.
pub const TICK: Duration = Duration::from_secs(30);
/// SSH probes at once, across the server.
pub const PROBES_AT_ONCE: usize = 4;
/// How long the probe may run.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Samples older than this are thinned to one per [`THIN_BUCKET_MS`].
const FULL_DETAIL_MS: i64 = 24 * 60 * 60 * 1000;
const THIN_BUCKET_MS: i64 = 15 * 60 * 1000;
/// The history the attention rules look at.
const ATTENTION_WINDOW_MS: i64 = 20 * 60 * 1000;
/// Most samples one history call returns.
const HISTORY_LIMIT: i64 = 5000;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Default)]
struct HostState {
    /// Kept between probes, so it is one sign-in, not one a minute.
    client: Option<(Arc<SshClient>, Mark)>,
    /// A probe of it is running.
    busy: bool,
    /// When its last check started: the next one is due an interval later.
    last_check: Option<std::time::Instant>,
    /// Since when it has needed attention.
    alert_since: Option<i64>,
    /// Why the last check didn't connect (the relay's rules refuse the
    /// address, say), until a check records a sample again.
    refused: Option<String>,
}

/// What the monitor holds in memory.
pub struct Monitor {
    hosts: Mutex<HashMap<(Whose, Uuid), HostState>>,
    probes: Arc<Semaphore>,
}

impl Default for Monitor {
    fn default() -> Self {
        Monitor {
            hosts: Mutex::new(HashMap::new()),
            probes: Arc::new(Semaphore::new(PROBES_AT_ONCE)),
        }
    }
}

impl Monitor {
    pub fn forget_user(&self, uid: &str) {
        lock(&self.hosts).retain(|(w, _), _| !matches!(w, Whose::Account(u) if u == uid));
    }

    fn refused(&self, whose: &Whose, host: Uuid) -> Option<String> {
        lock(&self.hosts)
            .get(&(whose.clone(), host))
            .and_then(|h| h.refused.clone())
    }

    fn set_refused(&self, key: &(Whose, Uuid), why: Option<String>) {
        if let Some(h) = lock(&self.hosts).get_mut(key) {
            h.refused = why;
        }
    }

    fn alert_since(&self, whose: &Whose, host: Uuid) -> Option<i64> {
        lock(&self.hosts)
            .get(&(whose.clone(), host))
            .and_then(|h| h.alert_since)
    }

    /// Marks the host busy and starts its interval; `false` when a probe
    /// of it is still running, or its interval has not passed.
    fn begin(&self, key: &(Whose, Uuid), every: Duration) -> bool {
        let mut m = lock(&self.hosts);
        let h = m.entry(key.clone()).or_default();
        let now = std::time::Instant::now();
        if h.busy
            || !is_due(
                h.last_check.map(|t| now.duration_since(t)),
                every,
                work::tick(TICK),
            )
        {
            return false;
        }
        h.busy = true;
        h.last_check = Some(now);
        true
    }
}

/// Whether a host last checked `since` ago is due again with checks `every`
/// apart, looked at every `tick`: half a tick early counts, so a 60 s
/// interval on a 30 s tick is every second tick, not every third.
pub(crate) fn is_due(since: Option<Duration>, every: Duration, tick: Duration) -> bool {
    since.is_none_or(|s| s + tick / 2 >= every)
}

/// Seconds between checks of a host with status checks off, and what an
/// interval is kept between.
const DEFAULT_STATUS_SECS: u32 = 60;
const STATUS_SECS: std::ops::RangeInclusive<u32> = 30..=3600;

/// A host the server checks.
struct Watched {
    whose: Whose,
    host: Uuid,
    protocol: Protocol,
    address: String,
    scope: MonitorScope,
}

impl Watched {
    fn key(&self) -> (Whose, Uuid) {
        (self.whose.clone(), self.host)
    }
}

/// `host` when the server checks it: "Collect metrics" on, in the host or
/// what its folders and workspace pass down, and SSH, Telnet
/// or PowerShell.
fn watched(whose: &Whose, host: &Host, w: &OpenedWorkspace) -> Option<Watched> {
    let scope = monitor_scope(host, &w.snap.folders, &w.workspace.defaults);
    let runs = matches!(
        host.protocol,
        Protocol::Ssh | Protocol::Telnet | Protocol::WinRm
    );
    (scope.metrics && runs).then(|| Watched {
        whose: whose.clone(),
        host: host.id.0,
        protocol: host.protocol,
        address: host.address.trim().to_string(),
        scope,
    })
}

/// The hosts the server checks for `whose`.
async fn watched_of(state: &State, whose: &Whose) -> Result<Vec<Watched>, AppError> {
    let all = open::workspaces_of(state, whose).await?;
    Ok(all
        .iter()
        .flat_map(|w| w.snap.hosts.iter().filter_map(|h| watched(whose, h, w)))
        .collect())
}

/// "Collect metrics" was turned off for `host`: an alert the server raised
/// ends now (#127). A deleted host's notices are left as they are.
async fn end_alert(state: &State, whose: &Whose, host: Uuid) {
    let Ok((_, h)) = open::host_of(state, whose, host).await else {
        return;
    };
    let (w, address) = (whose.clone(), h.address.trim().to_string());
    let ended = state
        .db
        .call(move |c| crate::notify::host_state(c, &w, host, &address, None))
        .await;
    match ended {
        Ok(true) => crate::notify::wake(state),
        Ok(false) => {}
        Err(e) => tracing::warn!("could not end an alert: {e}"),
    }
}

/// The time between checks: the host's interval, or the default one with
/// status checks off (the up/down check is cheap).
fn every(scope: &MonitorScope) -> Duration {
    let secs = scope.status_check_secs.unwrap_or(DEFAULT_STATUS_SECS);
    work::tick(Duration::from_secs(u64::from(
        secs.clamp(*STATUS_SECS.start(), *STATUS_SECS.end()),
    )))
}

/// Checks the monitored hosts, each at its own interval, for as long as
/// the server runs.
pub fn spawn(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(work::tick(TICK));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut rounds: u64 = 0;
        loop {
            tick.tick().await;
            round(&state).await;
            rounds += 1;
            if rounds % 60 == 1 {
                let _ = prune(&state).await;
            }
        }
    });
}

/// One round: starts a check of each monitored host that is due and not
/// still busy.
pub async fn round(state: &State) {
    let Ok(everyone) = whose::all(state).await else {
        return;
    };
    let mut all = Vec::new();
    for whose in everyone {
        if whose::permitted(state, &whose).await.unwrap_or(false) {
            // One the server can't open has nothing to check.
            all.extend(watched_of(state, &whose).await.unwrap_or_default());
        }
    }
    let keys: HashSet<(Whose, Uuid)> = all.iter().map(Watched::key).collect();
    // Hosts no longer watched: close their connections.
    let mut gone = Vec::new();
    lock(&state.monitor.hosts).retain(|k, _| {
        let stays = keys.contains(k);
        if !stays {
            gone.push(k.clone());
        }
        stays
    });
    for (whose, host) in gone {
        end_alert(state, &whose, host).await;
    }
    for k in all {
        let key = k.key();
        if !state.monitor.begin(&key, every(&k.scope)) {
            continue;
        }
        let state = state.clone();
        tokio::spawn(async move {
            match check(&state, &k).await {
                Ok(s) => {
                    state.monitor.set_refused(&key, None);
                    let _ = save(&state, &k, &s).await;
                }
                Err(why) => state.monitor.set_refused(&key, why),
            }
            if let Some(h) = lock(&state.monitor.hosts).get_mut(&key) {
                h.busy = false;
            }
        });
    }
}

fn sample(host: Uuid, status: HostStatus) -> HostSample {
    HostSample {
        host: HostId(host),
        at_ms: now_ms(),
        source: SampleSource::Server,
        status,
        rtt_ms: None,
        probe: None,
        refused: false,
        issue: None,
    }
}

/// Checks one host. `Err`: the server won't, and nothing is recorded;
/// with why when it refused (shown on the Dashboard), `None` when it is
/// shutting down.
async fn check(state: &State, k: &Watched) -> Result<HostSample, Option<String>> {
    let refused = |e: WorkError| Some(e.text());
    // Telnet and PowerShell have no probe, and with status checks off the server does not
    // sign in to an SSH host either: it only checks that the host answers.
    let ready = work::ready(state, &k.whose, k.host)
        .await
        .map_err(refused)?;
    if k.protocol != Protocol::Ssh || k.scope.status_check_secs.is_none() {
        let addrs = super::live::route(state, &k.whose, k.host, &ready.target)
            .await
            .map_err(|e| refused(work::refused(e)))?;
        drop(ready);
        let mut s = sample(k.host, HostStatus::Down);
        if let Ok(rtt) = tcp_check_addrs(&addrs, CHECK_TIMEOUT).await {
            s.status = HostStatus::Up;
            s.rtt_ms = Some(rtt.as_millis().min(u32::MAX as u128) as u32);
        }
        return Ok(s);
    }
    let Ok(_permit) = state.monitor.probes.clone().acquire_owned().await else {
        return Err(None);
    };
    let key = k.key();
    // Not a connection from before the host was changed.
    let kept = lock(&state.monitor.hosts)
        .get(&key)
        .and_then(|h| h.client.clone())
        .filter(|(c, mark)| !c.is_closed() && *mark == ready.mark);
    let client = match kept {
        Some((c, _)) => c,
        None => match work::ssh_to(state, &k.whose, ready).await {
            Ok((c, mark)) => {
                if let Some(h) = lock(&state.monitor.hosts).get_mut(&key) {
                    h.client = Some((c.clone(), mark));
                }
                c
            }
            Err(e @ (WorkError::Refused(_) | WorkError::Deleted)) => return Err(refused(e)),
            Err(WorkError::Host(f)) => {
                return Ok(sample(
                    k.host,
                    match f {
                        Failure::HostKeyUnknown { .. }
                        | Failure::SignIn(_)
                        | Failure::Refused(_) => HostStatus::NeedsSignIn,
                        Failure::HostKeyChanged { .. } => HostStatus::HostKeyChanged,
                        Failure::Failed(_) => HostStatus::Down,
                    },
                ));
            }
        },
    };
    let started = std::time::Instant::now();
    let out = tokio::time::timeout(
        PROBE_TIMEOUT,
        client.exec_output(&probe_command_in(&k.scope.watch_paths, k.scope.job_alerts)),
    )
    .await;
    let mut s = sample(k.host, HostStatus::Up);
    match out {
        Ok(Ok(o)) => {
            s.probe = Some(parse_probe(&String::from_utf8_lossy(&o.stdout)));
            s.rtt_ms = Some(started.elapsed().as_millis().min(u32::MAX as u128) as u32);
        }
        _ => {
            // The connection broke: next round connects again.
            if let Some(h) = lock(&state.monitor.hosts).get_mut(&key) {
                h.client = None;
            }
            client.close().await;
            s.status = HostStatus::Down;
        }
    }
    Ok(s)
}

/// What the alert rules look at for a host: metrics on, its ignore list,
/// Container alerts and Scheduled job alerts.
fn alert_scope(s: &MonitorScope) -> AlertScope<'_> {
    AlertScope {
        probe: s.metrics,
        ignore_mounts: &s.ignore_mounts,
        containers: s.containers,
        jobs: s.job_alerts,
        main_mount: s.main_mount.as_deref(),
    }
}

/// Stores a sample and updates the host's alert.
async fn save(state: &State, k: &Watched, s: &HostSample) -> Result<(), AppError> {
    let json = serde_json::to_string(s).map_err(AppError::internal)?;
    let (w, h, at) = (k.whose.clone(), k.host.to_string(), s.at_ms);
    let history = state
        .db
        .call(move |c| {
            let (user, ws) = w.columns();
            c.execute(
                "INSERT INTO metrics_samples (user_id, workspace, host, at_ms, sample)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![user, ws, h, at, json],
            )?;
            recent(c, &w, &h, at - ATTENTION_WINDOW_MS, at)
        })
        .await?;
    // Only hosts with metrics on are checked at all, so the probe rules
    // apply, minus the mounts on the host's ignore list.
    let scope = alert_scope(&k.scope);
    let reasons = attention_in(s, &history, s.at_ms, &scope);
    let needs = !reasons.is_empty();
    // A push and a notice when it starts and when it ends (#111).
    let why = reasons.first().map(reason);
    let (w, host, address) = (k.whose.clone(), k.host, k.address.clone());
    let changed = state
        .db
        .call(move |c| crate::notify::host_state(c, &w, host, &address, why.as_deref()))
        .await?;
    if changed {
        crate::notify::wake(state);
    }
    if let Some(hs) = lock(&state.monitor.hosts).get_mut(&k.key()) {
        hs.alert_since = match (needs, hs.alert_since) {
            (true, None) => Some(s.at_ms),
            (true, since) => since,
            (false, _) => None,
        };
    }
    Ok(())
}

/// A short reason, for a notice ("disk / is 96% full").
fn reason(a: &opnterm_metrics::Attention) -> String {
    use opnterm_metrics::Attention as A;
    match a {
        A::Down => "it is down".into(),
        A::CpuHigh => "CPU is high".into(),
        A::MemHigh => "memory is high".into(),
        A::DiskHigh { mount, percent, .. } => format!("disk {mount} is {percent}% full"),
        A::Container { name, .. } => format!("container {name} is not healthy"),
        A::Job { name, .. } => format!("scheduled job {name} failed"),
        A::NeedsSignIn => "it needs a sign-in".into(),
        A::HostKeyChanged => "its host key changed".into(),
    }
}

/// Samples in `[from, before)`, oldest first.
fn recent(
    c: &rusqlite::Connection,
    whose: &Whose,
    host: &str,
    from: i64,
    before: i64,
) -> Result<Vec<HostSample>, AppError> {
    let mut st = c.prepare(
        "SELECT sample FROM metrics_samples WHERE whose = ?1 AND host = ?2 AND at_ms >= ?3
         AND at_ms < ?4 ORDER BY at_ms LIMIT ?5",
    )?;
    let rows = st.query_map(
        params![whose.key(), host, from, before, HISTORY_LIMIT],
        |r| r.get::<_, String>(0),
    )?;
    let mut out = Vec::new();
    for r in rows {
        if let Ok(s) = serde_json::from_str::<HostSample>(&r?) {
            out.push(s);
        }
    }
    Ok(out)
}

/// Drops samples older than 30 days, and thins those older than a day.
pub async fn prune(state: &State) -> Result<usize, AppError> {
    let now = now_ms();
    state
        .db
        .call(move |c| {
            let mut gone = c.execute(
                "DELETE FROM metrics_samples WHERE at_ms < ?1",
                [now - HISTORY_SECS * 1000],
            )?;
            gone += c.execute(
                "DELETE FROM metrics_samples WHERE at_ms < ?1 AND rowid NOT IN (
                     SELECT MIN(rowid) FROM metrics_samples WHERE at_ms < ?1
                     GROUP BY whose, host, at_ms / ?2)",
                params![now - FULL_DETAIL_MS, THIN_BUCKET_MS],
            )?;
            Ok(gone)
        })
        .await
}

/// A host's latest sample and the ones before it within the attention
/// window.
type Found = (HostSample, Vec<HostSample>);

/// `GET /v1/metrics`: the latest sample of each host the server monitors
/// for this account and the shared workspaces it is in, and what needs attention; for hosts it is to check
/// with no sample yet, and when it checks none, why (#73).
pub async fn latest(S(state): S<State>, user: AuthUser) -> Result<Json<ServerMetrics>, AppError> {
    let now = now_ms();
    let mut not_checking = None;
    let mut watched = Vec::new();
    for whose in whose::seen_by(&state, &user.uid).await? {
        match (watched_of(&state, &whose).await, &whose) {
            (Ok(w), _) => watched.extend(w),
            // Said with the reasons, not as an error: the apps ask this every
            // minute.
            (Err(AppError::Api(ErrorCode::NotMoved, _)), Whose::Account(_)) => {
                not_checking = Some(NotChecking::NotMoved);
            }
            // Deleted, or its key is lost, until a member hands it over again.
            (Err(AppError::Api(ErrorCode::NotMoved | ErrorCode::NotFound, _)), _) => {}
            (Err(e), _) => return Err(e),
        }
    }
    // Single hosts others share, by the name they have here.
    let mut guests = HashMap::new();
    for (id, whose, host) in guests::accepted(&state, &user.uid).await? {
        // Not readable now: nothing to show, as for any other.
        let of = watched_of(&state, &whose).await.unwrap_or_default();
        if let Some(w) = of.into_iter().find(|w| w.host == host) {
            guests.insert((w.whose.key(), host), id);
            watched.push(w);
        }
    }
    let rows: Vec<(Watched, Option<Found>)> = state
        .db
        .call(move |c| {
            let mut out = Vec::new();
            for k in watched {
                let h = k.host.to_string();
                let last: Option<String> = c
                    .query_row(
                        "SELECT sample FROM metrics_samples WHERE whose = ?1 AND host = ?2
                         ORDER BY at_ms DESC LIMIT 1",
                        params![k.whose.key(), h],
                        |r| r.get(0),
                    )
                    .ok();
                let latest = last.and_then(|j| serde_json::from_str::<HostSample>(&j).ok());
                let found = match latest {
                    Some(s) => {
                        let from = s.at_ms - ATTENTION_WINDOW_MS;
                        let history = recent(c, &k.whose, &h, from, s.at_ms)?;
                        Some((s, history))
                    }
                    None => None,
                };
                out.push((k, found));
            }
            Ok(out)
        })
        .await?;
    let mut hosts = Vec::new();
    let mut waiting = Vec::new();
    for (k, found) in rows {
        let id = k.host;
        let guest = guests.get(&(k.whose.key(), id)).copied();
        let shown = HostId(guest.unwrap_or(id));
        let Some((mut latest, history)) = found else {
            let refused = state.monitor.refused(&k.whose, id);
            waiting.push(Waiting {
                host: shown,
                // The reason may name a jump host.
                refused: refused.map(|why| guest.map_or(why, |_| guests::CLOSED.into())),
            });
            continue;
        };
        let scope = alert_scope(&k.scope);
        let attention = attention_in(&latest, &history, now, &scope);
        latest.host = shown;
        hosts.push(HostMetrics {
            alert_since_ms: if attention.is_empty() {
                None
            } else {
                state.monitor.alert_since(&k.whose, id)
            },
            attention,
            latest,
        });
    }
    Ok(Json(ServerMetrics {
        hosts,
        not_checking,
        waiting,
        monitoring_off: false,
    }))
}

#[derive(Deserialize)]
pub struct Since {
    #[serde(default)]
    since: i64,
}

/// `GET /v1/metrics/{host}?since=`: one host's samples, oldest first.
pub async fn history(
    S(state): S<State>,
    user: AuthUser,
    Path(host): Path<String>,
    Query(q): Query<Since>,
) -> Result<Json<MetricsHistory>, AppError> {
    let host = Uuid::parse_str(&host).map_err(|_| AppError::code(ErrorCode::NotFound))?;
    open::require_moved(&state, &user.uid).await?;
    let (uid, h) = (user.uid.clone(), host.to_string());
    let guest = guests::original(&state, &user.uid, host).await?;
    let samples = state
        .db
        .call(move |c| {
            let mut all = Vec::new();
            if let Some((whose, original)) = guest {
                all = recent(c, &whose, &original.to_string(), q.since, i64::MAX)?;
                all.iter_mut().for_each(|s| s.host = HostId(host));
                return Ok(all);
            }
            for whose in Whose::seen_by(c, &uid)? {
                all.extend(recent(c, &whose, &h, q.since, i64::MAX)?);
            }
            Ok(all)
        })
        .await?;
    Ok(Json(MetricsHistory { samples }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK30: Duration = Duration::from_secs(30);

    fn due(since: Option<u64>, every: u64) -> bool {
        is_due(
            since.map(Duration::from_secs),
            Duration::from_secs(every),
            TICK30,
        )
    }

    #[test]
    fn status_interval_respected() {
        // Never checked: due now, whatever the interval.
        assert!(due(None, 3600));
        // 30 s: every tick. 60 s: every second tick (the tick before is a
        // hair under 60 s of wall clock, which counts).
        assert!(due(Some(30), 30));
        assert!(!due(Some(30), 60));
        assert!(due(Some(59), 60));
        assert!(due(Some(60), 60));
        // Longer intervals wait for their time.
        assert!(!due(Some(240), 300));
        assert!(due(Some(285), 300));
        assert!(!due(Some(1800), 3600));
        assert!(due(Some(3600), 3600));
    }

    fn scope(job_alerts: bool) -> MonitorScope {
        MonitorScope {
            metrics: true,
            ignore_mounts: Vec::new(),
            containers: true,
            job_alerts,
            main_mount: None,
            watch_paths: Vec::new(),
            status_check_secs: Some(60),
        }
    }

    #[test]
    fn an_interval_is_kept_in_bounds() {
        let of = |secs| {
            every(&MonitorScope {
                status_check_secs: secs,
                ..scope(false)
            })
            .as_secs()
        };
        assert_eq!(of(None), 60, "off: only whether it answers");
        assert_eq!(
            (of(Some(5)), of(Some(300)), of(Some(90_000))),
            (30, 300, 3600)
        );
    }

    fn failing() -> HostSample {
        let probe = parse_probe(
            "@@uptime\n100.0 1.0\n@@jobs\n@@opnterm-failed certbot.timer\nResult=exit-code\nExecMainStatus=1\n\
             @@opnterm-failed backup.timer\nResult=timeout\nExecMainStatus=0\n@@end\n",
        );
        HostSample {
            probe: Some(probe),
            ..sample(Uuid::nil(), HostStatus::Up)
        }
    }

    #[test]
    fn a_failed_job_raises_one_alert_each_only_where_job_alerts_is_on() {
        let s = failing();
        let on = attention_in(&s, &[], s.at_ms, &alert_scope(&scope(true)));
        let names: Vec<String> = on.iter().map(reason).collect();
        assert_eq!(
            names,
            vec![
                "scheduled job certbot failed",
                "scheduled job backup failed"
            ]
        );
        assert!(attention_in(&s, &[], s.at_ms, &alert_scope(&scope(false))).is_empty());
        let mut no_metrics = scope(true);
        no_metrics.metrics = false;
        assert!(attention_in(&s, &[], s.at_ms, &alert_scope(&no_metrics)).is_empty());
        let ok = HostSample {
            probe: Some(parse_probe("@@uptime\n100.0 1.0\n@@jobs\n@@end\n")),
            ..sample(Uuid::nil(), HostStatus::Up)
        };
        assert!(attention_in(&ok, &[], ok.at_ms, &alert_scope(&scope(true))).is_empty());
    }

    #[test]
    fn the_failed_jobs_check_only_runs_where_job_alerts_is_on() {
        let on = probe_command_in(&scope(true).watch_paths, scope(true).job_alerts);
        let off = probe_command_in(&scope(false).watch_paths, scope(false).job_alerts);
        assert!(on.contains("@@jobs") && on.ends_with("echo '@@end'\n"));
        assert!(!off.contains("@@jobs") && !off.contains("list-timers"));
        assert_eq!(off, opnterm_metrics::probe_command(&[]));
    }

    #[test]
    fn begin_waits_for_the_interval() {
        let m = Monitor::default();
        let key = (Whose::Shared(Uuid::nil()), Uuid::nil());
        let every = Duration::from_secs(3600);
        assert!(m.begin(&key, every));
        // Still busy.
        assert!(!m.begin(&key, every));
        lock(&m.hosts).get_mut(&key).unwrap().busy = false;
        // Finished, but not due for an hour.
        assert!(!m.begin(&key, every));
        // A shorter setting, applied at once: the host was last checked
        // just now, so even a 30 s one waits.
        assert!(!m.begin(&key, Duration::from_secs(30)));
    }
}
