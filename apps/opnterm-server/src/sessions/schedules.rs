// SPDX-License-Identifier: AGPL-3.0-or-later
//! Scheduled snippets: a snippet of a workspace the server was handed,
//! run on one of its SSH hosts every so many minutes or daily at a time.
//!
//! A run reads the snippet as it is then. A schedule whose host or snippet
//! was deleted turns off and says why; it is never deleted. Each run's
//! output is encrypted at rest with a key derived from the sessions key (so
//! the database and its backups can't read it), bound to its row. Each
//! schedule keeps its last [`RUNS_KEPT`] runs for 7 days, each with the
//! last 64 KiB of output. A run is one `exec` (no terminal), stopped after
//! 5 minutes.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_core::ids::SnippetId;
use opnterm_core::model::{Host, Protocol, Snippet};
use opnterm_core::snippets::{placeholders, render};
use opnterm_proto::approvals::ServerDetails;
use opnterm_proto::level2::{
    MAX_RUN_OUTPUT, MAX_SCHEDULES, MAX_SNIPPET_BODY, RUN_TIMEOUT_SECS, RUNS_KEPT, RUNS_KEPT_SECS,
    Run, RunList, RunSummary, Schedule, ScheduleList, ScheduleRequest, Scheduled, ScheduledRun,
    ScheduledRunList,
};
use opnterm_proto::server_sessions::Level;
use opnterm_proto::{Empty, ErrorCode};
use opnterm_sync::snapshot::OpenedWorkspace;
use rusqlite::{OptionalExtension, params};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::work::{HOST_DELETED, WorkError};
use super::{SessionsKey, allowed, log, permitted_any};
use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::hub::link::PICK_SNIPPET;
use crate::hub::open;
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

fn parse_id(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::code(ErrorCode::NotFound))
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

const SNIPPET_DELETED: &str = "Its snippet was deleted.";

/// Why a schedule does not run.
enum Not {
    /// It can't any more: it turns off, with this.
    Off(&'static str),
    /// Not now.
    Now(String),
}

/// What a schedule runs now, and where.
struct Plan {
    host: Host,
    name: String,
    body: String,
}

fn snippet_in(all: &[Arc<OpenedWorkspace>], id: Uuid) -> Option<&Snippet> {
    all.iter()
        .flat_map(|w| &w.snap.snippets)
        .find(|s| s.id == SnippetId(id))
}

/// A snippet's commands as they run with nobody there to fill in a value.
fn commands(s: &Snippet) -> Result<String, String> {
    if s.body.trim().is_empty() || s.body.len() > MAX_SNIPPET_BODY || s.body.contains('\0') {
        return Err("commands of at most 16 KiB".into());
    }
    render(&s.body, &Default::default()).map_err(|_| {
        let asks: Vec<String> = placeholders(&s.body)
            .iter()
            .map(|n| format!("{{{n}}}"))
            .collect();
        format!(
            "the snippet asks for {} each time, so it can\u{2019}t run on a schedule",
            asks.join(", ")
        )
    })
}

async fn plan(state: &State, uid: &str, host: Uuid, snippet: Option<Uuid>) -> Result<Plan, Not> {
    let now = |e: AppError| Not::Now(super::work::refused(e).text());
    let h = match open::host(state, uid, host).await {
        Ok((_, h)) => h,
        Err(e @ AppError::Api(ErrorCode::NotFound, _)) => {
            return Err(match open::deleted(state, uid, host).await {
                Ok(true) => Not::Off(HOST_DELETED),
                _ => now(e),
            });
        }
        Err(e) => return Err(now(e)),
    };
    let id = snippet.ok_or(Not::Off(PICK_SNIPPET))?;
    let all = open::workspaces(state, uid).await.map_err(now)?;
    let Some(s) = snippet_in(&all, id) else {
        return Err(match open::deleted(state, uid, id).await {
            Ok(true) => Not::Off(SNIPPET_DELETED),
            _ => Not::Now("the server could not read the snippet".into()),
        });
    };
    Ok(Plan {
        host: h,
        name: s.name.clone(),
        body: commands(s).map_err(Not::Now)?,
    })
}

/// A row of `scheduled_snippets`; name and body (sealed) are only those of
/// one without its snippet.
struct Row {
    id: Uuid,
    host: Uuid,
    snippet: Option<Uuid>,
    name: String,
    body: Vec<u8>,
    key_fp: String,
    schedule: Schedule,
    enabled: bool,
    next_run: Option<i64>,
    off_reason: Option<String>,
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
        snippet: r
            .get::<_, Option<Vec<u8>>>(8)?
            .and_then(|s| Uuid::from_slice(&s).ok()),
        off_reason: r.get(9)?,
        name: r.get(2)?,
        body: r.get(3)?,
        key_fp: r.get(4)?,
        schedule,
        enabled: r.get(6)?,
        next_run: r.get(7)?,
    }))
}

