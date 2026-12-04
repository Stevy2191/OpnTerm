// SPDX-License-Identifier: AGPL-3.0-or-later
//! Scheduled scans: a range scanned every so many minutes, while an admin
//! has Scheduled scans on and the account may still scan. A schedule
//! whose account already runs a scan waits for the next minute.

use super::{Access, SCHEDULED_SETTING, access};
use crate::api::{ApiJson, AuthUser, State};
use crate::db;
use crate::error::AppError;
use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_discovery::discovery::{parse_ports, parse_targets};
use opnterm_proto::discovery::{
    MAX_EVERY_MINUTES, MIN_EVERY_MINUTES, ScanRequest, Schedule, ScheduleList, ScheduleRequest,
};
use opnterm_proto::{Empty, ErrorCode};
use rusqlite::{Connection, OptionalExtension, params};
use std::time::Duration;
use uuid::Uuid;

/// Schedules one account may have.
const MAX_PER_ACCOUNT: i64 = 20;
const TICK: Duration = Duration::from_secs(30);
const RETRY_MS: i64 = 60 * 1000;

fn check(req: &ScheduleRequest, max: u32) -> Result<(), AppError> {
    let n = parse_targets(&req.targets).map_err(|e| AppError::Told(ErrorCode::BadRequest, e))?;
    if n.len() > max as usize {
        return Err(AppError::Told(
            ErrorCode::BadRequest,
            format!(
                "That is {} addresses. This server scans at most {max} at a time.",
                n.len()
            ),
        ));
    }
    if let Some(p) = req.ports.as_deref().filter(|p| !p.trim().is_empty()) {
        parse_ports(p).map_err(|e| AppError::Told(ErrorCode::BadRequest, e))?;
    }
    if !(MIN_EVERY_MINUTES..=MAX_EVERY_MINUTES).contains(&req.every_minutes) {
        return Err(AppError::Told(
            ErrorCode::BadRequest,
            format!(
                "Scan every {MIN_EVERY_MINUTES} minutes at the most often, and at least once a day."
            ),
        ));
    }
    Ok(())
}

fn row(r: &rusqlite::Row, a: &Access) -> rusqlite::Result<Schedule> {
    let id: String = r.get(0)?;
    let owner: String = r.get(7)?;
    Ok(Schedule {
        id: Uuid::parse_str(&id).unwrap_or_default(),
        targets: r.get(1)?,
        ports: r.get(2)?,
        every_minutes: r.get(3)?,
        enabled: r.get(4)?,
        next_run_ms: r.get(5)?,
        last_run_ms: r.get(6)?,
        email: (owner != a.uid).then(|| r.get(8)).transpose()?,
        mine: owner == a.uid,
    })
}

const SELECT: &str = "SELECT s.id, s.targets, s.ports, s.every_minutes, s.enabled, s.next_run,
        s.last_run, s.owner, u.email
     FROM discovery_schedules s JOIN users u ON u.id = s.owner";

fn one(c: &Connection, a: &Access, id: &str) -> Result<Schedule, AppError> {
    c.query_row(
        &format!("{SELECT} WHERE s.id = ?1 AND (?2 OR s.owner = ?3)"),
        params![id, a.is_admin || a.shared, a.uid],
        |r| row(r, a),
    )
    .optional()?
    .ok_or(AppError::code(ErrorCode::NotFound))
}

fn scheduled_on(c: &Connection) -> Result<(), AppError> {
    if db::get_setting(c, SCHEDULED_SETTING)? {
        Ok(())
    } else {
        Err(AppError::Api(
            ErrorCode::Forbidden,
            "an admin has not turned scheduled scans on for this server",
        ))
    }
}

/// `GET /v1/discovery/schedules`.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<ScheduleList>, AppError> {
    let a = access(&state, &user).await?;
    let schedules = state
        .db
        .call(move |c| {
            let mut st = c.prepare(&format!(
                "{SELECT} WHERE ?1 OR s.owner = ?2 ORDER BY s.created, s.id"
            ))?;
            let rows = st.query_map(params![a.is_admin || a.shared, a.uid], |r| row(r, &a))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    Ok(Json(ScheduleList { schedules }))
}

fn now_ms() -> i64 {
    super::scan::now_ms()
}

fn clean_ports(p: Option<String>) -> Option<String> {
    p.map(|p| p.trim().to_string()).filter(|p| !p.is_empty())
}

/// `POST /v1/discovery/schedules`.
pub async fn create(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<ScheduleRequest>,
) -> Result<Json<Schedule>, AppError> {
    let a = access(&state, &user).await?;
    check(&req, state.discovery.config.max_addresses)?;
    let s = state
        .db
        .call(move |c| {
            scheduled_on(c)?;
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM discovery_schedules WHERE owner = ?1",
                [&a.uid],
                |r| r.get(0),
            )?;
            if n >= MAX_PER_ACCOUNT {
                return Err(AppError::bad_request(
                    "you have as many scheduled scans as allowed (20)",
                ));
            }
            let id = Uuid::new_v4().to_string();
            let now = now_ms();
            let next = req
                .enabled
                .then_some(now + i64::from(req.every_minutes) * 60_000);
            c.execute(
                "INSERT INTO discovery_schedules (id, owner, targets, ports, every_minutes, enabled,
                     next_run, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id,
                    a.uid,
                    req.targets.trim(),
                    clean_ports(req.ports),
                    req.every_minutes,
                    req.enabled,
                    next,
                    now
                ],
            )?;
            one(c, &a, &id)
        })
        .await?;
    Ok(Json(s))
}

