// SPDX-License-Identifier: AGPL-3.0-or-later
//! Scheduled snippets (level 2): a snippet the server runs on an SSH host
//! with its kept credential, every so many minutes or daily at a time.
//!
//! The snippet's commands and each run's output are encrypted at rest with
//! a key derived from the sessions key (so the database and its backups
//! can't read them), bound to their row. Each schedule keeps its last
//! [`RUNS_KEPT`] runs for 7 days, each with the last 64 KiB of output.
//! A run is one `exec` (no terminal), stopped after 5 minutes.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::approvals::ServerDetails;
use opnterm_proto::level2::{
    MAX_RUN_OUTPUT, MAX_SCHEDULES, MAX_SNIPPET_BODY, MAX_SNIPPET_NAME, RUN_TIMEOUT_SECS, RUNS_KEPT,
    RUNS_KEPT_SECS, Run, RunList, RunSummary, Schedule, ScheduleList, ScheduleRequest, Scheduled,
    ScheduledRun, ScheduledRunList,
};
use opnterm_proto::server_sessions::Level;
use opnterm_proto::{Empty, ErrorCode};
use rusqlite::{OptionalExtension, params};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{SessionsKey, log, permitted};
use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::now;

/// How often due schedules are looked for.
const TICK: Duration = Duration::from_secs(30);
/// Runs at once, across the server.
const RUNS_AT_ONCE: usize = 4;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Schedules running now (a run never overlaps the one before).
pub struct Runs {
    running: Mutex<HashSet<Uuid>>,
    slots: Arc<Semaphore>,
}

impl Default for Runs {
    fn default() -> Self {
        Runs {
            running: Mutex::new(HashSet::new()),
            slots: Arc::new(Semaphore::new(RUNS_AT_ONCE)),
        }
    }
}

fn body_context(id: Uuid) -> String {
    format!("snippet:{id}")
}

fn run_context(id: Uuid) -> String {
    format!("run:{id}")
}

fn the_key(state: &State) -> Result<&SessionsKey, AppError> {
    state
        .sessions_key
        .as_ref()
        .ok_or(AppError::code(ErrorCode::ServerSessionsOff))
}

fn parse_id(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::code(ErrorCode::NotFound))
}

async fn allowed(state: &State, uid: &str) -> Result<(), AppError> {
    if permitted(state, uid, Level::Stored).await? {
        Ok(())
    } else {
        Err(AppError::Api(
            ErrorCode::ServerSessionsOff,
            "the server does not keep credentials for this account",
        ))
    }
}

fn check(req: &ScheduleRequest) -> Result<(), AppError> {
    if req.name.trim().is_empty() || req.name.len() > MAX_SNIPPET_NAME {
        return Err(AppError::bad_request("a name of at most 200 bytes"));
    }
    if req.body.trim().is_empty() || req.body.len() > MAX_SNIPPET_BODY || req.body.contains('\0') {
        return Err(AppError::bad_request("commands of at most 16 KiB"));
    }
    req.schedule.check().map_err(AppError::bad_request)
}

/// The end of `out`, at most [`MAX_RUN_OUTPUT`] bytes, on a character
/// boundary; and whether its start was dropped.
fn tail(out: &[u8]) -> (String, bool) {
    let text = String::from_utf8_lossy(out);
    if text.len() <= MAX_RUN_OUTPUT {
        return (text.into_owned(), false);
    }
    let mut start = text.len() - MAX_RUN_OUTPUT;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_string(), true)
}

/// A row of `scheduled_snippets`, body still sealed.
struct Row {
    id: Uuid,
    host: Uuid,
    name: String,
    body: Vec<u8>,
    key_fp: String,
    schedule: Schedule,
    enabled: bool,
    next_run: Option<i64>,
}

fn row_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Row>> {
    let id: String = r.get(0)?;
    let host: String = r.get(1)?;
    let schedule: String = r.get(5)?;
    let (Ok(id), Ok(host), Ok(schedule)) = (
        Uuid::parse_str(&id),
        Uuid::parse_str(&host),
        serde_json::from_str::<Schedule>(&schedule),
    ) else {
        return Ok(None);
    };
    Ok(Some(Row {
        id,
        host,
        name: r.get(2)?,
        body: r.get(3)?,
        key_fp: r.get(4)?,
        schedule,
        enabled: r.get(6)?,
        next_run: r.get(7)?,
    }))
}

