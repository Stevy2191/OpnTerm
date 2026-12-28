// SPDX-License-Identifier: AGPL-3.0-or-later
//! One host shared with someone (#131). A share says only that this person
//! may use this host of this workspace: the server looks the host up each
//! time, connects to it by itself, and never sends its login, notes, folder
//! or jump hosts.
//!
//! What the person's apps see is a shared workspace of their own, "Shared
//! with me", with the role User: they sync it like any other. The server
//! makes it and is the only one to change it ([`refresh`]). It holds each
//! host's name and address, under the id of the share.

use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_core::about::HostAbout;
use opnterm_core::hub_target::{TargetUse, effective, target_for};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::inherit::monitor_scope;
use opnterm_core::model::{Host, HostSettings, Inheritable, Protocol};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{WorkspaceInfo, workspace_info_id};
use opnterm_core::store::{RECORD_FORMAT, RecordKind};
use opnterm_proto::sharing::{
    GUEST_WORKSPACE, GoneWhy, HostShare, HostShareList, HostShareRequest, Invitation,
    MAX_HOST_SHARES, MAX_INVITES, Role, guest_workspace,
};
use opnterm_proto::{Empty, ErrorCode, PushItem};
use opnterm_sync::envelope::{Envelope, ItemKey, seal_with};
use opnterm_sync::snapshot::OpenedWorkspace;
use opnterm_vault::WorkspaceKey;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

use super::members::{account, blob_id, login_name, tell};
use super::{log, name_of, parse_id, put_out, role_of};
use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::hub::open;
use crate::limit::{self, Key};
use crate::sessions::connect::Failure;
use crate::sessions::whose::{self, Whose};
use crate::{notify, now};

/// Said to the person a host is shared with, for whatever the reason is that
/// it can't be reached: the reason may be about what they can't see.
pub(crate) const CLOSED: &str =
    "The server can\u{2019}t connect to this host right now. Ask who shared it with you.";
/// The same after the server tried, following "could not connect: ".
const NO_ANSWER: &str = "it can\u{2019}t be reached right now. Ask who shared it with you.";
const NEW_KEY: &str = "its key isn\u{2019}t trusted. Who shared it with you has to connect to it \
                       and check the key.";

/// An error on the way to a shared host, as the person may read it.
pub(crate) fn closed(e: AppError) -> AppError {
    match e {
        AppError::Api(..) | AppError::Told(..) => AppError::Api(ErrorCode::Forbidden, CLOSED),
        e => e,
    }
}

/// A failed connection to a shared host, as the person may read it.
pub(crate) fn failure(f: Failure) -> Failure {
    match f {
        Failure::HostKeyUnknown { .. } | Failure::HostKeyChanged { .. } => {
            Failure::Failed(NEW_KEY.into())
        }
        // Still not to be tried again by itself.
        Failure::Refused(_) => Failure::Refused(NO_ANSWER.into()),
        Failure::SignIn(_) | Failure::Failed(_) => Failure::Failed(NO_ANSWER.into()),
    }
}

// ----- what is shared with someone -----

/// The guest workspace of `uid`.
pub(crate) fn workspace_of(c: &Connection, uid: &str) -> Result<Option<Uuid>, AppError> {
    let id: Option<Vec<u8>> = c
        .query_row(
            "SELECT id FROM shared_workspaces WHERE guest = ?1",
            [uid],
            |r| r.get(0),
        )
        .optional()?;
    id.map(blob_id).transpose()
}

/// A share's id, whose host it is, and the host.
type Row = (Uuid, Whose, Uuid);

