// SPDX-License-Identifier: AGPL-3.0-or-later
//! Encrypted item sync: `GET /v1/sync/items` (pull), `POST /v1/sync/items` (push).
//!
//! The server stores sealed items per user: id, version, the revision the
//! account's counter gave it, the workspace it is filed under, which key
//! sealed it, and ciphertext. Nothing here opens an item, and nothing is
//! logged per item. Once a workspace moved to a key of its own (#131), its
//! items are only taken sealed with that key ([`filed_right`]).

use super::{AuthUser, State, SyncJson};
use crate::config::SyncQuota;
use crate::shared::guests;
use crate::{error::AppError, now};
use axum::Json;
use axum::extract::{RawQuery, State as S};
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::look::account_look_workspace;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::sync_limits::{MAX_ITEM_BYTES, PAGE_MAX_BYTES, PAGE_MAX_ITEMS};
use opnterm_proto::{
    B64, ErrorCode, PullQuery, PullResponse, PushItem, PushRequest, PushResponse, PushResult, Seal,
    SyncItem,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;

/// A deletion marker is about 100 bytes; a delete up to this size of an item
/// the server holds is accepted even over quota.
pub(crate) const MAX_DELETE_MARKER_BYTES: usize = 4096;

/// One pull page as it fills up: at most `limit` items and
/// `PAGE_MAX_BYTES` of ciphertext, but always one item when there is any.
pub(crate) struct PageBuilder {
    limit: usize,
    bytes: usize,
    items: Vec<SyncItem>,
    more: bool,
}

impl PageBuilder {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            bytes: 0,
            items: Vec::new(),
            more: false,
        }
    }

    /// Adds the next item. `false`: it did not fit, the page is over.
    pub(crate) fn add(&mut self, item: SyncItem) -> bool {
        let size = item.ciphertext.len();
        if self.items.len() == self.limit
            || (!self.items.is_empty() && self.bytes + size > PAGE_MAX_BYTES)
        {
            self.more = true;
            return false;
        }
        self.bytes += size;
        self.items.push(item);
        true
    }

    /// The page, and whether more items follow.
    pub(crate) fn finish(self) -> (Vec<SyncItem>, bool) {
        (self.items, self.more)
    }
}

/// Items of the bearer's user stored after `since`, oldest first. A page
/// stops at `limit` items (capped at `PAGE_MAX_ITEMS`) or `PAGE_MAX_BYTES` of
/// ciphertext, whichever comes first, and always holds at least one item
/// when any remain.
pub async fn pull(
    S(state): S<State>,
    user: AuthUser,
    RawQuery(query): RawQuery,
) -> Result<Json<PullResponse>, AppError> {
    let q = PullQuery::parse(query.as_deref().unwrap_or(""))
        .ok_or_else(|| AppError::bad_request("invalid query"))?;
    if q.limit == 0 {
        return Err(AppError::bad_request("limit must be at least 1"));
    }
    let since = i64::try_from(q.since).map_err(|_| AppError::bad_request("invalid query"))?;
    let limit = (q.limit as usize).min(PAGE_MAX_ITEMS);
    let uid = user.uid;
    let res = state
        .db
        .call(move |c| {
            // One read transaction: the page and the counter agree.
            let tx = c.transaction()?;
            let server_revision: i64 = tx.query_row(
                "SELECT sync_revision FROM users WHERE id = ?1",
                [&uid],
                |r| r.get(0),
            )?;
            let mut stmt = tx.prepare(
                "SELECT id, version, revision, ciphertext, workspace, seal FROM items
                 WHERE user_id = ?1 AND revision > ?2 ORDER BY revision LIMIT ?3",
            )?;
            let mut rows = stmt.query(params![uid, since, limit as i64 + 1])?;
            let mut page = PageBuilder::new(limit);
            while let Some(r) = rows.next()? {
                let more = page.add(SyncItem {
                    id: uuid_from(r.get(0)?)?,
                    version: r.get::<_, i64>(1)? as u64,
                    revision: r.get::<_, i64>(2)? as u64,
                    ciphertext: B64(r.get(3)?),
                    workspace: r.get::<_, Option<Vec<u8>>>(4)?.map(uuid_from).transpose()?,
                    seal: seal_from(r.get(5)?),
                });
                if !more {
                    break;
                }
            }
            let (items, has_more) = page.finish();
            Ok(PullResponse {
                items,
                server_revision: server_revision as u64,
                has_more,
                rolled_back: None,
            })
        })
        .await?;
    let rolled_back = state.updates.rolled_back().await;
    Ok(Json(PullResponse { rolled_back, ..res }))
}