const COLUMNS: &str = "id, host, name, body, key_fp, schedule, enabled, next_run";

fn last_run(c: &rusqlite::Connection, id: Uuid) -> Result<Option<RunSummary>, AppError> {
    Ok(c.query_row(
        "SELECT id, at, duration_ms, exit, error FROM snippet_runs WHERE schedule_id = ?1
         ORDER BY at DESC LIMIT 1",
        [id.to_string()],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<u32>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        },
    )
    .optional()?
    .and_then(|(rid, at, ms, exit, error)| {
        Some(RunSummary {
            id: Uuid::parse_str(&rid).ok()?,
            at,
            duration_ms: ms.max(0) as u64,
            exit,
            error,
        })
    }))
}

fn shown(key: &SessionsKey, r: Row, last: Option<RunSummary>) -> Scheduled {
    let body = if r.key_fp == key.fingerprint {
        key.open_data(&body_context(r.id), &r.body)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    } else {
        None
    }
    .unwrap_or_default();
    Scheduled {
        id: r.id,
        host: r.host,
        name: r.name,
        body,
        schedule: r.schedule,
        enabled: r.enabled,
        next_run: r.next_run.filter(|_| r.enabled),
        last,
    }
}

async fn one(state: &State, uid: &str, id: Uuid) -> Result<Scheduled, AppError> {
    let key = the_key(state)?;
    let uid = uid.to_string();
    let (row, last) = state
        .db
        .call(move |c| {
            let row = c
                .query_row(
                    &format!(
                        "SELECT {COLUMNS} FROM scheduled_snippets WHERE id = ?1 AND user_id = ?2"
                    ),
                    params![id.to_string(), uid],
                    row_of,
                )
                .optional()?
                .flatten()
                .ok_or(AppError::code(ErrorCode::NotFound))?;
            let last = last_run(c, id)?;
            Ok((row, last))
        })
        .await?;
    Ok(shown(key, row, last))
}

/// `GET /v1/server-sessions/schedules`.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<ScheduleList>, AppError> {
    // Without a sessions key there is nothing that could run, and the
    // other lists answer with what they hold too: an empty list, not an
    // error the apps (and the web page's console) would show.
    let Ok(key) = the_key(&state) else {
        return Ok(Json(ScheduleList {
            schedules: Vec::new(),
        }));
    };
    let uid = user.uid.clone();
    let rows = state
        .db
        .call(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLUMNS} FROM scheduled_snippets WHERE user_id = ?1 ORDER BY created"
            ))?;
            let rows: Vec<Row> = st
                .query_map([&uid], row_of)?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect();
            let mut out = Vec::new();
            for r in rows {
                let last = last_run(c, r.id)?;
                out.push((r, last));
            }
            Ok(out)
        })
        .await?;
    Ok(Json(ScheduleList {
        schedules: rows.into_iter().map(|(r, l)| shown(key, r, l)).collect(),
    }))
}

/// Checks that `host` is an SSH host whose credential is kept.
fn kept_ssh(c: &rusqlite::Connection, uid: &str, host: Uuid) -> Result<(), AppError> {
    let p: Option<String> = c
        .query_row(
            "SELECT protocol FROM stored_credentials WHERE user_id = ?1 AND host = ?2",
            params![uid, host.to_string()],
            |r| r.get(0),
        )
        .optional()?;
    match p.as_deref() {
        None => Err(AppError::Api(
            ErrorCode::NotFound,
            "keep the host's credential on the server first",
        )),
        Some("ssh") => Ok(()),
        Some(_) => Err(AppError::bad_request("snippets run on SSH hosts")),
    }
}