/// `PUT /v1/discovery/schedules/{id}`.
pub async fn update(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<ScheduleRequest>,
) -> Result<Json<Schedule>, AppError> {
    let a = access(&state, &user).await?;
    check(&req, state.discovery.config.max_addresses)?;
    let s = state
        .db
        .call(move |c| {
            let old = one(c, &a, &id)?;
            if req.enabled {
                scheduled_on(c)?;
            }
            let next = req.enabled.then(|| {
                let every = i64::from(req.every_minutes) * 60_000;
                match (old.enabled, old.next_run_ms) {
                    // Keeps its time unless the period changed.
                    (true, Some(n)) if old.every_minutes == req.every_minutes => n,
                    _ => now_ms() + every,
                }
            });
            c.execute(
                "UPDATE discovery_schedules SET targets = ?2, ports = ?3, every_minutes = ?4,
                     enabled = ?5, next_run = ?6
                 WHERE id = ?1",
                params![
                    id,
                    req.targets.trim(),
                    clean_ports(req.ports),
                    req.every_minutes,
                    req.enabled,
                    next
                ],
            )?;
            one(c, &a, &id)
        })
        .await?;
    Ok(Json(s))
}

/// `DELETE /v1/discovery/schedules/{id}`.
pub async fn delete(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let a = access(&state, &user).await?;
    state
        .db
        .call(move |c| {
            one(c, &a, &id)?;
            c.execute("DELETE FROM discovery_schedules WHERE id = ?1", [&id])?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// A schedule that is due.
struct Due {
    id: String,
    owner: String,
    targets: String,
    ports: Option<String>,
    every_minutes: i64,
}

/// Starts the schedules that are due, every [`TICK`], while an admin has
/// Scheduled scans on.
pub fn spawn(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        loop {
            tick.tick().await;
            if let Err(e) = run_due(&state).await {
                tracing::warn!("discovery: scheduled scans: {e}");
            }
        }
    });
}

pub(crate) async fn run_due(state: &State) -> Result<(), AppError> {
    if !state.discovery.config.enabled {
        return Ok(());
    }
    let now = now_ms();
    let due: Vec<Due> = state
        .db
        .call(move |c| {
            let s = super::read_settings(c)?;
            if !s.enabled || !s.scheduled_scans {
                return Ok(Vec::new());
            }
            let mut st = c.prepare(
                "SELECT id, owner, targets, ports, every_minutes FROM discovery_schedules
                 WHERE enabled = 1 AND next_run <= ?1 ORDER BY next_run",
            )?;
            let rows = st.query_map([now], |r| {
                Ok(Due {
                    id: r.get(0)?,
                    owner: r.get(1)?,
                    targets: r.get(2)?,
                    ports: r.get(3)?,
                    every_minutes: r.get(4)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?;
    for d in due {
        let Some(a) = super::permitted(state, &d.owner).await? else {
            // Not allowed now: it waits, and runs once allowed again.
            let id = d.id.clone();
            let next = now + i64::from(MIN_WAIT_MINUTES) * 60_000;
            state
                .db
                .call(move |c| {
                    c.execute(
                        "UPDATE discovery_schedules SET next_run = ?2 WHERE id = ?1",
                        params![id, next],
                    )?;
                    Ok(())
                })
                .await?;
            continue;
        };
        let req = ScanRequest {
            targets: d.targets.clone(),
            ports: d.ports.clone(),
            snmp_community: None,
        };
        let (next, ran) = match super::scan::start(state, &a, req, true).await {
            Ok(_) => (now + d.every_minutes * 60_000, true),
            // Busy (its account or the server runs a scan): a minute later.
            Err(AppError::Api(ErrorCode::BadRequest, _)) => (now + RETRY_MS, false),
            // The range is refused now (the relay's rules changed): the
            // next period.
            Err(e) => {
                tracing::warn!("discovery: a scheduled scan could not start: {e}");
                (now + d.every_minutes * 60_000, false)
            }
        };
        let id = d.id.clone();
        state
            .db
            .call(move |c| {
                if ran {
                    c.execute(
                        "UPDATE discovery_schedules SET next_run = ?2, last_run = ?3 WHERE id = ?1",
                        params![id, next, now],
                    )?;
                } else {
                    c.execute(
                        "UPDATE discovery_schedules SET next_run = ?2 WHERE id = ?1",
                        params![id, next],
                    )?;
                }
                Ok(())
            })
            .await?;
    }
    Ok(())
}

/// How long a schedule whose account may not scan waits to check again.
pub const MIN_WAIT_MINUTES: u32 = MIN_EVERY_MINUTES;

#[cfg(test)]
mod tests {
    use super::*;

    fn req(targets: &str, every: u32) -> ScheduleRequest {
        ScheduleRequest {
            targets: targets.into(),
            ports: None,
            every_minutes: every,
            enabled: true,
        }
    }

    #[test]
    fn what_a_schedule_may_be() {
        assert!(check(&req("10.0.0.0/24", 60), 1024).is_ok());
        assert!(check(&req("10.0.0.0/24", 5), 1024).is_err());
        assert!(check(&req("10.0.0.0/24", 2000), 1024).is_err());
        assert!(check(&req("10.0.0.0/24", 60), 100).is_err());
        assert!(check(&req("nonsense", 60), 1024).is_err());
        let mut r = req("10.0.0.1", 60);
        r.ports = Some("22, x".into());
        assert!(check(&r, 1024).is_err());
    }
}
