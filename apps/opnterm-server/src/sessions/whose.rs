// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whose the work is that the server does with nobody attached (tunnels,
//! schedules, metrics): an account's, for the hosts of its own workspaces,
//! or a shared workspace's. A shared workspace's work runs once for all its
//! members and goes on when the person who made it leaves.

use opnterm_core::model::Host;
use opnterm_proto::ErrorCode;
use opnterm_proto::sharing::Role;
use opnterm_sync::snapshot::OpenedWorkspace;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Arc;
use uuid::Uuid;

use crate::api::State;
use crate::error::AppError;
use crate::hub::open;
use crate::shared;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Whose {
    Account(String),
    Shared(Uuid),
}

impl Whose {
    /// The `whose` column of the work's tables.
    pub(crate) fn key(&self) -> String {
        match self {
            Whose::Account(uid) => uid.clone(),
            Whose::Shared(ws) => format!("ws:{}", ws.simple()),
        }
    }

    /// The `user_id` and `workspace` columns.
    pub(crate) fn columns(&self) -> (Option<&str>, Option<&[u8]>) {
        match self {
            Whose::Account(uid) => (Some(uid), None),
            Whose::Shared(ws) => (None, Some(ws.as_bytes())),
        }
    }

    /// From the `user_id` and `workspace` columns, at `user` and the next.
    pub(crate) fn from_row(r: &rusqlite::Row<'_>, user: usize) -> rusqlite::Result<Option<Whose>> {
        if let Some(uid) = r.get::<_, Option<String>>(user)? {
            return Ok(Some(Whose::Account(uid)));
        }
        let ws = r.get::<_, Option<Vec<u8>>>(user + 1)?;
        Ok(ws
            .and_then(|b| Uuid::from_slice(&b).ok())
            .map(Whose::Shared))
    }

    /// `uid`'s own work and that of every shared workspace `uid` is in.
    pub(crate) fn seen_by(c: &Connection, uid: &str) -> Result<Vec<Whose>, AppError> {
        let mut all = vec![Whose::Account(uid.to_owned())];
        all.extend(shared::of(c, uid)?.into_iter().map(Whose::Shared));
        Ok(all)
    }

    /// Refused unless `uid` may do what takes the role `least`. Someone it
    /// does not concern learns nothing.
    pub(crate) fn need(&self, c: &Connection, uid: &str, least: Role) -> Result<(), AppError> {
        match self {
            Whose::Account(own) if own == uid => Ok(()),
            Whose::Account(_) => Err(AppError::code(ErrorCode::NotFound)),
            Whose::Shared(ws) => shared::need(c, uid, *ws, least).map(|_| ()),
        }
    }

    /// Whether the server works for it: the account, or one of the
    /// members', is there and not disabled.
    pub(crate) fn permitted(&self, c: &Connection) -> Result<bool, AppError> {
        Ok(match self {
            Whose::Account(uid) => c.query_row(
                "SELECT EXISTS (SELECT 1 FROM users WHERE id = ?1 AND disabled = 0)",
                [uid],
                |r| r.get(0),
            )?,
            Whose::Shared(ws) => c.query_row(
                "SELECT EXISTS (SELECT 1 FROM workspace_members m JOIN users u ON u.id = m.user_id
                                WHERE m.workspace = ?1 AND u.disabled = 0)",
                [&ws.as_bytes()[..]],
                |r| r.get(0),
            )?,
        })
    }

    /// Who gets its notices: the account, or the workspace's Owners and
    /// Editors who did not turn them off.
    pub(crate) fn told(&self, c: &Connection) -> Result<Vec<String>, AppError> {
        let ws = match self {
            Whose::Account(uid) => return Ok(vec![uid.clone()]),
            Whose::Shared(ws) => ws,
        };
        let mut q = c.prepare(
            "SELECT user_id FROM workspace_members
             WHERE workspace = ?1 AND role IN (?2, ?3) AND muted = 0 ORDER BY joined, user_id",
        )?;
        let ids = q.query_map(
            params![
                &ws.as_bytes()[..],
                Role::Owner.as_str(),
                Role::Editor.as_str()
            ],
            |r| r.get(0),
        )?;
        Ok(ids.collect::<Result<_, _>>()?)
    }
}

