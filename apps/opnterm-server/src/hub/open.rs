// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reading a moved workspace: its items opened with its key and put
//! together as the apps do, so a host's address, login and jump hosts are
//! worked out by the same code. What is read stays in memory, is never
//! logged, and is dropped when the account's items change.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use opnterm_core::hub_target::{TargetUse, target_for};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::model::Host;
use opnterm_core::repo::workspace_info_id;
use opnterm_proto::ErrorCode;
use opnterm_proto::hub::NOT_MOVED;
use opnterm_proto::server_sessions::Target;
use opnterm_sync::envelope::{ItemKey, open_with};
use opnterm_sync::snapshot::{OpenedWorkspace, workspaces_from};
use opnterm_vault::WorkspaceKey;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::api::State;
use crate::api::sync::SEAL_WORKSPACE;
use crate::error::AppError;

/// Whose a shared workspace is, where an own one has its account.
pub(crate) const SHARED: &str = "";

/// By account and workspace: the account's revision it was read at.
type Kept = HashMap<(String, Uuid), (i64, Arc<OpenedWorkspace>)>;

/// The workspaces the server has read, in memory only.
#[derive(Default)]
pub struct Opened {
    kept: Mutex<Kept>,
}

impl Opened {
    fn get(&self, slot: &(String, Uuid), revision: i64) -> Option<Arc<OpenedWorkspace>> {
        let mut kept = self.kept.lock().expect("opened workspaces lock");
        match kept.get(slot) {
            Some((at, w)) if *at == revision => return Some(w.clone()),
            Some(_) => kept.remove(slot),
            None => None,
        };
        None
    }

    fn put(&self, slot: (String, Uuid), revision: i64, w: Arc<OpenedWorkspace>) {
        self.kept
            .lock()
            .expect("opened workspaces lock")
            .insert(slot, (revision, w));
    }

    /// Forgets a deleted workspace.
    pub fn forget(&self, uid: &str, ws: Uuid) {
        self.kept
            .lock()
            .expect("opened workspaces lock")
            .remove(&(uid.to_owned(), ws));
    }
}

fn not_moved() -> AppError {
    AppError::Api(ErrorCode::NotMoved, NOT_MOVED)
}

/// The revision of what `ws` is stored with: its account's, or a shared
/// workspace's own.
fn revision_of(c: &Connection, whose: &str, ws: Uuid) -> Result<i64, AppError> {
    if whose == SHARED {
        // Deleted between two questions.
        return c
            .query_row(
                "SELECT revision FROM shared_workspaces WHERE id = ?1",
                [&ws.as_bytes()[..]],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(AppError::code(ErrorCode::NotFound));
    }
    Ok(c.query_row(
        "SELECT sync_revision FROM users WHERE id = ?1",
        [whose],
        |r| r.get(0),
    )?)
}

/// One sealed item: its id, version and ciphertext.
struct Sealed {
    id: Uuid,
    version: u64,
    ciphertext: Vec<u8>,
}

/// `uid`'s workspace `ws`, readable. `NotMoved` when the server has no key
/// for it (or has not all of it yet), `NotFound` when it was deleted.
pub(crate) async fn workspace(
    state: &State,
    uid: &str,
    ws: Uuid,
) -> Result<Arc<OpenedWorkspace>, AppError> {
    // Asked each time: without the key, what was read before is closed too.
    let (key, whose) = state.hub_keys.get(state, uid, ws).await?;
    opened(state, key, whose, ws).await
}

/// The name of the shared workspace `ws`, if the server can read it.
pub(crate) async fn shared_name(state: &State, ws: Uuid) -> Option<String> {
    let key = state.hub_keys.shared(state, ws).await.ok()?;
    let w = opened(state, key, SHARED.to_owned(), ws).await.ok()?;
    Some(w.workspace.name.clone())
}

async fn opened(
    state: &State,
    key: Arc<WorkspaceKey>,
    whose: String,
    ws: Uuid,
) -> Result<Arc<OpenedWorkspace>, AppError> {
    let slot = (whose.clone(), ws);
    let id = whose.clone();
    let revision = state.db.call(move |c| revision_of(c, &id, ws)).await?;
    if let Some(w) = state.hub_opened.get(&slot, revision) {
        return Ok(w);
    }
    let (revision, items) = state
        .db
        .call(move |c| match whose.as_str() {
            SHARED => shared_items(c, ws),
            uid => sealed_items(c, uid, ws),
        })
        .await?;
    let url = state.public_url.clone();
    // Opening a large workspace takes a while; not on the async threads.
    let opened = tokio::task::spawn_blocking(move || open_items(&key, ws, items, &url))
        .await
        .map_err(AppError::internal)?
        .ok_or_else(|| AppError::code(ErrorCode::NotFound))?;
    let opened = Arc::new(opened);
    state.hub_opened.put(slot, revision, opened.clone());
    Ok(opened)
}

/// The items of `ws` sealed with its key, and the account's revision they
/// are from. A deleted workspace has only its marker, which the account's
/// key seals: just that it is there counts.
fn sealed_items(c: &mut Connection, uid: &str, ws: Uuid) -> Result<(i64, Vec<Sealed>), AppError> {
    let tx = c.transaction()?;
    let revision = revision_of(&tx, uid, ws)?;
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM workspaces WHERE user_id = ?1 AND id = ?2",
            params![uid, &ws.as_bytes()[..]],
            |r| r.get(0),
        )
        .optional()?;
    if state.as_deref() != Some("moved") {
        return Err(not_moved());
    }
    let info = workspace_info_id(WorkspaceId(ws));
    let deleted: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM items WHERE user_id = ?1 AND id = ?2 AND deleted = 1)",
        params![uid, &info.as_bytes()[..]],
        |r| r.get(0),
    )?;
    if deleted {
        return Err(AppError::code(ErrorCode::NotFound));
    }
    let mut q = tx.prepare(
        "SELECT id, version, ciphertext FROM items
         WHERE user_id = ?1 AND workspace = ?2 AND seal = ?3 AND deleted = 0",
    )?;
    let rows = q
        .query_map(params![uid, &ws.as_bytes()[..], SEAL_WORKSPACE], sealed_row)?
        .map(|row| row?)
        .collect::<Result<Vec<_>, AppError>>()?;
    Ok((revision, rows))
}