/// `POST /v1/server-sessions/schedules`.
pub async fn create(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<ScheduleRequest>,
) -> Result<Json<Scheduled>, AppError> {
    allowed(&state, &user.uid).await?;
    check(&req)?;
    let key = the_key(&state)?;
    let id = Uuid::new_v4();
    let body = key.seal_data(&body_context(id), req.body.as_bytes());
    let fp = key.fingerprint.clone();
    let uid = user.uid.clone();
    let schedule = serde_json::to_string(&req.schedule).map_err(AppError::internal)?;
    let now = now();
    let next = req.enabled.then(|| req.schedule.next_after(now));
    state
        .db
        .call(move |c| {
            kept_ssh(c, &uid, req.host)?;
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM scheduled_snippets WHERE user_id = ?1",
                [&uid],
                |r| r.get(0),
            )?;
            if n as usize >= MAX_SCHEDULES {
                return Err(AppError::bad_request("at most 20 scheduled snippets"));
            }
            c.execute(
                "INSERT INTO scheduled_snippets (id, user_id, host, name, body, key_fp,
                 schedule, enabled, next_run, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id.to_string(),
                    uid,
                    req.host.to_string(),
                    req.name.trim(),
                    body,
                    fp,
                    schedule,
                    req.enabled,
                    next,
                    now
                ],
            )?;
            Ok(())
        })
        .await?;
    log(
        &state,
        &user.uid,
        req.host,
        Level::Stored,
        "scheduled",
        None,
        None,
    )
    .await?;
    Ok(Json(one(&state, &user.uid, id).await?))
}

