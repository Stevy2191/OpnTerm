// SPDX-License-Identifier: AGPL-3.0-or-later
//! The items of a shared workspace: `GET` and `POST
//! /v1/workspaces/{id}/items`. As `crate::api::sync`, with the workspace's
//! own revisions and quota, for its members; only an Owner or Editor stores
//! anything.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, RawQuery, State as S};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::sharing::{Role, SharedPull, SharedPush};
use opnterm_proto::sync_limits::{MAX_ITEM_BYTES, PAGE_MAX_ITEMS};
use opnterm_proto::{
    B64, ErrorCode, PullQuery, PullResponse, PushItem, PushResponse, PushResult, Seal, SyncItem,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;

use super::{guests, need, parse_id};
use crate::api::sync::{MAX_DELETE_MARKER_BYTES, PageBuilder, uuid_from};
use crate::api::{AuthUser, State, SyncJson};
use crate::config::SyncQuota;
use crate::error::AppError;
use crate::now;

pub async fn pull(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Json<SharedPull>, AppError> {
    let ws = parse_id(&id)?;
    let q = PullQuery::parse(query.as_deref().unwrap_or(""))
        .ok_or_else(|| AppError::bad_request("invalid query"))?;
    if q.limit == 0 {
        return Err(AppError::bad_request("limit must be at least 1"));
    }
    let since = i64::try_from(q.since).map_err(|_| AppError::bad_request("invalid query"))?;
    let limit = (q.limit as usize).min(PAGE_MAX_ITEMS);
    let mut res = state
        .db
        .call(move |c| {
            // One read transaction: the role, the page and the counter agree.
            let tx = c.transaction()?;
            need(&tx, &user.uid, ws, Role::User)?;
            let blob = &ws.as_bytes()[..];
            let revision: i64 = tx.query_row(
                "SELECT revision FROM shared_workspaces WHERE id = ?1",
                [blob],
                |r| r.get(0),
            )?;
            let mut st = tx.prepare(
                "SELECT id, version, revision, ciphertext, updated_by FROM shared_items
                 WHERE workspace = ?1 AND revision > ?2 ORDER BY revision LIMIT ?3",
            )?;
            let mut rows = st.query(params![blob, since, limit as i64 + 1])?;
            let mut page = PageBuilder::new(limit);
            let mut changed_by = BTreeMap::new();
            while let Some(r) = rows.next()? {
                let item = SyncItem {
                    id: uuid_from(r.get(0)?)?,
                    version: r.get::<_, i64>(1)? as u64,
                    revision: r.get::<_, i64>(2)? as u64,
                    ciphertext: B64(r.get(3)?),
                    workspace: Some(ws),
                    seal: Seal::Workspace,
                };
                let (item_id, by) = (item.id, r.get::<_, String>(4)?);
                if !page.add(item) {
                    break;
                }
                if let Ok(by) = Uuid::parse_str(&by) {
                    changed_by.insert(item_id, by);
                }
            }
            let (items, has_more) = page.finish();
            Ok(SharedPull {
                page: PullResponse {
                    items,
                    server_revision: revision as u64,
                    has_more,
                    rolled_back: None,
                },
                changed_by,
            })
        })
        .await?;
    res.page.rolled_back = state.updates.rolled_back().await;
    Ok(Json(res))
}

pub async fn push(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    SyncJson(req): SyncJson<SharedPush>,
) -> Result<Json<PushResponse>, AppError> {
    let ws = parse_id(&id)?;
    if req.items.len() > PAGE_MAX_ITEMS {
        return Err(AppError::bad_request("too many items in one request"));
    }
    let quota = state.sync_quota;
    let gone = guests::deleted_in(&req.items);
    let res = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            need(&tx, &user.uid, ws, Role::Editor)?;
            let mut store = Store::load(&tx, ws, user.uid, quota)?;
            if store.key_fp != req.key_fp {
                return Err(AppError::Taken(store.key_fp));
            }
            let results = req
                .items
                .into_iter()
                .map(|item| push_one(&tx, &mut store, item))
                .collect::<Result<Vec<_>, AppError>>()?;
            tx.execute(
                "UPDATE shared_workspaces SET revision = ?2 WHERE id = ?1",
                params![&ws.as_bytes()[..], store.revision],
            )?;
            tx.commit()?;
            Ok(PushResponse {
                results,
                server_revision: store.revision as u64,
            })
        })
        .await?;
    guests::after_delete(&state, gone).await;
    Ok(Json(res))
}