/// The items of the shared workspace `ws`, and its revision they are from.
fn shared_items(c: &mut Connection, ws: Uuid) -> Result<(i64, Vec<Sealed>), AppError> {
    let tx = c.transaction()?;
    let revision = revision_of(&tx, SHARED, ws)?;
    let mut q = tx.prepare(
        "SELECT id, version, ciphertext FROM shared_items WHERE workspace = ?1 AND deleted = 0",
    )?;
    let rows = q
        .query_map([&ws.as_bytes()[..]], sealed_row)?
        .map(|row| row?)
        .collect::<Result<Vec<_>, AppError>>()?;
    Ok((revision, rows))
}

/// `id, version, ciphertext` of an item.
fn sealed_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Result<Sealed, AppError>> {
    let (id, version, ciphertext) = (
        r.get::<_, Vec<u8>>(0)?,
        r.get::<_, i64>(1)?,
        r.get::<_, Vec<u8>>(2)?,
    );
    Ok(Uuid::from_slice(&id)
        .map(|id| Sealed {
            id,
            version: version as u64,
            ciphertext,
        })
        .map_err(AppError::internal))
}

/// Opens and puts together what belongs to `ws`. An item that does not
/// open, or says inside that it is another workspace's, is left out.
fn open_items(
    key: &WorkspaceKey,
    ws: Uuid,
    items: Vec<Sealed>,
    url: &str,
) -> Option<OpenedWorkspace> {
    let all = items.len();
    let envs: Vec<_> = items
        .into_iter()
        .filter_map(|i| open_with(ItemKey::Workspace(ws, key), i.id, i.version, &i.ciphertext).ok())
        .collect();
    let closed = all - envs.len();
    let (mut found, unreadable) = workspaces_from(envs, url);
    if closed + unreadable > 0 {
        tracing::warn!("workspace {ws}: {} items left out", closed + unreadable);
    }
    found.pop()
}

/// Refused with [`NOT_MOVED`] until every workspace of `uid` moved.
pub(crate) async fn require_moved(state: &State, uid: &str) -> Result<(), AppError> {
    let id = uid.to_owned();
    let moved: bool = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT hub_moved IS NOT NULL FROM users WHERE id = ?1",
                [&id],
                |r| r.get(0),
            )?)
        })
        .await?;
    if moved { Ok(()) } else { Err(not_moved()) }
}