/// `PUT /v1/server-sessions/schedules/{id}`.
pub async fn update(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<ScheduleRequest>,
) -> Result<Json<Scheduled>, AppError> {
    let id = parse_id(&id)?;
    allowed(&state, &user.uid).await?;
    check(&req)?;
    let key = the_key(&state)?;
    let body = key.seal_data(&body_context(id), req.body.as_bytes());
    let fp = key.fingerprint.clone();
    let uid = user.uid.clone();
    let schedule = serde_json::to_string(&req.schedule).map_err(AppError::internal)?;
    let next = req.enabled.then(|| req.schedule.next_after(now()));
    state
        .db
        .call(move |c| {
            kept_ssh(c, &uid, req.host)?;
            let n = c.execute(
                "UPDATE scheduled_snippets SET host = ?3, name = ?4, body = ?5, key_fp = ?6,
                 schedule = ?7, enabled = ?8, next_run = ?9 WHERE id = ?1 AND user_id = ?2",
                params![
                    id.to_string(),
                    uid,
                    req.host.to_string(),
                    req.name.trim(),
                    body,
                    fp,
                    schedule,
                    req.enabled,
                    next
                ],
            )?;
            if n == 0 {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            // What was approved is not what it is now (#110).
            crate::approvals::cancel_for_schedule(c, id)?;
            Ok(())
        })
        .await?;
    Ok(Json(one(&state, &user.uid, id).await?))
}

/// `DELETE /v1/server-sessions/schedules/{id}`: with its runs.
pub async fn delete(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = parse_id(&id)?;
    let uid = user.uid.clone();
    let n = state
        .db
        .call(move |c| {
            let n = c.execute(
                "DELETE FROM scheduled_snippets WHERE id = ?1 AND user_id = ?2",
                params![id.to_string(), uid],
            )?;
            if n > 0 {
                crate::approvals::cancel_for_schedule(c, id)?;
            }
            Ok(n)
        })
        .await?;
    if n == 0 {
        return Err(AppError::code(ErrorCode::NotFound));
    }
    Ok(Json(Empty {}))
}

/// `POST /v1/server-sessions/schedules/{id}/run`: runs it now, in the
/// background (its runs show the result).
pub async fn run_now(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = parse_id(&id)?;
    allowed(&state, &user.uid).await?;
    let s = one(&state, &user.uid, id).await?;
    if !begin(&state, id) {
        return Err(AppError::Api(
            ErrorCode::ServerSessionsBusy,
            "it is running already",
        ));
    }
    tokio::spawn(run(state.clone(), user.uid.clone(), s.id, s.host));
    Ok(Json(Empty {}))
}

/// `GET /v1/server-sessions/schedules/{id}/runs`: newest first.
pub async fn runs(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<RunList>, AppError> {
    let id = parse_id(&id)?;
    let key = the_key(&state)?;
    let uid = user.uid.clone();
    let rows = state
        .db
        .call(move |c| {
            let mine: Option<i64> = c
                .query_row(
                    "SELECT 1 FROM scheduled_snippets WHERE id = ?1 AND user_id = ?2",
                    params![id.to_string(), uid],
                    |r| r.get(0),
                )
                .optional()?;
            if mine.is_none() {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            let mut st = c.prepare(
                "SELECT id, at, duration_ms, exit, error, output, key_fp, truncated
                 FROM snippet_runs WHERE schedule_id = ?1 ORDER BY at DESC",
            )?;
            let rows = st
                .query_map([id.to_string()], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<u32>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Vec<u8>>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, bool>(7)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    let runs = rows
        .into_iter()
        .filter_map(|(rid, at, ms, exit, error, output, fp, truncated)| {
            let rid = Uuid::parse_str(&rid).ok()?;
            let output = if fp == key.fingerprint {
                key.open_data(&run_context(rid), &output)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
            } else {
                None
            }
            .unwrap_or_default();
            Some(Run {
                summary: RunSummary {
                    id: rid,
                    at,
                    duration_ms: ms.max(0) as u64,
                    exit,
                    error,
                },
                output,
                truncated,
            })
        })
        .collect();
    Ok(Json(RunList { runs }))
}

/// `GET /v1/server-sessions/runs`: the runs of all of the account's
/// schedules, newest first, without output. Like the schedules list, an
/// empty list when the server has no sessions key.
pub async fn all_runs(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<ScheduledRunList>, AppError> {
    if the_key(&state).is_err() {
        return Ok(Json(ScheduledRunList { runs: Vec::new() }));
    }
    let uid = user.uid.clone();
    let rows = state
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT r.id, r.at, r.duration_ms, r.exit, r.error, s.id, s.name, s.host
                 FROM snippet_runs r JOIN scheduled_snippets s ON s.id = r.schedule_id
                 WHERE s.user_id = ?1 ORDER BY r.at DESC, r.id DESC",
            )?;
            let rows = st
                .query_map([uid], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<u32>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    let runs = rows
        .into_iter()
        .filter_map(|(rid, at, ms, exit, error, sid, name, host)| {
            Some(ScheduledRun {
                schedule: Uuid::parse_str(&sid).ok()?,
                name,
                host: Uuid::parse_str(&host).ok()?,
                summary: RunSummary {
                    id: Uuid::parse_str(&rid).ok()?,
                    at,
                    duration_ms: ms.max(0) as u64,
                    exit,
                    error,
                },
            })
        })
        .collect();
    Ok(Json(ScheduledRunList { runs }))
}

/// Marks schedule `id` running; `false` when it already is.
fn begin(state: &State, id: Uuid) -> bool {
    lock(&state.runs.running).insert(id)
}

/// Looks for due schedules every 30 s, for as long as the server runs.
pub fn spawn(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(super::work::tick(TICK));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let _ = due(&state).await;
        }
    });
}

/// Starts each due schedule (and sets its next run first, so a slow or
/// failing run never runs again at once).
pub async fn due(state: &State) -> Result<usize, AppError> {
    if state.sessions_key.is_none() {
        return Ok(0);
    }
    let now = now();
    let rows: Vec<(Uuid, String, Uuid)> = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let due: Vec<(String, String, String, String)> = {
                let mut st = tx.prepare(
                    "SELECT id, user_id, host, schedule FROM scheduled_snippets
                     WHERE enabled = 1 AND next_run IS NOT NULL AND next_run <= ?1",
                )?;
                st.query_map([now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                    .collect::<Result<_, _>>()?
            };
            let mut out = Vec::new();
            for (id, user, host, schedule) in due {
                let next = serde_json::from_str::<Schedule>(&schedule)
                    .map(|s| s.next_after(now))
                    .ok();
                tx.execute(
                    "UPDATE scheduled_snippets SET next_run = ?2 WHERE id = ?1",
                    params![id, next],
                )?;
                if let (Ok(id), Ok(host)) = (Uuid::parse_str(&id), Uuid::parse_str(&host)) {
                    out.push((id, user, host));
                }
            }
            tx.commit()?;
            Ok(out)
        })
        .await?;
    let mut started = 0;
    for (id, user, host) in rows {
        if !permitted(state, &user, Level::Stored)
            .await
            .unwrap_or(false)
            || !begin(state, id)
        {
            continue;
        }
        started += 1;
        tokio::spawn(run(state.clone(), user, id, host));
    }
    Ok(started)
}

/// Starts schedule `id` now unless it is running (an approval let it
/// through, #110).
pub(crate) fn start_now(state: &State, uid: &str, id: Uuid, host: Uuid) -> bool {
    if !begin(state, id) {
        return false;
    }
    tokio::spawn(run(state.clone(), uid.to_string(), id, host));
    true
}

/// What a held run would do (#110), for the approvers: the snippet's name
/// and commands, and the host's address.
pub(crate) async fn held_details(
    state: &State,
    uid: &str,
    id: Uuid,
    host: Uuid,
) -> Result<ServerDetails, String> {
    let key = the_key(state).map_err(|_| "server sessions are off".to_string())?;
    let (u, i) = (uid.to_string(), id.to_string());
    let row: Option<(String, Vec<u8>, String, Option<String>)> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT s.name, s.body, s.key_fp, k.address FROM scheduled_snippets s
                 LEFT JOIN stored_credentials k ON k.user_id = s.user_id AND k.host = s.host
                 WHERE s.id = ?1 AND s.user_id = ?2",
                params![i, u],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?)
        })
        .await
        .map_err(|e| e.to_string())?;
    let (name, sealed, fp, address) = row.ok_or("the schedule was removed")?;
    if fp != key.fingerprint {
        return Err("the snippet is sealed to an earlier sessions key: save it again".into());
    }
    let body = key
        .open_data(&body_context(id), &sealed)
        .ok_or("the snippet could not be read")?;
    Ok(ServerDetails {
        schedule: id,
        name,
        body: String::from_utf8_lossy(&body).into_owned(),
        host,
        address: address.unwrap_or_default(),
    })
}

/// Runs schedule `id` once and records the run. [`begin`] was called. A
/// rule may hold it for approval first (#110).
async fn run(state: State, uid: String, id: Uuid, host: Uuid) {
    let approval = match crate::approvals::schedule_gate(&state, &uid, id, host).await {
        crate::approvals::Gate::Run(a) => a,
        crate::approvals::Gate::Wait => {
            lock(&state.runs.running).remove(&id);
            return;
        }
        crate::approvals::Gate::Refused(why) => {
            let _ = record(&state, id, now(), 0, None, Some(why), &[]).await;
            failed_notice(&state, &uid, id, host).await;
            lock(&state.runs.running).remove(&id);
            return;
        }
    };
    let permit = state.runs.slots.clone().acquire_owned().await;
    let started = Instant::now();
    let at = now();
    let outcome = run_once(&state, &uid, id, host).await;
    let duration_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
    let (exit, error, output) = match outcome {
        Ok((exit, out)) => (exit, None, out),
        Err(e) => (None, Some(e), Vec::new()),
    };
    let _ = record(&state, id, at, duration_ms, exit, error.clone(), &output).await;
    if let Some(request) = approval {
        let ok = error.is_none() && exit.is_none_or(|e| e == 0);
        crate::approvals::ran(&state, request, ok).await;
    }
    if error.is_some() || exit.is_some_and(|e| e != 0) {
        failed_notice(&state, &uid, id, host).await;
    }
    let detail = match (&error, exit) {
        (Some(e), _) => format!("failed: {e}"),
        (None, Some(n)) => format!("exit status {n}"),
        (None, None) => "ended".into(),
    };
    let _ = log(
        &state,
        &uid,
        host,
        Level::Stored,
        "snippet run",
        None,
        Some(detail),
    )
    .await;
    lock(&state.runs.running).remove(&id);
    drop(permit);
}

/// Connects, runs the snippet, returns its exit status and output
/// (stdout, then stderr).
async fn run_once(
    state: &State,
    uid: &str,
    id: Uuid,
    host: Uuid,
) -> Result<(Option<u32>, Vec<u8>), String> {
    let key = the_key(state).map_err(|_| "server sessions are off".to_string())?;
    let (u, i) = (uid.to_string(), id.to_string());
    let row: Option<(Vec<u8>, String)> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT body, key_fp FROM scheduled_snippets WHERE id = ?1 AND user_id = ?2",
                params![i, u],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })
        .await
        .map_err(|e| e.to_string())?;
    let (sealed, fp) = row.ok_or("the schedule was removed")?;
    if fp != key.fingerprint {
        return Err("the snippet is sealed to an earlier sessions key: save it again".into());
    }
    let body = key
        .open_data(&body_context(id), &sealed)
        .ok_or("the snippet could not be read")?;
    let body = String::from_utf8_lossy(&body).into_owned();
    if !permitted(state, uid, Level::Stored).await.unwrap_or(false) {
        return Err("the server no longer keeps credentials for this account".into());
    }
    let client = super::work::ssh(state, uid, host)
        .await
        .map_err(|e| e.text())?;
    let out = tokio::time::timeout(
        Duration::from_secs(RUN_TIMEOUT_SECS),
        client.exec_output(&body),
    )
    .await;
    client.close().await;
    match out {
        Ok(Ok(o)) => {
            let mut all = o.stdout;
            all.extend_from_slice(&o.stderr);
            Ok((o.status, all))
        }
        Ok(Err(e)) => Err(format!("{e}")),
        Err(_) => Err("stopped after 5 minutes".into()),
    }
}