fn rows(
    c: &Connection,
    uid: &str,
    accepted: bool,
    since: i64,
) -> Result<Vec<(Row, String, i64)>, AppError> {
    let mut q = c.prepare(
        "SELECT id, user_id, workspace, host, by_user, at FROM host_shares
         WHERE to_user = ?1 AND accepted = ?2 AND at > ?3 ORDER BY at, id",
    )?;
    type Kept = (Vec<u8>, Option<Whose>, Vec<u8>, String, i64);
    let found: Vec<Kept> = q
        .query_map(params![uid, accepted, since], |r| {
            Ok((
                r.get(0)?,
                Whose::from_row(r, 1)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for (id, whose, host, by, at) in found {
        if let Some(whose) = whose {
            out.push(((blob_id(id)?, whose, blob_id(host)?), by, at));
        }
    }
    Ok(out)
}

/// The hosts shared with `uid`.
pub(crate) async fn accepted(state: &State, uid: &str) -> Result<Vec<Row>, AppError> {
    let uid = uid.to_owned();
    let all = state.db.call(move |c| rows(c, &uid, true, 0)).await?;
    Ok(all.into_iter().map(|(row, ..)| row).collect())
}

/// Whose host the share `id` lets `uid` use, and which one. `None`: it is no
/// share of theirs.
pub(crate) async fn original(
    state: &State,
    uid: &str,
    id: Uuid,
) -> Result<Option<(Whose, Uuid)>, AppError> {
    let uid = uid.to_owned();
    let found: Option<(Option<Whose>, Vec<u8>)> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT user_id, workspace, host FROM host_shares
                 WHERE id = ?1 AND to_user = ?2 AND accepted = 1",
                params![&id.as_bytes()[..], uid],
                |r| Ok((Whose::from_row(r, 0)?, r.get(2)?)),
            )
            .optional()?)
        })
        .await?;
    match found {
        Some((Some(whose), host)) => Ok(Some((whose, blob_id(host)?))),
        _ => Ok(None),
    }
}

/// The hosts `uid` is asked to use, asked after `since`.
pub(crate) async fn invitations(
    state: &State,
    uid: &str,
    since: i64,
) -> Result<Vec<Invitation>, AppError> {
    let uid = uid.to_owned();
    let all = state
        .db
        .call(move |c| {
            rows(c, &uid, false, since)?
                .into_iter()
                .map(|(row, by, at)| Ok((row, name_of(c, &by).unwrap_or_default(), at)))
                .collect::<Result<Vec<_>, AppError>>()
        })
        .await?;
    let mut out = Vec::new();
    for ((id, whose, host), from, at) in all {
        let name = match open::host_of(state, &whose, host).await {
            Ok((_, h)) => Some(h.name),
            Err(_) if open::deleted(state, &whose, host).await? => continue,
            Err(_) => None,
        };
        out.push(Invitation {
            id,
            workspace: id,
            name,
            role: Role::User,
            from,
            at,
            one_host: true,
        });
    }
    Ok(out)
}

/// Takes the invitation `id` to one host. Returns the workspace it is in
/// from now on; `None`: `id` is no such invitation.
pub(crate) async fn accept(state: &State, uid: &str, id: Uuid) -> Result<Option<Uuid>, AppError> {
    let whom = uid.to_owned();
    let taken = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let by: Option<String> = tx
                .query_row(
                    "UPDATE host_shares SET accepted = 1
                     WHERE id = ?1 AND to_user = ?2 AND accepted = 0 RETURNING by_user",
                    params![&id.as_bytes()[..], whom],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(by) = by else { return Ok(false) };
            // Asked by their other name too: once is enough.
            tx.execute(
                "DELETE FROM host_shares WHERE to_user = ?2 AND id != ?1 AND host =
                     (SELECT host FROM host_shares WHERE id = ?1)",
                params![&id.as_bytes()[..], whom],
            )?;
            if rows(&tx, &whom, true, 0)?.len() > MAX_HOST_SHARES {
                return Err(AppError::bad_request("too many hosts are shared with you"));
            }
            if let Ok(name) = name_of(&tx, &whom) {
                tell(&tx, &by, &format!("{name} accepted a host you shared"))?;
            }
            tx.commit()?;
            Ok(true)
        })
        .await?;
    if !taken {
        return Ok(None);
    }
    notify::wake(state);
    refresh(state, uid).await?;
    let uid = uid.to_owned();
    let ws = state.db.call(move |c| workspace_of(c, &uid)).await?;
    // Its host was deleted meanwhile.
    ws.map(Some).ok_or(AppError::code(ErrorCode::NotFound))
}