/// Every workspace of the moved account `uid`, and every shared one it is
/// in, the server can read. Refused
/// like [`require_moved`] when there are some and it can read none (it lost
/// its sessions key: the next unlock hands the keys over again).
pub(crate) async fn workspaces(
    state: &State,
    uid: &str,
) -> Result<Vec<Arc<OpenedWorkspace>>, AppError> {
    require_moved(state, uid).await?;
    let mut out = Vec::new();
    let mut closed = None;
    for ws in reachable(state, uid).await? {
        match workspace(state, uid, ws).await {
            Ok(w) => out.push(w),
            Err(AppError::Api(ErrorCode::NotFound, _)) => {}
            Err(e @ AppError::Api(ErrorCode::NotMoved, _)) => closed = Some(e),
            Err(e) => return Err(e),
        }
    }
    match closed {
        Some(e) if out.is_empty() => Err(e),
        _ => Ok(out),
    }
}

/// Whether the record `id` was deleted (or its whole workspace was), as
/// opposed to one the server only can't read.
pub(crate) async fn deleted(state: &State, uid: &str, id: Uuid) -> Result<bool, AppError> {
    let uid = uid.to_owned();
    state
        .db
        .call(move |c| {
            let there: Option<bool> = c
                .query_row(
                    "SELECT MIN(deleted) FROM (
                         SELECT deleted FROM items WHERE user_id = ?1 AND id = ?2
                         UNION ALL
                         SELECT i.deleted FROM shared_items i
                         JOIN workspace_members m ON m.workspace = i.workspace
                         WHERE m.user_id = ?1 AND i.id = ?2)",
                    params![uid, &id.as_bytes()[..]],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            Ok(there.unwrap_or(true))
        })
        .await
}

/// The host `host` of a moved workspace of `uid`, and that workspace.
pub(crate) async fn host(
    state: &State,
    uid: &str,
    host: Uuid,
) -> Result<(Arc<OpenedWorkspace>, Host), AppError> {
    require_moved(state, uid).await?;
    // A workspace the server can't open may be the one it is in.
    let mut missing = AppError::Api(
        ErrorCode::NotFound,
        "the server does not have this host yet: it comes with the next sync",
    );
    for ws in reachable(state, uid).await? {
        let w = match workspace(state, uid, ws).await {
            Ok(w) => w,
            Err(AppError::Api(ErrorCode::NotFound, _)) => continue,
            Err(e @ AppError::Api(ErrorCode::NotMoved, _)) => {
                missing = e;
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Some(h) = w.snap.hosts.iter().find(|h| h.id == HostId(host)) {
            let h = h.clone();
            return Ok((w, h));
        }
    }
    Err(missing)
}

/// What the server connects to for `host`, and the workspace it is in; or
/// why it can't.
pub(crate) async fn target(
    state: &State,
    uid: &str,
    host: Uuid,
    use_: TargetUse,
) -> Result<(Target, Uuid), AppError> {
    let (w, h) = self::host(state, uid, host).await?;
    target_for(&h, &w.snap, &w.workspace, use_)
        .map(|t| (t, w.workspace.id.0))
        .map_err(|why| AppError::Told(ErrorCode::Forbidden, why))
}

/// The accounts whose every workspace moved.
pub(crate) async fn moved_accounts(state: &State) -> Result<Vec<String>, AppError> {
    state
        .db
        .call(|c| {
            let mut q =
                c.prepare("SELECT id FROM users WHERE hub_moved IS NOT NULL ORDER BY created, id")?;
            let ids = q.query_map([], |r| r.get(0))?;
            Ok(ids.collect::<Result<_, _>>()?)
        })
        .await
}

/// `uid`'s own workspaces that moved, then the shared ones `uid` is in.
async fn reachable(state: &State, uid: &str) -> Result<Vec<Uuid>, AppError> {
    let mut all = moved_workspaces(state, uid).await?;
    let uid = uid.to_owned();
    all.extend(state.db.call(move |c| crate::shared::of(c, &uid)).await?);
    Ok(all)
}

/// `uid`'s own workspaces that moved.
async fn moved_workspaces(state: &State, uid: &str) -> Result<Vec<Uuid>, AppError> {
    let uid = uid.to_owned();
    state
        .db
        .call(move |c| {
            let mut q = c.prepare(
                "SELECT id FROM workspaces WHERE user_id = ?1 AND state = 'moved'
                 ORDER BY created, id",
            )?;
            let ids = q.query_map([&uid], |r| r.get::<_, Vec<u8>>(0))?;
            ids.map(|id| Uuid::from_slice(&id?).map_err(AppError::internal))
                .collect()
        })
        .await
}