/// Store items of the bearer's user, all in one transaction. Each item gets
/// its own result, in request order; see `push_one`.
pub async fn push(
    S(state): S<State>,
    user: AuthUser,
    SyncJson(req): SyncJson<PushRequest>,
) -> Result<Json<PushResponse>, AppError> {
    if req.items.len() > PAGE_MAX_ITEMS {
        return Err(AppError::bad_request("too many items in one request"));
    }
    let uid = user.uid;
    let quota = state.sync_quota;
    let gone = guests::deleted_in(&req.items);
    let res = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut acct = Account::load(&tx, &uid, quota)?;
            let results = req
                .items
                .into_iter()
                .map(|item| push_one(&tx, &mut acct, item))
                .collect::<Result<Vec<_>, AppError>>()?;
            tx.execute(
                "UPDATE users SET sync_revision = ?2 WHERE id = ?1",
                params![acct.uid, acct.revision],
            )?;
            tx.commit()?;
            Ok(PushResponse {
                results,
                server_revision: acct.revision as u64,
            })
        })
        .await?;
    guests::after_delete(&state, gone).await;
    Ok(Json(res))
}

/// `items.seal`: before the move (the app named no workspace), then the
/// account key or the workspace's.
const SEAL_BEFORE: i64 = 0;
const SEAL_ACCOUNT: i64 = 1;
pub(crate) const SEAL_WORKSPACE: i64 = 2;

fn seal_from(n: i64) -> Seal {
    if n == SEAL_WORKSPACE {
        Seal::Workspace
    } else {
        Seal::Account
    }
}

/// The account's counters, kept up to date while one push runs.
struct Account {
    uid: String,
    /// Every server workspace of the account moved (#131).
    moved: bool,
    /// The hidden workspace of its look: always sealed with the account key.
    look: Uuid,
    quota: SyncQuota,
    revision: i64,
    live_items: u64,
    total_bytes: u64,
}

impl Account {
    fn load(tx: &Transaction, uid: &str, quota: SyncQuota) -> Result<Account, AppError> {
        let (revision, moved): (i64, bool) = tx.query_row(
            "SELECT sync_revision, hub_moved IS NOT NULL FROM users WHERE id = ?1",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let id = Uuid::parse_str(uid).map_err(AppError::internal)?;
        let (live, bytes): (i64, i64) = tx.query_row(
            "SELECT COALESCE(SUM(deleted = 0), 0), COALESCE(SUM(length(ciphertext)), 0)
             FROM items WHERE user_id = ?1",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Account {
            uid: uid.to_owned(),
            moved,
            look: account_look_workspace(AccountId(id)).0,
            quota,
            revision,
            live_items: live as u64,
            total_bytes: bytes as u64,
        })
    }
}

/// What the server holds for one item.
struct Stored {
    version: i64,
    revision: i64,
    deleted: bool,
    ciphertext: Vec<u8>,
    workspace: Option<Uuid>,
    seal: i64,
}

/// Whether `item` is sealed as its workspace needs, and why not:
/// - with the workspace's key: the workspace is registered, and its key item
///   is stored (else no other device could open the item);
/// - with the account key: a workspace's key item, once; a workspace's
///   deletion marker; the look; and anything in a workspace that has not
///   moved.
fn filed_right(
    tx: &Transaction,
    acct: &Account,
    item: &PushItem,
    stored: Option<&Stored>,
) -> Result<Result<(), ErrorCode>, AppError> {
    let moved = Err(ErrorCode::WorkspaceMoved);
    let bad = Err(ErrorCode::BadRequest);
    let Some(ws) = item.workspace else {
        return Ok(match item.seal {
            Seal::Workspace => bad,
            // An app that names no workspace can't undo a workspace's seal.
            Seal::Account if acct.moved || stored.is_some_and(|s| s.seal == SEAL_WORKSPACE) => {
                moved
            }
            Seal::Account => Ok(()),
        });
    };
    let key_item = workspace_key_id(WorkspaceId(ws));
    if item.id == key_item {
        let once = item.seal == Seal::Account && item.base_version == 0 && !item.deleted;
        return Ok(if once { Ok(()) } else { bad });
    }
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM workspaces WHERE user_id = ?1 AND id = ?2",
            params![acct.uid, &ws.as_bytes()[..]],
            |r| r.get(0),
        )
        .optional()?;
    // A device that does not know yet that the workspace is shared.
    if state.is_none() && crate::shared::is_shared(tx, ws)? {
        return Ok(Err(ErrorCode::WorkspaceShared));
    }
    Ok(match (item.seal, state.as_deref()) {
        (Seal::Workspace, None) => bad,
        (Seal::Workspace, Some(_)) => {
            let has_key: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM items WHERE user_id = ?1 AND id = ?2)",
                params![acct.uid, &key_item.as_bytes()[..]],
                |r| r.get(0),
            )?;
            if has_key { Ok(()) } else { bad }
        }
        (Seal::Account, _)
            if ws == acct.look
                || (item.deleted && item.id == workspace_info_id(WorkspaceId(ws))) =>
        {
            Ok(())
        }
        (Seal::Account, Some("moving")) => Ok(()),
        (Seal::Account, None) if !acct.moved => Ok(()),
        (Seal::Account, _) => moved,
    })
}

