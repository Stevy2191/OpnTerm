// SPDX-License-Identifier: AGPL-3.0-or-later
//! Run history (#108): `GET`/`DELETE /v1/history` and
//! `PUT`/`DELETE /v1/history/{id}`.
//!
//! Each account's devices store entries sealed with the account key. The
//! server keeps the id, the run's start time, the size and the ciphertext,
//! and logs nothing per entry. Entries older than the admin's
//! `history_days` go at the hourly sweep (and at once when it is lowered);
//! past the per-account caps the oldest go first.

use std::time::Duration;

use axum::Json;
use axum::extract::{Path, RawQuery, State as S};
use opnterm_proto::history::{
    DAYS_DEFAULT, DAYS_MAX, DAYS_MIN, DEFAULT_PAGE, Entry, MAX_ACCOUNT_BYTES, MAX_ACCOUNT_ENTRIES,
    MAX_CLOCK_AHEAD_MS, MAX_ENTRY_BYTES, PAGE_MAX_BYTES, PAGE_MAX_ENTRIES, Page, PageQuery,
    PutEntry,
};
use opnterm_proto::{B64, Empty, ErrorCode};
use rusqlite::{Connection, TransactionBehavior, params};
use uuid::Uuid;

use super::{ApiJson, AuthUser, State};
use crate::{db, error::AppError, now};

/// The admin's `history_days`.
pub(crate) const DAYS_SETTING: &str = "history_days";

/// How often old entries are looked for.
const SWEEP: Duration = Duration::from_secs(60 * 60);

/// Days entries are kept: the admin's setting, [`DAYS_DEFAULT`] until one
/// is saved.
pub(crate) fn days(c: &Connection) -> Result<u32, AppError> {
    Ok(db::get_text_setting(c, DAYS_SETTING)?
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(DAYS_DEFAULT)
        .clamp(DAYS_MIN, DAYS_MAX))
}

/// Entries that started before this (Unix ms) are past keeping.
fn cutoff_ms(c: &Connection) -> Result<i64, AppError> {
    Ok(now() * 1000 - i64::from(days(c)?) * 24 * 60 * 60 * 1000)
}

fn parse_id(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::code(ErrorCode::NotFound))
}