/// A notice (and push) that schedule `id`'s run on `host` failed (#111):
/// the snippet's name and the host's address, nothing of its output.
async fn failed_notice(state: &State, uid: &str, id: Uuid, host: Uuid) {
    use crate::notify::About;
    let (u, sid) = (uid.to_string(), id.to_string());
    let found = state
        .db
        .call(move |c| {
            let name: Option<String> = c
                .query_row(
                    "SELECT name FROM scheduled_snippets WHERE id = ?1",
                    [&sid],
                    |r| r.get(0),
                )
                .optional()?;
            let address: Option<String> = c
                .query_row(
                    "SELECT address FROM stored_credentials WHERE user_id = ?1 AND host = ?2",
                    params![u, host.to_string()],
                    |r| r.get(0),
                )
                .optional()?;
            Ok((name, address))
        })
        .await;
    let Ok((name, address)) = found else { return };
    let title = format!(
        "Scheduled snippet \u{201c}{}\u{201d} failed on {}",
        name.as_deref().unwrap_or("snippet"),
        address.as_deref().unwrap_or("a host")
    );
    let about = About {
        host: address,
        host_id: Some(host),
        link: Some(opnterm_proto::notify::link::RUNS.into()),
    };
    crate::notify::event(
        state,
        uid,
        opnterm_proto::notify::Kind::ScheduleFailed,
        title,
        about,
    )
    .await;
}

