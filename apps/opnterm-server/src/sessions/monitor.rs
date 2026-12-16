// SPDX-License-Identifier: AGPL-3.0-or-later
//! Monitoring on the server (level 2): the Dashboard's probe
//! (`opnterm_metrics`), run every minute for each host whose credential is
//! kept with "Collect metrics" on, so its status and metrics are current
//! when no device is on. The apps show, per host, whichever sample is
//! newer (theirs or the server's).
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
use opnterm_metrics::api::{
    HISTORY_SECS, HostMetrics, MetricsHistory, NotChecking, ServerMetrics, Waiting,
};
use opnterm_metrics::{
    AlertScope, CHECK_TIMEOUT, HostSample, HostStatus, SampleSource, attention_in, parse_probe,
    probe_command_in, tcp_check_addrs,
};
use opnterm_proto::ErrorCode;
use opnterm_proto::server_sessions::{Level, Protocol};
use opnterm_ssh::client::SshClient;
use rusqlite::params;
use serde::Deserialize;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::connect::Failure;
use super::stored::{self, Kept};
use super::work::{self, WorkError};
use crate::api::{AuthUser, State};
use crate::error::AppError;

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
    client: Option<Arc<SshClient>>,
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
    hosts: Mutex<HashMap<(String, Uuid), HostState>>,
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
    pub fn forget_host(&self, uid: &str, host: Uuid) {
        lock(&self.hosts).remove(&(uid.to_string(), host));
    }

    pub fn forget_user(&self, uid: &str) {
        lock(&self.hosts).retain(|(u, _), _| u != uid);
    }

    pub fn forget_all(&self) {
        lock(&self.hosts).clear();
    }

    fn refused(&self, uid: &str, host: Uuid) -> Option<String> {
        lock(&self.hosts)
            .get(&(uid.to_string(), host))
            .and_then(|h| h.refused.clone())
    }

    fn set_refused(&self, key: &(String, Uuid), why: Option<String>) {
        if let Some(h) = lock(&self.hosts).get_mut(key) {
            h.refused = why;
        }
    }

    fn alert_since(&self, uid: &str, host: Uuid) -> Option<i64> {
        lock(&self.hosts)
            .get(&(uid.to_string(), host))
            .and_then(|h| h.alert_since)
    }

    /// Marks the host busy and starts its interval; `false` when a probe
    /// of it is still running, or its interval has not passed.
    fn begin(&self, key: &(String, Uuid), every: Duration) -> bool {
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

/// The time between checks of `k`: its interval, or the default one with
/// status checks off (the up/down check is cheap).
fn every(k: &Kept) -> Duration {
    work::tick(Duration::from_secs(u64::from(
        k.status_secs.unwrap_or(stored::DEFAULT_STATUS_SECS),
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
    if state.sessions_key.is_none() {
        return;
    }
    // Monitoring off (#83): no checks, and no connections kept open.
    if !state
        .db
        .call(|c| super::monitoring_on(c))
        .await
        .unwrap_or(true)
    {
        lock(&state.monitor.hosts).clear();
        return;
    }
    let Ok(kept) = stored::all(state).await else {
        return;
    };
    let watched: HashSet<(String, Uuid)> = kept
        .iter()
        .filter(|k| k.metrics)
        .map(|k| (k.user.clone(), k.host))
        .collect();
    // Hosts no longer watched: close their connections.
    lock(&state.monitor.hosts).retain(|k, _| watched.contains(k));
    for k in kept.into_iter().filter(|k| k.metrics) {
        let key = (k.user.clone(), k.host);
        if !super::permitted(state, &k.user, Level::Stored)
            .await
            .unwrap_or(false)
            || !state.monitor.begin(&key, every(&k))
        {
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
async fn check(state: &State, k: &Kept) -> Result<HostSample, Option<String>> {
    let refused = |e: WorkError| Some(e.text());
    // Telnet has no probe, and with status checks off the server does not
    // sign in to an SSH host either: it only checks that the host answers.
    if k.protocol == Protocol::Telnet || k.status_secs.is_none() {
        let target = stored::open(state, &k.user, k.host)
            .await
            .map_err(|e| refused(work::refused(e)))?;
        let addrs = super::live::route(state, &k.user, k.host, Level::Stored, &target)
            .await
            .map_err(|e| refused(work::refused(e)))?;
        drop(target);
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
    let key = (k.user.clone(), k.host);
    let kept = lock(&state.monitor.hosts)
        .get(&key)
        .and_then(|h| h.client.clone())
        .filter(|c| !c.is_closed());
    let client = match kept {
        Some(c) => c,
        None => match work::ssh(state, &k.user, k.host).await {
            Ok(c) => {
                if let Some(h) = lock(&state.monitor.hosts).get_mut(&key) {
                    h.client = Some(c.clone());
                }
                c
            }
            Err(e @ WorkError::Refused(_)) => return Err(refused(e)),
            Err(WorkError::Host(f)) => {
                return Ok(sample(
                    k.host,
                    match f {
                        Failure::HostKeyUnknown { .. } | Failure::SignIn(_) => {
                            HostStatus::NeedsSignIn
                        }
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
        client.exec_output(&probe_command_in(&k.watch_paths, k.job_alerts)),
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

/// What the alert rules look at for a kept host: metrics on (hosts with
/// them off are only checked for answering), its ignore list, Container
/// alerts and Scheduled job alerts.
fn alert_scope(k: &Kept) -> AlertScope<'_> {
    AlertScope {
        probe: k.metrics,
        ignore_mounts: &k.ignore_mounts,
        containers: k.containers,
        jobs: k.job_alerts,
        main_mount: k.main_mount.as_deref(),
    }
}

/// Stores a sample and updates the host's alert.
async fn save(state: &State, k: &Kept, s: &HostSample) -> Result<(), AppError> {
    let json = serde_json::to_string(s).map_err(AppError::internal)?;
    let (u, h, at) = (k.user.clone(), k.host.to_string(), s.at_ms);
    let history = state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO metrics_samples (user_id, host, at_ms, sample) VALUES (?1, ?2, ?3, ?4)",
                params![u, h, at, json],
            )?;
            recent(c, &u, &h, at - ATTENTION_WINDOW_MS, at)
        })
        .await?;
    // Only hosts with metrics on are checked at all, so the probe rules
    // apply, minus the mounts on the host's ignore list.
    let scope = alert_scope(k);
    let reasons = attention_in(s, &history, s.at_ms, &scope);
    let needs = !reasons.is_empty();
    // A push and a notice when it starts and when it ends (#111).
    let why = reasons.first().map(reason);
    let (u, host) = (k.user.clone(), k.host);
    let changed = state
        .db
        .call(move |c| crate::notify::host_state(c, &u, host, why.as_deref()))
        .await?;
    if changed {
        crate::notify::wake(state);
    }
    if let Some(hs) = lock(&state.monitor.hosts).get_mut(&(k.user.clone(), k.host)) {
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
    user: &str,
    host: &str,
    from: i64,
    before: i64,
) -> Result<Vec<HostSample>, AppError> {
    let mut st = c.prepare(
        "SELECT sample FROM metrics_samples WHERE user_id = ?1 AND host = ?2 AND at_ms >= ?3
         AND at_ms < ?4 ORDER BY at_ms LIMIT ?5",
    )?;
    let rows = st.query_map(params![user, host, from, before, HISTORY_LIMIT], |r| {
        r.get::<_, String>(0)
    })?;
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
                     GROUP BY user_id, host, at_ms / ?2)",
                params![now - FULL_DETAIL_MS, THIN_BUCKET_MS],
            )?;
            Ok(gone)
        })
        .await
}

/// Why the server checks none of `uid`'s hosts, if it doesn't: the same
/// conditions as [`super::permitted`] at level 2, said apart.
async fn not_checking(state: &State, uid: &str) -> Result<Option<NotChecking>, AppError> {
    if state.sessions_key.is_none() {
        return Ok(Some(NotChecking::NoSessionsKey));
    }
    let uid = uid.to_string();
    let (kept_on, allowed) = state
        .db
        .call(move |c| {
            let allowed: bool = c
                .query_row(
                    "SELECT server_sessions FROM users WHERE id = ?1 AND disabled = 0",
                    [&uid],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            Ok((super::read_policy(c)?.stored, allowed))
        })
        .await?;
    Ok(if !kept_on {
        Some(NotChecking::KeptOff)
    } else if !allowed {
        Some(NotChecking::NotAllowed)
    } else {
        None
    })
}

/// A host's latest sample and the ones before it within the attention
/// window.
type Found = (HostSample, Vec<HostSample>, Scoped);

/// What a host's alerts are judged by (its stored scope).
type Scoped = (Vec<String>, bool, bool);
/// A stored host's id, ignore list, Container alerts and Job alerts.
type ScopeRow = (String, Option<String>, Option<bool>, Option<bool>);

/// `GET /v1/metrics`: the latest sample of each host this account's
/// server monitors, and what needs attention; for hosts it is to check
/// with no sample yet, and when it checks none, why (#73).
pub async fn latest(S(state): S<State>, user: AuthUser) -> Result<Json<ServerMetrics>, AppError> {
    let uid = user.uid.clone();
    let now = now_ms();
    let not_checking = not_checking(&state, &user.uid).await?;
    let monitoring_off = !state.db.call(|c| super::monitoring_on(c)).await?;
    let rows: Vec<(Uuid, Option<Found>)> = state
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT host, ignore_mounts, containers, job_alerts FROM stored_credentials
                 WHERE user_id = ?1 AND metrics = 1",
            )?;
            let hosts: Vec<ScopeRow> = st
                .query_map([&uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<_, _>>()?;
            let mut out = Vec::new();
            for (h, ignore, containers, jobs) in hosts {
                let ignore: Vec<String> = ignore
                    .and_then(|j| serde_json::from_str(&j).ok())
                    .unwrap_or_default();
                let scoped: Scoped = (ignore, containers.unwrap_or(true), jobs.unwrap_or(false));
                let last: Option<String> = c
                    .query_row(
                        "SELECT sample FROM metrics_samples WHERE user_id = ?1 AND host = ?2
                         ORDER BY at_ms DESC LIMIT 1",
                        params![uid, h],
                        |r| r.get(0),
                    )
                    .ok();
                let Ok(id) = Uuid::parse_str(&h) else {
                    continue;
                };
                let Some(latest) = last.and_then(|j| serde_json::from_str::<HostSample>(&j).ok())
                else {
                    out.push((id, None));
                    continue;
                };
                let history = recent(
                    c,
                    &uid,
                    &h,
                    latest.at_ms - ATTENTION_WINDOW_MS,
                    latest.at_ms,
                )?;
                out.push((id, Some((latest, history, scoped))));
            }
            Ok(out)
        })
        .await?;
    let mut hosts = Vec::new();
    let mut waiting = Vec::new();
    for (id, found) in rows {
        let Some((latest, history, (ignore, containers, jobs))) = found else {
            waiting.push(Waiting {
                host: HostId(id),
                refused: state.monitor.refused(&user.uid, id),
            });
            continue;
        };
        // Hosts listed here have metrics on (see the query).
        let scope = AlertScope {
            probe: true,
            ignore_mounts: &ignore,
            containers,
            jobs,
            main_mount: None,
        };
        let attention = attention_in(&latest, &history, now, &scope);
        hosts.push(HostMetrics {
            alert_since_ms: if attention.is_empty() {
                None
            } else {
                state.monitor.alert_since(&user.uid, id)
            },
            attention,
            latest,
        });
    }
    Ok(Json(ServerMetrics {
        hosts,
        not_checking,
        waiting,
        monitoring_off,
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
    let (uid, h) = (user.uid.clone(), host.to_string());
    let samples = state
        .db
        .call(move |c| recent(c, &uid, &h, q.since, i64::MAX))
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

    #[test]
    fn the_stored_scope_reads_as_the_defaults_when_never_sent() {
        let (ignore, containers, main, watch, secs) =
            Kept::scope_from(None, None, None, None, None);
        assert!(ignore.is_empty() && containers && main.is_none() && watch.is_empty());
        assert_eq!(
            secs,
            Some(60),
            "a host nobody sent an interval for is checked every minute"
        );
        // 0 is off; an empty main mount is "the fullest".
        let (_, _, main, watch, secs) = Kept::scope_from(
            None,
            Some(false),
            Some(String::new()),
            Some(r#"["/srv"]"#.into()),
            Some(0),
        );
        assert_eq!((main, watch, secs), (None, vec!["/srv".into()], None));
    }

    fn kept(job_alerts: bool) -> Kept {
        Kept {
            user: "u".into(),
            host: Uuid::nil(),
            protocol: Protocol::Ssh,
            metrics: true,
            ignore_mounts: Vec::new(),
            containers: true,
            job_alerts,
            main_mount: None,
            watch_paths: Vec::new(),
            status_secs: Some(60),
        }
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
        let on = attention_in(&s, &[], s.at_ms, &alert_scope(&kept(true)));
        let names: Vec<String> = on.iter().map(reason).collect();
        assert_eq!(
            names,
            vec![
                "scheduled job certbot failed",
                "scheduled job backup failed"
            ]
        );
        assert!(attention_in(&s, &[], s.at_ms, &alert_scope(&kept(false))).is_empty());
        let mut no_metrics = kept(true);
        no_metrics.metrics = false;
        assert!(attention_in(&s, &[], s.at_ms, &alert_scope(&no_metrics)).is_empty());
        let ok = HostSample {
            probe: Some(parse_probe("@@uptime\n100.0 1.0\n@@jobs\n@@end\n")),
            ..sample(Uuid::nil(), HostStatus::Up)
        };
        assert!(attention_in(&ok, &[], ok.at_ms, &alert_scope(&kept(true))).is_empty());
    }

    #[test]
    fn the_failed_jobs_check_only_runs_where_job_alerts_is_on() {
        let on = probe_command_in(&kept(true).watch_paths, kept(true).job_alerts);
        let off = probe_command_in(&kept(false).watch_paths, kept(false).job_alerts);
        assert!(on.contains("@@jobs") && on.ends_with("echo '@@end'\n"));
        assert!(!off.contains("@@jobs") && !off.contains("list-timers"));
        assert_eq!(off, opnterm_metrics::probe_command(&[]));
    }

    #[test]
    fn begin_waits_for_the_interval() {
        let m = Monitor::default();
        let key = ("u".to_string(), Uuid::nil());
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