const COLUMNS: &str =
    "id, host, name, body, key_fp, schedule, enabled, next_run, snippet, off_reason";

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

/// The commands a schedule from before the workspaces kept in its row.
pub(crate) fn kept_body(key: &SessionsKey, id: Uuid, body: &[u8], fp: &str) -> Option<String> {
    (fp == key.fingerprint)
        .then(|| key.open_data(&body_context(id), body))
        .flatten()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The name of a schedule whose snippet is gone.
const NO_SNIPPET: &str = "Deleted snippet";

fn shown(
    key: &SessionsKey,
    all: &[Arc<OpenedWorkspace>],
    r: Row,
    last: Option<RunSummary>,
) -> Scheduled {
    let (name, body) = match r.snippet {
        Some(id) => snippet_in(all, id).map_or_else(
            || (NO_SNIPPET.into(), String::new()),
            |s| (s.name.clone(), s.body.clone()),
        ),
        None => (
            r.name,
            kept_body(key, r.id, &r.body, &r.key_fp).unwrap_or_default(),
        ),
    };
    Scheduled {
        id: r.id,
        host: r.host,
        snippet: r.snippet,
        name,
        body,
        schedule: r.schedule,
        enabled: r.enabled,
        next_run: r.next_run.filter(|_| r.enabled),
        last,
        off_reason: r.off_reason,
    }
}

async fn one(state: &State, uid: &str, id: Uuid) -> Result<Scheduled, AppError> {
    let key = &state.sessions_key;
    let all = open::workspaces(state, uid).await?;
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
    Ok(shown(key, &all, row, last))
}

/// `GET /v1/server-sessions/schedules`.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<ScheduleList>, AppError> {
    let key = &state.sessions_key;
    let all = open::workspaces(&state, &user.uid).await?;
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
        schedules: rows
            .into_iter()
            .map(|(r, l)| shown(key, &all, r, l))
            .collect(),
    }))
}

/// Refuses a schedule that could not run: not a time, a host or snippet
/// that is not there, or a snippet that needs someone.
async fn check(state: &State, uid: &str, req: &ScheduleRequest) -> Result<(), AppError> {
    allowed(state, uid).await?;
    req.schedule.check().map_err(AppError::bad_request)?;
    let (_, h) = open::host(state, uid, req.host).await?;
    if h.protocol != Protocol::Ssh {
        return Err(AppError::bad_request("snippets run on SSH hosts"));
    }
    let all = open::workspaces(state, uid).await?;
    let s = snippet_in(&all, req.snippet).ok_or(AppError::Api(
        ErrorCode::NotFound,
        "the server does not have this snippet yet: it comes with the next sync",
    ))?;
    commands(s).map_err(|why| AppError::Told(ErrorCode::BadRequest, why))?;
    Ok(())
}