/// Declines the invitation `id` to one host. `false`: it is no such one.
pub(crate) fn decline(c: &Connection, uid: &str, id: Uuid) -> Result<bool, AppError> {
    let n = c.execute(
        "DELETE FROM host_shares WHERE id = ?1 AND to_user = ?2 AND accepted = 0",
        params![&id.as_bytes()[..], uid],
    )?;
    Ok(n > 0)
}

// ----- the guest workspace -----

/// The host as the other person has it: its name and address, how it looks
/// in a terminal, and whether it is monitored.
fn shown(h: &Host, w: &OpenedWorkspace, id: Uuid, ws: Uuid, order_key: OrderKey) -> Host {
    let scope = monitor_scope(h, &w.snap.folders, &w.workspace.defaults);
    // What the apps offer on it. They can't turn Services and Docker on
    // themselves, so these are on unless the original has them off.
    let mut features = h.settings.about.features.clone();
    if h.protocol == Protocol::Ssh {
        features.services = features.services.or(Some(true));
        features.docker = features.docker.or(Some(true));
    }
    Host {
        id: HostId(id),
        workspace: WorkspaceId(ws),
        folder: None,
        name: h.name.clone(),
        protocol: h.protocol,
        address: h.address.clone(),
        port: h.port,
        order_key,
        settings: HostSettings {
            // Its port goes with it.
            winrm: h.settings.winrm,
            device_profile: Inheritable::Value(
                effective(h, &w.snap, &w.workspace).device_profile.value,
            ),
            metrics: Inheritable::Value(scope.metrics),
            about: HostAbout {
                features,
                ..HostAbout::default()
            },
            ..HostSettings::default()
        },
    }
}

/// Brings `uid`'s guest workspace up to date with the hosts as they are now:
/// a deleted one is no longer shared, and sessions on what is not end.
pub(crate) async fn refresh(state: &State, uid: &str) -> Result<(), AppError> {
    let id = uid.to_owned();
    let any = state
        .db
        .call(move |c| Ok(workspace_of(c, &id)?.is_some() || !rows(c, &id, true, 0)?.is_empty()))
        .await?;
    if !any {
        return Ok(());
    }
    let _one = state.guests.lock().await;
    let mut there = Vec::new();
    // Not readable now (the server lost a key): it stays as it was.
    let mut kept = Vec::new();
    let mut gone = Vec::new();
    for (id, whose, host) in accepted(state, uid).await? {
        match open::host_of(state, &whose, host).await {
            Ok((w, h)) => there.push((id, w, h)),
            Err(AppError::Internal(e)) => return Err(AppError::Internal(e)),
            Err(_) if open::deleted(state, &whose, host).await? => gone.push(id),
            Err(_) => kept.push(id),
        }
    }
    let still: Vec<Uuid> = there.iter().map(|t| t.0).chain(kept).collect();
    state
        .live
        .end_guest(uid, &still, "the host is no longer shared with you");
    if still.is_empty() {
        return drop_workspace(state, uid, gone).await;
    }
    let (ws, now_there) = match kept_workspace(state, uid).await? {
        Some(w) => (w.workspace.id.0, w.snap.hosts.clone()),
        None => (make_workspace(state, uid).await?, Vec::new()),
    };
    let mut last = now_there.iter().map(|h| h.order_key.clone()).max();
    let mut put = Vec::new();
    for (id, w, h) in &there {
        let old = now_there.iter().find(|o| o.id.0 == *id);
        let order_key = match old {
            Some(o) => o.order_key.clone(),
            None => {
                let key = OrderKey::between(last.as_ref(), None);
                last = Some(key.clone());
                key
            }
        };
        let new = shown(h, w, *id, ws, order_key);
        if old != Some(&new) {
            put.push((*id, Some(new)));
        }
    }
    for o in &now_there {
        if !still.contains(&o.id.0) {
            put.push((o.id.0, None));
        }
    }
    if put.is_empty() && gone.is_empty() {
        return Ok(());
    }
    let key = state.hub_keys.shared(state, ws).await?;
    let uid = uid.to_owned();
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            forget(&tx, &gone)?;
            for (id, host) in &put {
                store(&tx, &key, (ws, &uid), *id, RecordKind::Host, host.as_ref())?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
}

fn forget(tx: &Transaction<'_>, gone: &[Uuid]) -> Result<(), AppError> {
    for id in gone {
        tx.execute(
            "DELETE FROM host_shares WHERE id = ?1",
            [&id.as_bytes()[..]],
        )?;
    }
    Ok(())
}

/// The guest workspace as it is; `None`: there is none the server can open.
async fn kept_workspace(
    state: &State,
    uid: &str,
) -> Result<Option<std::sync::Arc<OpenedWorkspace>>, AppError> {
    let id = uid.to_owned();
    let Some(ws) = state.db.call(move |c| workspace_of(c, &id)).await? else {
        return Ok(None);
    };
    match open::shared(state, ws).await {
        Ok(w) => Ok(Some(w)),
        Err(AppError::Api(..)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Makes a new guest workspace for `uid`. One whose key the server lost goes:
/// nobody could hand that key over again.
async fn make_workspace(state: &State, uid: &str) -> Result<Uuid, AppError> {
    let ws = guest_workspace(Uuid::new_v4());
    let key = WorkspaceKey::generate();
    let me = Uuid::parse_str(uid).map_err(AppError::internal)?;
    let sealed = state
        .sessions_key
        .seal_workspace_key(me, ws, &key)
        .map_err(AppError::internal)?;
    let sealed = serde_json::to_string(&sealed).map_err(AppError::internal)?;
    let sealed_to = state.sessions_key.fingerprint.clone();
    let uid = uid.to_owned();
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            remove_workspace(&tx, &uid)?;
            tx.execute(
                "INSERT INTO shared_workspaces (id, revision, key_fp, sealed, sealed_to, created,
                                                guest)
                 VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &ws.as_bytes()[..],
                    key.fingerprint(),
                    sealed,
                    sealed_to,
                    now(),
                    uid
                ],
            )?;
            tx.execute(
                "INSERT INTO workspace_members (workspace, user_id, role, joined, muted)
                 VALUES (?1, ?2, ?3, ?4, 1)",
                params![&ws.as_bytes()[..], uid, Role::User.as_str(), now()],
            )?;
            let info = WorkspaceInfo {
                name: GUEST_WORKSPACE.into(),
            };
            let id = workspace_info_id(WorkspaceId(ws));
            store(
                &tx,
                &key,
                (ws, &uid),
                id,
                RecordKind::WorkspaceInfo,
                Some(&info),
            )?;
            tx.commit()?;
            Ok(ws)
        })
        .await
}

