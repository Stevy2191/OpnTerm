// SPDX-License-Identifier: AGPL-3.0-or-later
//! Monitoring on the server (level 2): the Dashboard's probe
//! (`opnterm_metrics`), run every minute for each host whose credential is
//! kept with "Collect metrics" on, so its status and metrics are current
//! when no device is on. The apps show, per host, whichever sample is
//! newer (theirs or the server's).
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
use opnterm_metrics::api::{HISTORY_SECS, HostMetrics, MetricsHistory, ServerMetrics};
use opnterm_metrics::{
    CHECK_TIMEOUT, HostSample, HostStatus, PROBE_COMMAND, SampleSource, attention, parse_probe,
    tcp_check_addrs,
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

/// How often each host is checked.
pub const INTERVAL: Duration = Duration::from_secs(60);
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
    /// Since when it has needed attention.
    alert_since: Option<i64>,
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

    fn alert_since(&self, uid: &str, host: Uuid) -> Option<i64> {
        lock(&self.hosts)
            .get(&(uid.to_string(), host))
            .and_then(|h| h.alert_since)
    }

    /// Marks the host busy; `false` when a probe of it is still running.
    fn begin(&self, key: &(String, Uuid)) -> bool {
        let mut m = lock(&self.hosts);
        let h = m.entry(key.clone()).or_default();
        !std::mem::replace(&mut h.busy, true)
    }
}

/// Checks the monitored hosts every [`INTERVAL`], for as long as the
/// server runs.
pub fn spawn(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(work::tick(INTERVAL));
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

/// One round: starts a check of each monitored host not still busy.
pub async fn round(state: &State) {
    if state.sessions_key.is_none() {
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
            || !state.monitor.begin(&key)
        {
            continue;
        }
        let state = state.clone();
        tokio::spawn(async move {
            let sample = check(&state, &k).await;
            if let Some(s) = sample {
                let _ = save(&state, &k, &s).await;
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

/// Checks one host; `None` when the server won't (nothing is recorded).
async fn check(state: &State, k: &Kept) -> Option<HostSample> {
    if k.protocol == Protocol::Telnet {
        let target = stored::open(state, &k.user, k.host).await.ok()?;
        let addrs = super::live::route(state, &k.user, k.host, Level::Stored, &target)
            .await
            .ok()?;
        drop(target);
        let mut s = sample(k.host, HostStatus::Down);
        if let Ok(rtt) = tcp_check_addrs(&addrs, CHECK_TIMEOUT).await {
            s.status = HostStatus::Up;
            s.rtt_ms = Some(rtt.as_millis().min(u32::MAX as u128) as u32);
        }
        return Some(s);
    }
    let _permit = state.monitor.probes.clone().acquire_owned().await.ok()?;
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
            Err(WorkError::Refused(_)) => return None,
            Err(WorkError::Host(f)) => {
                return Some(sample(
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
    let out = tokio::time::timeout(PROBE_TIMEOUT, client.exec_output(PROBE_COMMAND)).await;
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
    Some(s)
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
    let needs = !attention(s, &history, s.at_ms).is_empty();
    if let Some(hs) = lock(&state.monitor.hosts).get_mut(&(k.user.clone(), k.host)) {
        hs.alert_since = match (needs, hs.alert_since) {
            (true, None) => Some(s.at_ms),
            (true, since) => since,
            (false, _) => None,
        };
    }
    Ok(())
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

/// `GET /v1/metrics`: the latest sample of each host this account's
/// server monitors, and what needs attention.
pub async fn latest(S(state): S<State>, user: AuthUser) -> Result<Json<ServerMetrics>, AppError> {
    let uid = user.uid.clone();
    let now = now_ms();
    let rows: Vec<(Uuid, HostSample, Vec<HostSample>)> = state
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT host FROM stored_credentials WHERE user_id = ?1 AND metrics = 1",
            )?;
            let hosts: Vec<String> = st
                .query_map([&uid], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let mut out = Vec::new();
            for h in hosts {
                let last: Option<String> = c
                    .query_row(
                        "SELECT sample FROM metrics_samples WHERE user_id = ?1 AND host = ?2
                         ORDER BY at_ms DESC LIMIT 1",
                        params![uid, h],
                        |r| r.get(0),
                    )
                    .ok();
                let Some(latest) = last.and_then(|j| serde_json::from_str::<HostSample>(&j).ok())
                else {
                    continue;
                };
                let history = recent(
                    c,
                    &uid,
                    &h,
                    latest.at_ms - ATTENTION_WINDOW_MS,
                    latest.at_ms,
                )?;
                if let Ok(id) = Uuid::parse_str(&h) {
                    out.push((id, latest, history));
                }
            }
            Ok(out)
        })
        .await?;
    let hosts = rows
        .into_iter()
        .map(|(id, latest, history)| {
            let attention = attention(&latest, &history, now);
            HostMetrics {
                alert_since_ms: if attention.is_empty() {
                    None
                } else {
                    state.monitor.alert_since(&user.uid, id)
                },
                attention,
                latest,
            }
        })
        .collect();
    Ok(Json(ServerMetrics { hosts }))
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
