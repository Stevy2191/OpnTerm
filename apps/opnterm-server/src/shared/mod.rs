// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared workspaces (#131, piece 2): a workspace with members. Its items
//! and its key leave the account it came from for a store of its own
//! (`shared_workspaces`, `shared_items`), so it outlives any one member.
//!
//! Every request asks for the caller's role again ([`need`]): someone
//! removed gets nothing more from that moment.

pub mod guests;
pub mod items;
pub mod members;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::ErrorCode;
use opnterm_proto::sharing::{GoneWhy, LAST_PRIVATE, READ_ONLY, Role};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use crate::error::AppError;
use crate::now;

/// Lines of a workspace's log kept.
const LOG_KEPT: i64 = 1000;

pub(crate) fn parse_id(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(|_| AppError::code(ErrorCode::NotFound))
}

/// `uid`'s role in the shared workspace `ws`; `None` for someone else.
pub(crate) fn role_of(c: &Connection, uid: &str, ws: Uuid) -> Result<Option<Role>, AppError> {
    let role: Option<String> = c
        .query_row(
            "SELECT role FROM workspace_members WHERE workspace = ?1 AND user_id = ?2",
            params![&ws.as_bytes()[..], uid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(role.as_deref().and_then(Role::parse))
}

/// The caller's role, at least `least`. Someone who is not a member learns
/// nothing, not even that the workspace is there.
pub(crate) fn need(c: &Connection, uid: &str, ws: Uuid, least: Role) -> Result<Role, AppError> {
    let role = role_of(c, uid, ws)?.ok_or(AppError::code(ErrorCode::NotFound))?;
    if role < least {
        return Err(AppError::Api(ErrorCode::Forbidden, READ_ONLY));
    }
    Ok(role)
}

pub(crate) fn is_shared(c: &Connection, ws: Uuid) -> Result<bool, AppError> {
    Ok(c.query_row(
        "SELECT EXISTS (SELECT 1 FROM shared_workspaces WHERE id = ?1)",
        [&ws.as_bytes()[..]],
        |r| r.get(0),
    )?)
}

/// The shared workspaces `uid` is in, without the one for single hosts
/// ([`guests`]).
pub(crate) fn of(c: &Connection, uid: &str) -> Result<Vec<Uuid>, AppError> {
    let mut q = c.prepare(
        "SELECT m.workspace FROM workspace_members m
         JOIN shared_workspaces w ON w.id = m.workspace
         WHERE m.user_id = ?1 AND w.guest IS NULL ORDER BY m.joined, m.workspace",
    )?;
    let ids = q.query_map([uid], |r| r.get::<_, Vec<u8>>(0))?;
    ids.map(|id| Uuid::from_slice(&id?).map_err(AppError::internal))
        .collect()
}

/// Adds a line to the workspace's log: who did what to whom, never what is
/// in the workspace.
pub(crate) fn log(
    c: &Connection,
    ws: Uuid,
    by: &str,
    event: &str,
    detail: Option<&str>,
) -> Result<(), AppError> {
    let ws = &ws.as_bytes()[..];
    c.execute(
        "INSERT INTO workspace_log (workspace, at, by_name, event, detail)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![ws, now(), by, event, detail],
    )?;
    c.execute(
        "DELETE FROM workspace_log WHERE workspace = ?1 AND id <= (
             SELECT id FROM workspace_log WHERE workspace = ?1
             ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        params![ws, LOG_KEPT],
    )?;
    Ok(())
}

/// The user name of an account.
pub(crate) fn name_of(c: &Connection, uid: &str) -> Result<String, AppError> {
    Ok(c.query_row(
        "SELECT COALESCE(username, email) FROM users WHERE id = ?1",
        [uid],
        |r| r.get(0),
    )?)
}

/// Makes `uid`'s own workspace `ws` a shared one with `uid` as its Owner:
/// its items move over as they are (they are bound to the workspace, not to
/// the account), deletion markers too. The account keeps its key item, from
/// which its other devices read the key.
pub(crate) fn convert(tx: &Transaction<'_>, uid: &str, ws: Uuid) -> Result<(), AppError> {
    let blob = &ws.as_bytes()[..];
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM workspaces WHERE user_id = ?1 AND id = ?2",
            params![uid, blob],
            |r| r.get(0),
        )
        .optional()?;
    match state.as_deref() {
        None => return Err(AppError::code(ErrorCode::NotFound)),
        Some("moved") => {}
        Some(_) => {
            return Err(AppError::Api(
                ErrorCode::NotMoved,
                opnterm_proto::hub::NOT_MOVED,
            ));
        }
    }
    let others: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM workspaces WHERE user_id = ?1 AND id != ?2)",
        params![uid, blob],
        |r| r.get(0),
    )?;
    if !others {
        return Err(AppError::bad_request(LAST_PRIVATE));
    }
    let key_item = workspace_key_id(WorkspaceId(ws));
    let key_item = &key_item.as_bytes()[..];
    // Its deletion marker is sealed with the account key: it is being deleted.
    let foreign: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM items WHERE user_id = ?1 AND workspace = ?2
                        AND id != ?3 AND seal != ?4)",
        params![uid, blob, key_item, crate::api::sync::SEAL_WORKSPACE],
        |r| r.get(0),
    )?;
    if foreign {
        return Err(AppError::code(ErrorCode::NotFound));
    }
    tx.execute(
        "INSERT INTO shared_workspaces (id, revision, key_fp, sealed, sealed_to, created)
         SELECT id, 0, key_fp, sealed, sealed_to, ?3 FROM workspaces
         WHERE user_id = ?1 AND id = ?2",
        params![uid, blob, now()],
    )?;
    tx.execute(
        "INSERT INTO shared_items (workspace, id, version, revision, deleted, ciphertext,
                                   updated, updated_by)
         SELECT workspace, id, version, ROW_NUMBER() OVER (ORDER BY revision), deleted,
                ciphertext, updated, user_id
         FROM items WHERE user_id = ?1 AND workspace = ?2 AND id != ?3",
        params![uid, blob, key_item],
    )?;
    tx.execute(
        "UPDATE shared_workspaces SET revision =
             (SELECT COALESCE(MAX(revision), 0) FROM shared_items WHERE workspace = ?1)
         WHERE id = ?1",
        [blob],
    )?;
    tx.execute(
        "DELETE FROM items WHERE user_id = ?1 AND workspace = ?2 AND id != ?3",
        params![uid, blob, key_item],
    )?;
    tx.execute(
        "DELETE FROM workspaces WHERE user_id = ?1 AND id = ?2",
        params![uid, blob],
    )?;
    tx.execute(
        "INSERT INTO workspace_members (workspace, user_id, role, joined)
         VALUES (?1, ?2, ?3, ?4)",
        params![blob, uid, Role::Owner.as_str(), now()],
    )?;
    log(tx, ws, &name_of(tx, uid)?, "shared", None)
}

/// Ends `uid`'s membership and tells their devices why. Their copy of the
/// key goes with it.
fn put_out(tx: &Connection, uid: &str, ws: Uuid, why: GoneWhy) -> Result<(), AppError> {
    let blob = &ws.as_bytes()[..];
    tx.execute(
        "DELETE FROM workspace_members WHERE workspace = ?1 AND user_id = ?2",
        params![blob, uid],
    )?;
    tx.execute(
        "DELETE FROM items WHERE user_id = ?1 AND workspace = ?2",
        params![uid, blob],
    )?;
    let why = match why {
        GoneWhy::Removed => "removed",
        GoneWhy::Left => "left",
        GoneWhy::Deleted => "deleted",
    };
    tx.execute(
        "INSERT OR REPLACE INTO workspace_gone (user_id, workspace, why, at)
         VALUES (?1, ?2, ?3, ?4)",
        params![uid, blob, why, now()],
    )?;
    Ok(())
}