/// Stores a run (output sealed) and drops runs past the limits.
async fn record(
    state: &State,
    id: Uuid,
    at: i64,
    duration_ms: i64,
    exit: Option<u32>,
    error: Option<String>,
    output: &[u8],
) -> Result<(), AppError> {
    let key = the_key(state)?;
    let rid = Uuid::new_v4();
    let (text, truncated) = tail(output);
    let sealed = key.seal_data(&run_context(rid), text.as_bytes());
    let fp = key.fingerprint.clone();
    state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO snippet_runs (id, schedule_id, at, duration_ms, exit, error, output,
                 key_fp, truncated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    rid.to_string(),
                    id.to_string(),
                    at,
                    duration_ms,
                    exit,
                    error,
                    sealed,
                    fp,
                    truncated
                ],
            )?;
            c.execute(
                "DELETE FROM snippet_runs WHERE schedule_id = ?1 AND (at < ?2 OR id NOT IN (
                     SELECT id FROM snippet_runs WHERE schedule_id = ?1
                     ORDER BY at DESC LIMIT ?3))",
                params![id.to_string(), now() - RUNS_KEPT_SECS, RUNS_KEPT as i64],
            )?;
            Ok(())
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_tail() {
        let (t, cut) = tail(b"short");
        assert_eq!((t.as_str(), cut), ("short", false));
        let long = "é".repeat(MAX_RUN_OUTPUT);
        let (t, cut) = tail(long.as_bytes());
        assert!(cut && t.len() <= MAX_RUN_OUTPUT && t.chars().all(|c| c == 'é'));
    }

    #[test]
    fn requests_are_checked() {
        let ok = ScheduleRequest {
            host: Uuid::new_v4(),
            name: "df".into(),
            body: "df -h".into(),
            schedule: Schedule::Interval { minutes: 30 },
            enabled: true,
        };
        assert!(check(&ok).is_ok());
        let mut bad = ok.clone();
        bad.body = "x".repeat(MAX_SNIPPET_BODY + 1);
        assert!(check(&bad).is_err());
        let mut bad = ok.clone();
        bad.name = " ".into();
        assert!(check(&bad).is_err());
        let mut bad = ok;
        bad.schedule = Schedule::Interval { minutes: 1 };
        assert!(check(&bad).is_err());
    }
}
