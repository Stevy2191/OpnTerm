// SPDX-License-Identifier: AGPL-3.0-or-later
//! Moving an account's server workspaces to keys of their own, step by step:
//! an app registers each workspace's key, seals its items again with it
//! (`crate::api::sync`), and says done. The log keeps ids, states and
//! fingerprints only.

use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::look::account_look_workspace;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::hub::{
    DoneResponse, RegisterRequest, WorkspaceList, WorkspaceRow, WorkspaceState,
};
use opnterm_proto::sharing::is_guest_workspace;
use opnterm_proto::{B64, Empty, ErrorCode};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::now;
use crate::sessions::whose::Whose;
use crate::shared::guests;

fn workspace_id(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::code(ErrorCode::NotFound))
}

fn state_of(s: &str) -> WorkspaceState {
    if s == "moved" {
        WorkspaceState::Moved
    } else {
        WorkspaceState::Moving
    }
}

fn account_moved(c: &Connection, uid: &str) -> Result<bool, AppError> {
    Ok(c.query_row(
        "SELECT hub_moved IS NOT NULL FROM users WHERE id = ?1",
        [uid],
        |r| r.get(0),
    )?)
}

/// `GET /v1/workspaces`.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<WorkspaceList>, AppError> {
    let uid = user.uid;
    let fp = state.sessions_key.fingerprint.clone();
    let (moved, workspaces) = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let mut q = tx.prepare(
                "SELECT id, state, key_fp, sealed_to FROM workspaces
                 WHERE user_id = ?1 ORDER BY created, id",
            )?;
            let rows = q
                .query_map([&uid], |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?
                .map(|row| {
                    let (id, state, key_fp, sealed_to) = row?;
                    Ok(WorkspaceRow {
                        id: Uuid::from_slice(&id).map_err(AppError::internal)?,
                        state: state_of(&state),
                        key_fp,
                        server_can_open: sealed_to == fp,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((account_moved(&tx, &uid)?, rows))
        })
        .await?;
    Ok(Json(WorkspaceList {
        moved,
        workspaces,
        sessions_key: B64(state.sessions_key.public.to_vec()),
    }))
}

/// `PUT /v1/workspaces/{id}`: hands a workspace's key over. The first key
/// wins; the same key again replaces the server's copy (a retry, or after
/// the server lost its sessions key).
pub async fn register(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<RegisterRequest>,
) -> Result<Json<WorkspaceRow>, AppError> {
    let ws = workspace_id(&id)?;
    let me = Uuid::parse_str(&user.uid).map_err(AppError::internal)?;
    let RegisterRequest { key_fp, sealed } = req;
    if sealed.user != me || sealed.workspace != ws {
        return Err(AppError::Api(
            ErrorCode::Forbidden,
            "the key is for another account or workspace",
        ));
    }
    if ws == account_look_workspace(AccountId(me)).0 || is_guest_workspace(ws) {
        return Err(AppError::bad_request("not a workspace of its own"));
    }
    let current = state.sessions_key.fingerprint.clone();
    if sealed.key != current {
        return Err(AppError::Api(
            ErrorCode::SessionsKeyChanged,
            "the key is sealed to another sessions key",
        ));
    }
    let key = state
        .sessions_key
        .open_workspace_key(&sealed)
        .map_err(|_| AppError::bad_request("the workspace key does not open"))?;
    if key.fingerprint() != key_fp {
        return Err(AppError::bad_request(
            "the workspace key does not match its fingerprint",
        ));
    }
    let json = serde_json::to_string(&sealed).map_err(AppError::internal)?;
    let uid = user.uid.clone();
    let fp = key_fp.clone();
    let kept = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if crate::shared::is_shared(&tx, ws)? {
                hand_over_shared(&tx, &uid, ws, &fp, (&json, &current))?;
                tx.commit()?;
                return Ok(WorkspaceState::Moved);
            }
            let old: Option<(String, String)> = tx
                .query_row(
                    "SELECT key_fp, state FROM workspaces WHERE user_id = ?1 AND id = ?2",
                    params![uid, &ws.as_bytes()[..]],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let kept = match old {
                Some((old_fp, _)) if old_fp != fp => return Err(AppError::Taken(old_fp)),
                Some((_, kept)) => {
                    tx.execute(
                        "UPDATE workspaces SET sealed = ?3, sealed_to = ?4
                         WHERE user_id = ?1 AND id = ?2",
                        params![uid, &ws.as_bytes()[..], json, current],
                    )?;
                    state_of(&kept)
                }
                None => {
                    tx.execute(
                        "INSERT INTO workspaces (user_id, id, state, key_fp, sealed, sealed_to,
                                                 created)
                         VALUES (?1, ?2, 'moving', ?3, ?4, ?5, ?6)",
                        params![uid, &ws.as_bytes()[..], fp, json, current, now()],
                    )?;
                    WorkspaceState::Moving
                }
            };
            tx.commit()?;
            Ok(kept)
        })
        .await?;
    tracing::info!(
        "workspace {ws} of {} registered with key {key_fp}",
        user.uid
    );
    Ok(Json(WorkspaceRow {
        id: ws,
        state: kept,
        key_fp,
        server_can_open: true,
    }))
}

