// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the server ran for an account before it had the account's
//! workspaces, taken over: each schedule finds the snippet it was made
//! from. Tunnels and metrics name a host of the workspace already.

use opnterm_proto::ErrorCode;
use opnterm_proto::level2::Schedule;
use rusqlite::params;
use uuid::Uuid;

use super::open;
use crate::api::State;
use crate::error::AppError;
use crate::now;
use crate::sessions::schedules::{kept_body, turn_off};
use crate::sessions::whose::Whose;

/// Why a schedule without its snippet is off.
pub(crate) const PICK_SNIPPET: &str = "Pick its snippet again to turn it on.";

/// Links what `uid` had running and starts it, now that the account moved.
/// Done again, it changes nothing. A failure is only logged: the loop that
/// starts due schedules tries again ([`rest`]).
pub(crate) async fn account(state: &State, uid: &str) {
    if let Err(e) = schedules(state, uid).await {
        tracing::warn!("linking the schedules of {uid}: {e}");
    }
    crate::sessions::tunnels::start(state, &Whose::Account(uid.into())).await;
}

/// [`account`]'s linking for every moved account (the server started).
pub(crate) async fn all(state: &State) {
    let accounts = match open::moved_accounts(state).await {
        Ok(a) => a,
        Err(e) => return tracing::warn!("linking: {e}"),
    };
    for uid in accounts {
        if let Err(e) = schedules(state, &uid).await {
            tracing::warn!("linking the schedules of {uid}: {e}");
        }
    }
}

/// [`account`]'s linking for the moved accounts that still have a schedule
/// to link: the server stopped or failed before it was done, or could not
/// read the workspace then.
pub(crate) async fn rest(state: &State) {
    let left = state
        .db
        .call(|c| {
            let mut q = c.prepare(
                "SELECT DISTINCT s.user_id FROM scheduled_snippets s
                 JOIN users u ON u.id = s.user_id AND u.hub_moved IS NOT NULL
                 WHERE s.snippet IS NULL AND s.off_reason IS NULL",
            )?;
            let ids = q.query_map([], |r| r.get::<_, String>(0))?;
            Ok(ids.collect::<Result<Vec<_>, _>>()?)
        })
        .await;
    match left {
        Ok(left) => {
            for uid in left {
                if let Err(e) = schedules(state, &uid).await {
                    tracing::warn!("linking the schedules of {uid}: {e}");
                }
            }
        }
        Err(e) => tracing::warn!("linking: {e}"),
    }
}

struct Old {
    id: Uuid,
    host: Uuid,
    name: String,
    body: Option<String>,
    schedule: String,
    enabled: bool,
}

/// Gives each of `uid`'s schedules from before the snippet of its host's
/// workspace with the same name and commands. With none, it turns off and
/// says so. One whose time passed while nothing ran waits for its next time,
/// not for the hour the person unlocks. One whose workspace the server can't read now is left for later.
async fn schedules(state: &State, uid: &str) -> Result<(), AppError> {
    let whose = Whose::Account(uid.into());
    for old in unlinked(state, uid).await? {
        let found = match open::host_of(state, &whose, old.host).await {
            Ok((w, _)) => w
                .snap
                .snippets
                .iter()
                .find(|s| {
                    s.name.trim() == old.name.trim() && Some(s.body.as_str()) == old.body.as_deref()
                })
                .map(|s| s.id.0),
            Err(AppError::Api(ErrorCode::NotFound, _)) => None,
            Err(AppError::Api(ErrorCode::NotMoved, _)) => continue,
            Err(e) => return Err(e),
        };
        if found.is_none() && old.enabled {
            turn_off(state, &whose, old.id, old.host, &old.name, PICK_SNIPPET).await;
            continue;
        }
        let id = old.id.to_string();
        let now = now();
        let next = serde_json::from_str::<Schedule>(&old.schedule)
            .map(|s| s.next_after(now))
            .ok();
        state
            .db
            .call(move |c| {
                Ok(match found {
                    // The snippet holds them now.
                    Some(s) => c.execute(
                        "UPDATE scheduled_snippets SET snippet = ?2, name = '', body = x'',
                         key_fp = '',
                         next_run = CASE WHEN next_run <= ?3 THEN ?4 ELSE next_run END
                         WHERE id = ?1",
                        params![id, &s.as_bytes()[..], now, next],
                    )?,
                    // One the person had switched off: nothing stops, so no notice.
                    None => c.execute(
                        "UPDATE scheduled_snippets SET enabled = 0, next_run = NULL,
                         off_reason = ?2 WHERE id = ?1",
                        params![id, PICK_SNIPPET],
                    )?,
                })
            })
            .await?;
    }
    Ok(())
}

async fn unlinked(state: &State, uid: &str) -> Result<Vec<Old>, AppError> {
    let uid = uid.to_owned();
    type Kept = (String, String, String, Vec<u8>, String, String, bool);
    let rows: Vec<Kept> = state
        .db
        .call(move |c| {
            let mut q = c.prepare(
                "SELECT id, host, name, body, key_fp, schedule, enabled FROM scheduled_snippets
                 WHERE user_id = ?1 AND snippet IS NULL AND off_reason IS NULL",
            )?;
            let rows = q.query_map([&uid], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, host, name, body, fp, schedule, enabled)| {
            let id = Uuid::parse_str(&id).ok()?;
            Some(Old {
                id,
                host: Uuid::parse_str(&host).ok()?,
                name,
                body: kept_body(&state.sessions_key, id, &body, &fp),
                schedule,
                enabled,
            })
        })
        .collect())
}