/// The workspace's counters, kept up to date while one push runs.
struct Store {
    ws: Uuid,
    /// Who pushes.
    by: String,
    key_fp: String,
    quota: SyncQuota,
    revision: i64,
    live_items: u64,
    total_bytes: u64,
}

impl Store {
    fn load(tx: &Transaction, ws: Uuid, by: String, quota: SyncQuota) -> Result<Store, AppError> {
        let blob = &ws.as_bytes()[..];
        let (revision, key_fp) = tx.query_row(
            "SELECT revision, key_fp FROM shared_workspaces WHERE id = ?1",
            [blob],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (live, bytes): (i64, i64) = tx.query_row(
            "SELECT COALESCE(SUM(deleted = 0), 0), COALESCE(SUM(length(ciphertext)), 0)
             FROM shared_items WHERE workspace = ?1",
            [blob],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Store {
            ws,
            by,
            key_fp,
            quota,
            revision,
            live_items: live as u64,
            total_bytes: bytes as u64,
        })
    }
}

/// One pushed item, checked as `crate::api::sync` does. The workspace's name
/// can change but not be deleted: that is `DELETE /v1/workspaces/{id}`.
fn push_one(tx: &Transaction, store: &mut Store, item: PushItem) -> Result<PushResult, AppError> {
    let id = item.id;
    let rejected = |code| Ok(PushResult::Rejected { id, code });
    let size = item.ciphertext.len();
    if size > MAX_ITEM_BYTES {
        return rejected(ErrorCode::PayloadTooLarge);
    }
    let (Ok(base), Ok(version)) = (
        i64::try_from(item.base_version),
        i64::try_from(item.version),
    ) else {
        return rejected(ErrorCode::BadRequest);
    };
    let ws = WorkspaceId(store.ws);
    if size == 0
        || version <= base
        || item.workspace != Some(store.ws)
        || item.seal != Seal::Workspace
        || id == workspace_key_id(ws)
        || (item.deleted && id == workspace_info_id(ws))
    {
        return rejected(ErrorCode::BadRequest);
    }
    let blob = &store.ws.as_bytes()[..];
    type Stored = (i64, i64, bool, Vec<u8>);
    let stored: Option<Stored> = tx
        .query_row(
            "SELECT version, revision, deleted, ciphertext FROM shared_items
             WHERE workspace = ?1 AND id = ?2",
            params![blob, &id.as_bytes()[..]],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (old_live, old_bytes) = match stored {
        Some((at, revision, _, ciphertext)) if at != base => {
            return Ok(PushResult::Conflict {
                current: SyncItem {
                    id,
                    version: at as u64,
                    revision: revision as u64,
                    ciphertext: B64(ciphertext),
                    workspace: Some(store.ws),
                    seal: Seal::Workspace,
                },
            });
        }
        Some((_, _, deleted, ciphertext)) => (u64::from(!deleted), ciphertext.len() as u64),
        None if base != 0 => return rejected(ErrorCode::NotFound),
        None => (0, 0),
    };
    let known = base != 0;
    let new_live = u64::from(!item.deleted);
    let live_items = store.live_items - old_live + new_live;
    let total_bytes = store.total_bytes - old_bytes + size as u64;
    let over = (new_live > old_live && live_items > store.quota.max_items)
        || (size as u64 > old_bytes && total_bytes > store.quota.max_bytes);
    let small_delete = item.deleted && known && size <= MAX_DELETE_MARKER_BYTES;
    if over && !small_delete {
        return rejected(ErrorCode::QuotaExceeded);
    }
    store.revision += 1;
    tx.execute(
        "INSERT INTO shared_items (workspace, id, version, revision, deleted, ciphertext,
                                   updated, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (workspace, id) DO UPDATE SET version = excluded.version,
             revision = excluded.revision, deleted = excluded.deleted,
             ciphertext = excluded.ciphertext, updated = excluded.updated,
             updated_by = excluded.updated_by",
        params![
            blob,
            &id.as_bytes()[..],
            version,
            store.revision,
            item.deleted,
            item.ciphertext.0,
            now(),
            store.by
        ],
    )?;
    store.live_items = live_items;
    store.total_bytes = total_bytes;
    Ok(PushResult::Accepted {
        id,
        revision: store.revision as u64,
    })
}