/// One pushed item, checked in this order:
/// 1. ciphertext over `MAX_ITEM_BYTES`: `payload_too_large`;
/// 2. empty ciphertext, or `version` not above `base_version`: `bad_request`;
/// 3. sealed or filed otherwise than its workspace needs ([`filed_right`]):
///    `workspace_moved` or `bad_request`;
/// 4. the stored version differs from `base_version` (or a new item's id is
///    taken): `conflict` with what is stored; a change based on an item the
///    server does not hold: `not_found`;
/// 5. over the account's quota: `quota_exceeded`. A change that adds no live
///    item and does not grow the stored bytes is always accepted, and so is
///    deleting a stored item (marker up to `MAX_DELETE_MARKER_BYTES`), so a
///    user over quota can always get back under;
/// 6. otherwise stored with the next revision: `accepted`.
fn push_one(tx: &Transaction, acct: &mut Account, item: PushItem) -> Result<PushResult, AppError> {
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
    if size == 0 || version <= base {
        return rejected(ErrorCode::BadRequest);
    }
    let stored: Option<Stored> = tx
        .query_row(
            "SELECT version, revision, deleted, ciphertext, workspace, seal FROM items
             WHERE user_id = ?1 AND id = ?2",
            params![acct.uid, &id.as_bytes()[..]],
            |r| {
                Ok(Stored {
                    version: r.get(0)?,
                    revision: r.get(1)?,
                    deleted: r.get(2)?,
                    ciphertext: r.get(3)?,
                    workspace: r
                        .get::<_, Option<Vec<u8>>>(4)?
                        .and_then(|b| Uuid::from_slice(&b).ok()),
                    seal: r.get(5)?,
                })
            },
        )
        .optional()?;
    if let Err(code) = filed_right(tx, acct, &item, stored.as_ref())? {
        return rejected(code);
    }
    match &stored {
        Some(s) if s.version != base => {
            return Ok(PushResult::Conflict {
                current: SyncItem {
                    id,
                    version: s.version as u64,
                    revision: s.revision as u64,
                    ciphertext: B64(s.ciphertext.clone()),
                    workspace: s.workspace,
                    seal: seal_from(s.seal),
                },
            });
        }
        None if base != 0 => return rejected(ErrorCode::NotFound),
        _ => {}
    }
    let (old_live, old_bytes) = match &stored {
        Some(s) => (u64::from(!s.deleted), s.ciphertext.len() as u64),
        None => (0, 0),
    };
    let new_live = u64::from(!item.deleted);
    let live_items = acct.live_items - old_live + new_live;
    let total_bytes = acct.total_bytes - old_bytes + size as u64;
    let adds_live = new_live > old_live;
    let grows = size as u64 > old_bytes;
    // `deleted` is the client's claim, so the exemption is bounded: only for
    // an item the server holds, and only up to a deletion marker's size.
    let small_delete = item.deleted && stored.is_some() && size <= MAX_DELETE_MARKER_BYTES;
    let over = (adds_live && live_items > acct.quota.max_items)
        || (grows && total_bytes > acct.quota.max_bytes);
    if over && !small_delete {
        return rejected(ErrorCode::QuotaExceeded);
    }
    acct.revision += 1;
    tx.execute(
        "INSERT INTO items (user_id, id, version, revision, deleted, ciphertext, updated,
                            workspace, seal)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (user_id, id) DO UPDATE SET version = excluded.version,
             revision = excluded.revision, deleted = excluded.deleted,
             ciphertext = excluded.ciphertext, updated = excluded.updated,
             workspace = excluded.workspace, seal = excluded.seal",
        params![
            acct.uid,
            &id.as_bytes()[..],
            version,
            acct.revision,
            item.deleted,
            item.ciphertext.0,
            now(),
            item.workspace.as_ref().map(|w| &w.as_bytes()[..]),
            match (item.seal, item.workspace) {
                (Seal::Workspace, _) => SEAL_WORKSPACE,
                (Seal::Account, Some(_)) => SEAL_ACCOUNT,
                (Seal::Account, None) => SEAL_BEFORE,
            }
        ],
    )?;
    acct.live_items = live_items;
    acct.total_bytes = total_bytes;
    Ok(PushResult::Accepted {
        id,
        revision: acct.revision as u64,
    })
}

pub(crate) fn uuid_from(b: Vec<u8>) -> Result<Uuid, AppError> {
    Uuid::from_slice(&b).map_err(|_| AppError::internal("stored item id is not a UUID"))
}