/// `POST /v1/server-sessions/schedules`.
pub async fn create(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<ScheduleRequest>,
) -> Result<Json<Scheduled>, AppError> {
    check(&state, &user.uid, &req).await?;
    let id = Uuid::new_v4();
    let uid = user.uid.clone();
    let schedule = serde_json::to_string(&req.schedule).map_err(AppError::internal)?;
    let now = now();
    let next = req.enabled.then(|| req.schedule.next_after(now));
    state
        .db
        .call(move |c| {
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM scheduled_snippets WHERE user_id = ?1",
                [&uid],
                |r| r.get(0),
            )?;
            if n as usize >= MAX_SCHEDULES {
                return Err(AppError::bad_request("at most 20 scheduled snippets"));
            }
            c.execute(
                "INSERT INTO scheduled_snippets (id, user_id, host, snippet, name, body, key_fp,
                 schedule, enabled, next_run, created)
                 VALUES (?1, ?2, ?3, ?4, '', x'', '', ?5, ?6, ?7, ?8)",
                params![
                    id.to_string(),
                    uid,
                    req.host.to_string(),
                    &req.snippet.as_bytes()[..],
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
    check(&state, &user.uid, &req).await?;
    let uid = user.uid.clone();
    let schedule = serde_json::to_string(&req.schedule).map_err(AppError::internal)?;
    let next = req.enabled.then(|| req.schedule.next_after(now()));
    state
        .db
        .call(move |c| {
            let n = c.execute(
                "UPDATE scheduled_snippets SET host = ?3, snippet = ?4, name = '', body = x'',
                 key_fp = '', schedule = ?5, enabled = ?6, next_run = ?7, off_reason = NULL
                 WHERE id = ?1 AND user_id = ?2",
                params![
                    id.to_string(),
                    uid,
                    req.host.to_string(),
                    &req.snippet.as_bytes()[..],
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
    open::require_moved(&state, &user.uid).await?;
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
    // What it can't run any more is said here too.
    if let Err(Not::Off(why)) = plan(&state, &user.uid, s.host, s.snippet).await {
        turn_off(&state, &user.uid, id, s.host, &s.name, why).await;
        return Err(AppError::bad_request(why));
    }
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
    open::require_moved(&state, &user.uid).await?;
    let key = &state.sessions_key;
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
/// schedules, newest first, without output.
pub async fn all_runs(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<ScheduledRunList>, AppError> {
    let all = open::workspaces(&state, &user.uid).await?;
    let uid = user.uid.clone();
    let rows = state
        .db
        .call(move |c| {
            let mut st = c.prepare(
                "SELECT r.id, r.at, r.duration_ms, r.exit, r.error, s.id, s.name, s.host,
                 s.snippet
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
                        r.get::<_, Option<Vec<u8>>>(8)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    let runs = rows
        .into_iter()
        .filter_map(|(rid, at, ms, exit, error, sid, name, host, snippet)| {
            let snippet = snippet.and_then(|s| Uuid::from_slice(&s).ok());
            Some(ScheduledRun {
                schedule: Uuid::parse_str(&sid).ok()?,
                name: snippet.map_or(name, |s| {
                    snippet_in(&all, s).map_or_else(|| NO_SNIPPET.into(), |s| s.name.clone())
                }),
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
    let now = now();
    let rows: Vec<(Uuid, String, Uuid)> = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let due: Vec<(String, String, String, String)> = {
                let mut st = tx.prepare(
                    "SELECT s.id, s.user_id, s.host, s.schedule FROM scheduled_snippets s
                     JOIN users u ON u.id = s.user_id AND u.hub_moved IS NOT NULL
                     WHERE s.enabled = 1 AND s.next_run IS NOT NULL AND s.next_run <= ?1",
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
        if !permitted_any(state, &user).await.unwrap_or(false) || !begin(state, id) {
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

/// The snippet schedule `id` runs, if it has one.
async fn snippet_of(state: &State, uid: &str, id: Uuid) -> Result<Option<Uuid>, String> {
    let (u, i) = (uid.to_string(), id.to_string());
    let row: Option<Option<Vec<u8>>> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT snippet FROM scheduled_snippets WHERE id = ?1 AND user_id = ?2",
                params![i, u],
                |r| r.get(0),
            )
            .optional()?)
        })
        .await
        .map_err(|e| e.to_string())?;
    let snippet = row.ok_or("the schedule was removed")?;
    Ok(snippet.and_then(|s| Uuid::from_slice(&s).ok()))
}

/// Turns schedule `id` off because it can't run any more, and tells the
/// account once.
async fn turn_off(state: &State, uid: &str, id: Uuid, host: Uuid, name: &str, why: &'static str) {
    let i = id.to_string();
    let changed = state
        .db
        .call(move |c| {
            let n = c.execute(
                "UPDATE scheduled_snippets SET enabled = 0, next_run = NULL, off_reason = ?2
                 WHERE id = ?1 AND off_reason IS NOT ?2",
                params![i, why],
            )?;
            if n > 0 {
                crate::approvals::cancel_for_schedule(c, id)?;
            }
            Ok(n > 0)
        })
        .await;
    match changed {
        Ok(true) => {
            let title = format!(
                "Scheduled snippet \u{201c}{}\u{201d} is off. {why}",
                short(name)
            );
            notice(state, uid, host, None, title).await;
        }
        Ok(false) => {}
        Err(e) => tracing::warn!("could not turn a schedule off: {e}"),
    }
}

/// `name` cut so a notice never loses what it says after it.
fn short(name: &str) -> String {
    name.chars().take(48).collect()
}

/// Runs schedule `id` once and records the run. [`begin`] was called. A
/// rule may hold it for approval first (#110).
async fn run(state: State, uid: String, id: Uuid, host: Uuid) {
    run_held(&state, &uid, id, host).await;
    lock(&state.runs.running).remove(&id);
}

async fn run_held(state: &State, uid: &str, id: Uuid, host: Uuid) {
    // Worked out once: what is approved is what runs.
    let plan = match snippet_of(state, uid, id).await {
        Ok(s) => plan(state, uid, host, s).await,
        Err(e) => return tracing::debug!("a scheduled run ended: {e}"),
    };
    let plan = match plan {
        Ok(p) => p,
        Err(Not::Off(why)) => {
            let name = one(state, uid, id).await.map(|s| s.name);
            let name = name.unwrap_or_else(|_| NO_SNIPPET.into());
            return turn_off(state, uid, id, host, &name, why).await;
        }
        Err(Not::Now(why)) => {
            let _ = record(state, id, now(), 0, None, Some(why), &[]).await;
            let name = one(state, uid, id).await.map(|s| s.name);
            return failed_notice(state, uid, host, name.as_deref().unwrap_or("snippet"), None)
                .await;
        }
    };
    let address = plan.host.address.trim().to_string();
    let details = ServerDetails {
        schedule: id,
        name: plan.name.clone(),
        body: plan.body.clone(),
        host,
        address: address.clone(),
    };
    let approval = match crate::approvals::schedule_gate(state, uid, details).await {
        crate::approvals::Gate::Run(a) => a,
        crate::approvals::Gate::Wait => return,
        crate::approvals::Gate::Refused(why) => {
            let _ = record(state, id, now(), 0, None, Some(why), &[]).await;
            return failed_notice(state, uid, host, &plan.name, Some(address)).await;
        }
    };
    let _permit = state.runs.slots.clone().acquire_owned().await;
    let started = Instant::now();
    let at = now();
    let outcome = run_once(state, uid, host, &plan.body).await;
    let duration_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
    // A host key nobody trusted yet: it did not run, and has its own notice.
    let stopped = matches!(&outcome, Err(e) if e.host_key());
    let (exit, error, output) = match outcome {
        Ok((exit, out)) => (exit, None, out),
        Err(e) => (None, Some(e.text()), Vec::new()),
    };
    if !stopped {
        let _ = record(state, id, at, duration_ms, exit, error.clone(), &output).await;
    }
    if let Some(request) = approval {
        let ok = error.is_none() && exit.is_none_or(|e| e == 0);
        crate::approvals::ran(state, request, ok).await;
    }
    if !stopped && (error.is_some() || exit.is_some_and(|e| e != 0)) {
        failed_notice(state, uid, host, &plan.name, Some(address)).await;
    }
    let detail = match (&error, exit) {
        (Some(e), _) => format!("failed: {e}"),
        (None, Some(n)) => format!("exit status {n}"),
        (None, None) => "ended".into(),
    };
    let _ = log(
        state,
        uid,
        host,
        Level::Stored,
        "snippet run",
        None,
        Some(detail),
    )
    .await;
}

/// Connects, runs `body`, returns its exit status and output (stdout, then
/// stderr).
async fn run_once(
    state: &State,
    uid: &str,
    host: Uuid,
    body: &str,
) -> Result<(Option<u32>, Vec<u8>), WorkError> {
    let (client, _) = super::work::ssh(state, uid, host).await?;
    let out = tokio::time::timeout(
        Duration::from_secs(RUN_TIMEOUT_SECS),
        client.exec_output(body),
    )
    .await;
    client.close().await;
    let failed = |m: String| WorkError::Host(super::connect::Failure::Failed(m));
    match out {
        Ok(Ok(o)) => {
            let mut all = o.stdout;
            all.extend_from_slice(&o.stderr);
            Ok((o.status, all))
        }
        Ok(Err(e)) => Err(failed(format!("{e}"))),
        Err(_) => Err(failed("stopped after 5 minutes".into())),
    }
}

/// A notice (and push) that a run of the snippet `name` failed (#111): the
/// host's address, nothing of its output.
async fn failed_notice(state: &State, uid: &str, host: Uuid, name: &str, address: Option<String>) {
    let title = format!(
        "Scheduled snippet \u{201c}{}\u{201d} failed on {}",
        short(name),
        address.as_deref().unwrap_or("a host")
    );
    notice(state, uid, host, address, title).await;
}

async fn notice(state: &State, uid: &str, host: Uuid, address: Option<String>, title: String) {
    let about = crate::notify::About {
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
    let key = &state.sessions_key;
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
    fn a_snippet_that_asks_does_not_run_by_itself() {
        let of = |body: &str| {
            commands(&Snippet {
                id: SnippetId::new(),
                workspace: opnterm_core::ids::WorkspaceId::new(),
                name: "s".into(),
                body: body.into(),
                profile: None,
                order_key: opnterm_core::order::OrderKey::first(),
                hosts: vec![],
                save_output: false,
                folder: String::new(),
            })
        };
        assert_eq!(of("echo ${HOME} {{x}}"), Ok("echo ${HOME} {x}".into()));
        let why = of("restart {service} on {node}").unwrap_err();
        assert!(why.contains("{service}, {node}"), "{why}");
        assert!(of(" ").is_err());
        assert!(of(&"x".repeat(MAX_SNIPPET_BODY + 1)).is_err());
    }
}