/// `PUT /v1/history/{id}`: stores the entry, or replaces the one with that
/// id. One that is already past keeping is accepted and not kept.
pub async fn put(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<PutEntry>,
) -> Result<Json<Empty>, AppError> {
    let id = parse_id(&id)?;
    let size = req.ciphertext.as_bytes().len();
    if size > MAX_ENTRY_BYTES {
        return Err(AppError::Api(
            ErrorCode::PayloadTooLarge,
            "a run history entry is at most 256 KiB",
        ));
    }
    if size == 0 {
        return Err(AppError::bad_request("the entry is empty"));
    }
    if req.at > now() * 1000 + MAX_CLOCK_AHEAD_MS {
        return Err(AppError::bad_request(
            "the entry's time is ahead of the server's clock",
        ));
    }
    let uid = user.uid;
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if req.at < cutoff_ms(&tx)? {
                // It would go at the next sweep; an older copy goes now.
                tx.execute(
                    "DELETE FROM run_history WHERE user_id = ?1 AND id = ?2",
                    params![uid, id.to_string()],
                )?;
                tx.commit()?;
                return Ok(());
            }
            tx.execute(
                "INSERT INTO run_history (user_id, id, at, size, ciphertext, stored)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(user_id, id) DO UPDATE SET at = excluded.at,
                     size = excluded.size, ciphertext = excluded.ciphertext,
                     stored = excluded.stored",
                params![
                    uid,
                    id.to_string(),
                    req.at,
                    size as i64,
                    req.ciphertext.as_bytes(),
                    now()
                ],
            )?;
            trim_account(&tx, &uid)?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// Drops `uid`'s oldest entries until the account is within
/// [`MAX_ACCOUNT_BYTES`] and [`MAX_ACCOUNT_ENTRIES`].
fn trim_account(c: &Connection, uid: &str) -> Result<(), AppError> {
    let (mut count, mut bytes): (i64, i64) = c.query_row(
        "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM run_history WHERE user_id = ?1",
        [uid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if count as u64 <= MAX_ACCOUNT_ENTRIES && bytes as u64 <= MAX_ACCOUNT_BYTES {
        return Ok(());
    }
    let mut oldest = c.prepare(
        "SELECT id, size FROM run_history WHERE user_id = ?1 ORDER BY at, id LIMIT 1000",
    )?;
    let rows = oldest
        .query_map([uid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    for (id, size) in rows {
        if count as u64 <= MAX_ACCOUNT_ENTRIES && bytes as u64 <= MAX_ACCOUNT_BYTES {
            break;
        }
        c.execute(
            "DELETE FROM run_history WHERE user_id = ?1 AND id = ?2",
            params![uid, id],
        )?;
        count -= 1;
        bytes -= size;
    }
    Ok(())
}

/// `GET /v1/history`: a page of the account's entries, newest first.
pub async fn list(
    S(state): S<State>,
    user: AuthUser,
    RawQuery(query): RawQuery,
) -> Result<Json<Page>, AppError> {
    let q = PageQuery::parse(query.as_deref().unwrap_or(""))
        .ok_or_else(|| AppError::bad_request("invalid query"))?;
    let limit = q.limit.unwrap_or(DEFAULT_PAGE) as usize;
    if limit == 0 {
        return Err(AppError::bad_request("limit must be at least 1"));
    }
    let limit = limit.min(PAGE_MAX_ENTRIES);
    // Past every real entry: (i64::MAX, the largest id).
    let (b_at, b_id) = q
        .before
        .map(|(a, i)| (a, i.to_string()))
        .unwrap_or((i64::MAX, Uuid::max().to_string()));
    let uid = user.uid;
    let page = state
        .db
        .call(move |c| {
            let cutoff = cutoff_ms(c)?;
            let mut st = c.prepare(
                "SELECT id, at, ciphertext FROM run_history
                 WHERE user_id = ?1 AND at >= ?2 AND (at < ?3 OR (at = ?3 AND id < ?4))
                 ORDER BY at DESC, id DESC LIMIT ?5",
            )?;
            let mut rows = st.query(params![uid, cutoff, b_at, b_id, limit as i64 + 1])?;
            let mut entries = Vec::new();
            let mut bytes = 0usize;
            let mut more = false;
            while let Some(r) = rows.next()? {
                let ciphertext: Vec<u8> = r.get(2)?;
                if entries.len() == limit
                    || (!entries.is_empty() && bytes + ciphertext.len() > PAGE_MAX_BYTES)
                {
                    more = true;
                    break;
                }
                let Ok(id) = Uuid::parse_str(&r.get::<_, String>(0)?) else {
                    continue;
                };
                bytes += ciphertext.len();
                entries.push(Entry {
                    id,
                    at: r.get(1)?,
                    ciphertext: B64::new(ciphertext),
                });
            }
            Ok(Page { entries, more })
        })
        .await?;
    Ok(Json(page))
}

/// `DELETE /v1/history/{id}`. One the server does not hold is not an
/// error (another device may have deleted it).
pub async fn delete(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = parse_id(&id)?;
    let uid = user.uid;
    state
        .db
        .call(move |c| {
            c.execute(
                "DELETE FROM run_history WHERE user_id = ?1 AND id = ?2",
                params![uid, id.to_string()],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// `DELETE /v1/history`: all of the account's run history.
pub async fn clear(S(state): S<State>, user: AuthUser) -> Result<Json<Empty>, AppError> {
    let uid = user.uid;
    state
        .db
        .call(move |c| {
            c.execute("DELETE FROM run_history WHERE user_id = ?1", [&uid])?;
            Ok(())
        })
        .await?;
    tracing::info!("run history cleared by an account");
    Ok(Json(Empty {}))
}

/// Drops every account's entries past keeping; returns how many went.
pub(crate) fn sweep_now(c: &Connection) -> Result<usize, AppError> {
    let cutoff = cutoff_ms(c)?;
    Ok(c.execute("DELETE FROM run_history WHERE at < ?1", [cutoff])?)
}

/// Sweeps every hour, for as long as the server runs.
pub fn spawn(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SWEEP);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            match state.db.call(|c| sweep_now(c)).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("run history: dropped {n} old entries"),
                Err(e) => tracing::warn!("run history sweep failed: {e}"),
            }
        }
    });
}