fn remove_workspace(tx: &Transaction<'_>, uid: &str) -> Result<Option<Uuid>, AppError> {
    let Some(ws) = workspace_of(tx, uid)? else {
        return Ok(None);
    };
    put_out(tx, uid, ws, GoneWhy::Removed)?;
    tx.execute(
        "DELETE FROM shared_workspaces WHERE id = ?1",
        [&ws.as_bytes()[..]],
    )?;
    Ok(Some(ws))
}

async fn drop_workspace(state: &State, uid: &str, gone: Vec<Uuid>) -> Result<(), AppError> {
    let uid = uid.to_owned();
    let was = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            forget(&tx, &gone)?;
            let was = remove_workspace(&tx, &uid)?;
            tx.commit()?;
            Ok(was)
        })
        .await?;
    if let Some(ws) = was {
        state.hub_keys.forget_shared(ws);
        state.hub_opened.forget(open::SHARED, ws);
    }
    Ok(())
}

/// Stores one record of a guest workspace, sealed with its key as an app
/// would; `None` deletes it.
fn store<T: Serialize>(
    tx: &Transaction<'_>,
    key: &WorkspaceKey,
    (ws, uid): (Uuid, &str),
    id: Uuid,
    kind: RecordKind,
    what: Option<&T>,
) -> Result<(), AppError> {
    let (blob, item) = (&ws.as_bytes()[..], &id.as_bytes()[..]);
    let version: i64 = tx
        .query_row(
            "SELECT version FROM shared_items WHERE workspace = ?1 AND id = ?2",
            params![blob, item],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0)
        + 1;
    let env = Envelope {
        workspace: ws,
        kind: kind.as_str().into(),
        format: RECORD_FORMAT,
        deleted: what.is_none(),
        updated_at_ms: now() * 1000,
        payload: what
            .map(serde_json::to_value)
            .transpose()
            .map_err(AppError::internal)?,
    };
    let sealed = seal_with(ItemKey::Workspace(ws, key), id, version as u64, &env);
    let revision: i64 = tx.query_row(
        "UPDATE shared_workspaces SET revision = revision + 1 WHERE id = ?1 RETURNING revision",
        [blob],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO shared_items (workspace, id, version, revision, deleted,
                                              ciphertext, updated, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            blob,
            item,
            version,
            revision,
            what.is_none(),
            sealed,
            now(),
            uid
        ],
    )?;
    Ok(())
}