/// Everyone and every shared workspace the server may have work for.
pub(crate) async fn all(state: &State) -> Result<Vec<Whose>, AppError> {
    let accounts = open::moved_accounts(state).await?;
    let mut all: Vec<Whose> = accounts.into_iter().map(Whose::Account).collect();
    let shared = state
        .db
        .call(|c| {
            let mut q = c.prepare(
                "SELECT id FROM shared_workspaces WHERE guest IS NULL ORDER BY created, id",
            )?;
            let ids = q.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
            ids.map(|id| Uuid::from_slice(&id?).map_err(AppError::internal))
                .collect::<Result<Vec<_>, _>>()
        })
        .await?;
    all.extend(shared.into_iter().map(Whose::Shared));
    Ok(all)
}

/// [`Whose::permitted`].
pub(crate) async fn permitted(state: &State, whose: &Whose) -> Result<bool, AppError> {
    let whose = whose.clone();
    state.db.call(move |c| whose.permitted(c)).await
}

/// [`Whose::seen_by`].
pub(crate) async fn seen_by(state: &State, uid: &str) -> Result<Vec<Whose>, AppError> {
    let uid = uid.to_owned();
    state.db.call(move |c| Whose::seen_by(c, &uid)).await
}

/// The host `host` as `uid` finds it, its workspace, and whose the work on
/// it is.
pub(crate) async fn of_host(
    state: &State,
    uid: &str,
    host: Uuid,
) -> Result<(Whose, Arc<OpenedWorkspace>, Host), AppError> {
    let (w, h) = open::host(state, uid, host).await?;
    let ws = w.workspace.id.0;
    let shared = state.db.call(move |c| shared::is_shared(c, ws)).await?;
    let whose = match shared {
        true => Whose::Shared(ws),
        false => Whose::Account(uid.to_owned()),
    };
    Ok((whose, w, h))
}

/// Gives the work on `host`s of `uid`'s workspace `ws`, which is shared
/// from now on, to the workspace. The hosts are its items. Returns those a
/// tunnel goes through: it has to start again as the workspace's.
pub(crate) fn hand_to_workspace(
    c: &Connection,
    uid: &str,
    ws: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    let blob = &ws.as_bytes()[..];
    let ids: Vec<Uuid> = {
        let mut q = c.prepare("SELECT id FROM shared_items WHERE workspace = ?1")?;
        q.query_map([blob], |r| r.get::<_, Vec<u8>>(0))?
            .map(|id| Uuid::from_slice(&id?).map_err(AppError::internal))
            .collect::<Result<_, _>>()?
    };
    let mut tunnels = Vec::new();
    for id in ids {
        let host = id.to_string();
        let row = params![blob, uid, host];
        let moved = c.execute(
            "UPDATE server_tunnels SET user_id = NULL, workspace = ?1
             WHERE user_id = ?2 AND host = ?3",
            row,
        )?;
        if moved > 0 {
            tunnels.push(id);
        }
        c.execute(
            "UPDATE scheduled_snippets SET user_id = NULL, workspace = ?1, made_by = ?2
             WHERE user_id = ?2 AND host = ?3",
            row,
        )?;
        c.execute(
            "UPDATE host_shares SET user_id = NULL, workspace = ?1
             WHERE user_id = ?2 AND host = ?3",
            params![blob, uid, &id.as_bytes()[..]],
        )?;
        c.execute(
            "UPDATE metrics_samples SET user_id = NULL, workspace = ?1
             WHERE user_id = ?2 AND host = ?3",
            row,
        )?;
    }
    Ok(tunnels)
}

/// Who asks when an approval rule holds a shared workspace's schedule: who
/// made it, while a member, or else the Owner who is there longest.
pub(crate) fn asker(c: &Connection, ws: Uuid, made_by: Option<&str>) -> Result<String, AppError> {
    let blob = &ws.as_bytes()[..];
    c.query_row(
        "SELECT m.user_id FROM workspace_members m JOIN users u ON u.id = m.user_id
         WHERE m.workspace = ?1 AND u.disabled = 0
         ORDER BY m.user_id IS ?2 DESC, m.role = ?3 DESC, m.joined, m.user_id LIMIT 1",
        params![blob, made_by, Role::Owner.as_str()],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(AppError::code(ErrorCode::NotFound))
}