/// The key of a shared workspace, again after the server lost its sessions
/// key: the same key, from an Owner or Editor. Anyone else's device still
/// takes the workspace for its own.
fn hand_over_shared(
    c: &Connection,
    uid: &str,
    ws: Uuid,
    fp: &str,
    (sealed, sealed_to): (&str, &str),
) -> Result<(), AppError> {
    if !crate::shared::role_of(c, uid, ws)?.is_some_and(|r| r.can_edit()) {
        return Err(AppError::Api(
            ErrorCode::WorkspaceShared,
            "the workspace is a shared one",
        ));
    }
    let blob = &ws.as_bytes()[..];
    let have: String = c.query_row(
        "SELECT key_fp FROM shared_workspaces WHERE id = ?1",
        [blob],
        |r| r.get(0),
    )?;
    if have != fp {
        return Err(AppError::Taken(have));
    }
    c.execute(
        "UPDATE shared_workspaces SET sealed = ?2, sealed_to = ?3 WHERE id = ?1",
        params![blob, sealed, sealed_to],
    )?;
    Ok(())
}

/// `POST /v1/workspaces/{id}/done`: ends the workspace's move once none of
/// its items is still sealed the old way, and the account's with its last
/// workspace. An item stored before the move names no workspace, so any of
/// them holds every workspace back.
pub async fn done(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<DoneResponse>, AppError> {
    let ws = workspace_id(&id)?;
    let uid = user.uid.clone();
    let res = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let ws_blob = &ws.as_bytes()[..];
            let known: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM workspaces WHERE user_id = ?1 AND id = ?2)",
                params![uid, ws_blob],
                |r| r.get(0),
            )?;
            if !known {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            let key_item = workspace_key_id(WorkspaceId(ws));
            let info = workspace_info_id(WorkspaceId(ws));
            let left: u32 = tx.query_row(
                "SELECT COUNT(*) FROM items WHERE user_id = ?1 AND (seal = 0
                    OR (workspace = ?2 AND seal = 1 AND id != ?3
                        AND NOT (id = ?4 AND deleted = 1)))",
                params![uid, ws_blob, &key_item.as_bytes()[..], &info.as_bytes()[..]],
                |r| r.get(0),
            )?;
            if left > 0 {
                return Ok(DoneResponse {
                    workspace_moved: false,
                    account_moved: account_moved(&tx, &uid)?,
                    left,
                });
            }
            let has_key: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM items WHERE user_id = ?1 AND id = ?2)",
                params![uid, &key_item.as_bytes()[..]],
                |r| r.get(0),
            )?;
            if !has_key {
                return Err(AppError::bad_request(
                    "push the workspace's key item before ending its move",
                ));
            }
            tx.execute(
                "UPDATE workspaces SET state = 'moved', moved_at = ?3
                 WHERE user_id = ?1 AND id = ?2 AND state != 'moved'",
                params![uid, ws_blob, now()],
            )?;
            tx.execute(
                "UPDATE users SET hub_moved = ?2 WHERE id = ?1 AND hub_moved IS NULL
                 AND NOT EXISTS (SELECT 1 FROM workspaces
                                 WHERE user_id = ?1 AND state != 'moved')",
                params![uid, now()],
            )?;
            let res = DoneResponse {
                workspace_moved: true,
                account_moved: account_moved(&tx, &uid)?,
                left: 0,
            };
            tx.commit()?;
            Ok(res)
        })
        .await?;
    if res.workspace_moved {
        tracing::info!(
            "workspace {ws} of {} moved (account moved: {})",
            user.uid,
            res.account_moved
        );
    }
    if res.account_moved {
        // On its own: it goes on when the app hangs up before the answer.
        let (state, uid) = (state.clone(), user.uid.clone());
        let linked = tokio::spawn(async move { super::link::account(&state, &uid).await });
        let _ = linked.await;
    }
    Ok(Json(res))
}

/// `DELETE /v1/workspaces/{id}`: removes the workspace, the server's copy of
/// its key and its items, except its deletion marker, which tells devices
/// that are behind. The marker must be stored first, sealed with the account
/// key: nothing else can open it afterwards. A shared workspace needs none
/// ([`crate::shared::members::delete`]).
pub async fn delete(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let ws = workspace_id(&id)?;
    if crate::shared::members::delete(&state, &user.uid, ws).await? {
        return Ok(Json(Empty {}));
    }
    let uid = user.uid.clone();
    let guests = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let ws_blob = &ws.as_bytes()[..];
            let info = workspace_info_id(WorkspaceId(ws));
            let marked: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM items WHERE user_id = ?1 AND id = ?2
                                AND workspace = ?3 AND deleted = 1 AND seal = 1)",
                params![uid, &info.as_bytes()[..], ws_blob],
                |r| r.get(0),
            )?;
            let known: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM workspaces WHERE user_id = ?1 AND id = ?2)",
                params![uid, ws_blob],
                |r| r.get(0),
            )?;
            if !marked {
                return Err(if known {
                    AppError::Api(
                        ErrorCode::WorkspaceMoved,
                        "push the workspace's deletion marker first, sealed with the account key",
                    )
                } else {
                    AppError::code(ErrorCode::NotFound)
                });
            }
            tx.execute(
                "DELETE FROM items WHERE user_id = ?1 AND workspace = ?2 AND id != ?3",
                params![uid, ws_blob, &info.as_bytes()[..]],
            )?;
            tx.execute(
                "DELETE FROM workspaces WHERE user_id = ?1 AND id = ?2",
                params![uid, ws_blob],
            )?;
            let guests = guests::of(&tx, &Whose::Account(uid))?;
            tx.commit()?;
            Ok(guests)
        })
        .await?;
    state.hub_keys.forget(&user.uid, ws);
    state.hub_opened.forget(&user.uid, ws);
    guests::refresh_all(&state, guests).await;
    tracing::info!("workspace {ws} of {} deleted", user.uid);
    Ok(Json(Empty {}))
}