// ----- when an original changes -----

/// Who uses single hosts of `whose`.
pub(crate) fn of(c: &Connection, whose: &Whose) -> Result<Vec<String>, AppError> {
    let (uid, ws) = whose.columns();
    let mut q = c.prepare(
        "SELECT DISTINCT to_user FROM host_shares
         WHERE (user_id = ?1 OR workspace = ?2) AND to_user IS NOT NULL",
    )?;
    let ids = q.query_map(params![uid, ws], |r| r.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// [`refresh`] for each of `people`. What fails is made up for when their
/// apps ask next.
pub(crate) async fn refresh_all(state: &State, people: Vec<String>) {
    for uid in people {
        if let Err(e) = refresh(state, &uid).await {
            tracing::warn!("hosts shared with {uid}: {e:?}");
        }
    }
}

/// The ids a push deletes.
pub(crate) fn deleted_in(items: &[PushItem]) -> Vec<Uuid> {
    items.iter().filter(|i| i.deleted).map(|i| i.id).collect()
}

/// After a push deleted `ids`: ends the shares of the hosts among them.
pub(crate) async fn after_delete(state: &State, ids: Vec<Uuid>) {
    if ids.is_empty() {
        return;
    }
    let people = state
        .db
        .call(move |c| {
            let mut q = c.prepare(
                "SELECT to_user FROM host_shares WHERE host = ?1 AND to_user IS NOT NULL",
            )?;
            let mut out = Vec::new();
            for id in ids {
                let found = q.query_map([&id.as_bytes()[..]], |r| r.get::<_, String>(0))?;
                out.extend(found.collect::<Result<Vec<_>, _>>()?);
            }
            out.sort();
            out.dedup();
            Ok(out)
        })
        .await;
    match people {
        Ok(p) => refresh_all(state, p).await,
        Err(e) => tracing::warn!("shared hosts were deleted: {e:?}"),
    }
}

// ----- sharing one -----

/// The caller's host `id`, if the caller may share it.
async fn mine(
    state: &State,
    user: &AuthUser,
    id: &str,
) -> Result<(Whose, std::sync::Arc<OpenedWorkspace>, Host), AppError> {
    let (whose, w, h) = whose::of_host(state, &user.uid, parse_id(id)?).await?;
    let (of, uid) = (whose.clone(), user.uid.clone());
    state
        .db
        .call(move |c| of.need(c, &uid, Role::Owner))
        .await?;
    Ok((whose, w, h))
}

/// `GET /v1/hosts/{id}/shares` (Owners).
pub async fn list(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<HostShareList>, AppError> {
    let (whose, _, h) = mine(&state, &user, &id).await?;
    let shares = state.db.call(move |c| shares_of(c, &whose, h.id.0)).await?;
    Ok(Json(HostShareList { shares }))
}

fn shares_of(c: &Connection, whose: &Whose, host: Uuid) -> Result<Vec<HostShare>, AppError> {
    let (uid, ws) = whose.columns();
    let mut q = c.prepare(
        "SELECT id, name, accepted, at FROM host_shares
         WHERE (user_id = ?1 OR workspace = ?2) AND host = ?3 AND (accepted = 1 OR at > ?4)
         ORDER BY name",
    )?;
    let found: Vec<(Vec<u8>, String, bool, i64)> = q
        .query_map(
            params![
                uid,
                ws,
                &host.as_bytes()[..],
                super::members::oldest_invite()
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?
        .collect::<Result<_, _>>()?;
    found
        .into_iter()
        .map(|(id, name, accepted, at)| {
            Ok(HostShare {
                id: blob_id(id)?,
                name,
                accepted,
                at,
            })
        })
        .collect()
}

/// `POST /v1/hosts/{id}/shares` (Owners): lets someone use this host. The
/// same answer whether or not there is such an account.
pub async fn share(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<HostShareRequest>,
) -> Result<Json<Empty>, AppError> {
    let (column, name) = login_name(&req.name)?;
    let (whose, w, h) = mine(&state, &user, &id).await?;
    // Only the server connects for them.
    target_for(&h, &w.snap, &w.workspace, TargetUse::Unattended)
        .map_err(|why| AppError::Told(ErrorCode::BadRequest, why))?;
    let host = h.id.0;
    state
        .db
        .call(move |c| {
            // Kept also when the invitation is refused below.
            limit::reserve(c, &[Key::Invite(user.uid.clone())], now())?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            whose.need(&tx, &user.uid, Role::Owner)?;
            let to = account(&tx, column, &name)?;
            if let Some(to) = &to {
                let has = match &whose {
                    Whose::Account(own) => own == to,
                    Whose::Shared(ws) => role_of(&tx, to, *ws)?.is_some(),
                };
                if has {
                    return Err(AppError::bad_request("they have this host already"));
                }
            }
            let (own, ws) = whose.columns();
            let blob = &host.as_bytes()[..];
            tx.execute(
                "DELETE FROM host_shares WHERE accepted = 0 AND at <= ?1",
                [super::members::oldest_invite()],
            )?;
            if shares_of(&tx, &whose, host)?.len() >= MAX_INVITES {
                return Err(AppError::bad_request(
                    "this host is shared with too many people",
                ));
            }
            // By their other name too, once they accepted: that is no secret
            // any more.
            let twice: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM host_shares WHERE host = ?1
                                AND (user_id = ?2 OR workspace = ?3)
                                AND (name = ?4 OR (to_user = ?5 AND accepted = 1)))",
                params![blob, own, ws, name, to],
                |r| r.get(0),
            )?;
            if twice {
                return Err(AppError::bad_request(
                    "this host is shared with them already",
                ));
            }
            tx.execute(
                "INSERT INTO host_shares (id, user_id, workspace, host, name, to_user, by_user,
                                          at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    &Uuid::new_v4().as_bytes()[..],
                    own,
                    ws,
                    blob,
                    name,
                    to,
                    user.uid,
                    now()
                ],
            )?;
            let by = name_of(&tx, &user.uid)?;
            if let Whose::Shared(ws) = &whose {
                log(&tx, *ws, &by, "shared one host", Some(&name))?;
            }
            if let Some(to) = to {
                tell(&tx, &to, &format!("{by} shares a host with you"))?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    notify::wake(&state);
    Ok(Json(Empty {}))
}

/// `DELETE /v1/host-shares/{id}`: an Owner ends a share or takes the
/// invitation back, or the person it is shared with no longer wants it.
pub async fn end(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = parse_id(&id)?;
    let to = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let blob = &id.as_bytes()[..];
            type Kept = (Option<Whose>, Option<String>, String, bool);
            let found: Option<Kept> = tx
                .query_row(
                    "SELECT user_id, workspace, to_user, name, accepted FROM host_shares
                     WHERE id = ?1",
                    [blob],
                    |r| Ok((Whose::from_row(r, 0)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((Some(whose), to, name, accepted)) = found else {
                return Err(AppError::code(ErrorCode::NotFound));
            };
            let by = name_of(&tx, &user.uid)?;
            let theirs = to.as_deref() == Some(user.uid.as_str());
            if !theirs {
                whose.need(&tx, &user.uid, Role::Owner)?;
            }
            tx.execute("DELETE FROM host_shares WHERE id = ?1", [blob])?;
            if let Whose::Shared(ws) = &whose {
                log(&tx, *ws, &by, "one host no longer shared", Some(&name))?;
            }
            if let Some(to) = &to
                && accepted
                && !theirs
            {
                tell(&tx, to, &format!("{by} no longer shares a host with you"))?;
            }
            tx.commit()?;
            Ok(to)
        })
        .await?;
    refresh_all(&state, to.into_iter().collect()).await;
    notify::wake(&state);
    Ok(Json(Empty {}))
}
