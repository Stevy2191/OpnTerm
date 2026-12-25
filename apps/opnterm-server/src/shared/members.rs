// SPDX-License-Identifier: AGPL-3.0-or-later
//! Who is in a shared workspace: invitations, roles, leaving and being
//! removed, the key a member needs, and what an admin may do about one
//! nobody can manage any more.

use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::hub::{SealedWorkspaceKey, seal_workspace_key};
use opnterm_proto::notify::{Kind, link};
use opnterm_proto::sharing::{
    Gone, GoneWhy, INVITE_DAYS, Invitation, InviteRequest, KeyResponse, LAST_OWNER, LOG_PAGE,
    LogEntry, MAX_INVITES, MAX_MEMBERS, Member, MemberList, NameOwner, NoticesRequest, Orphan,
    OrphanList, Role, RoleRequest, SentInvite, SharedList, SharedRow, WorkspaceLog,
    is_guest_workspace,
};
use opnterm_proto::{Empty, ErrorCode, LoginName};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use super::{convert, guests, is_shared, log, name_of, need, parse_id, put_out, role_of};
use crate::api::{AdminUser, ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::hub::open;
use crate::limit::{self, Key};
use crate::notify::{self, About};
use crate::now;
use crate::sessions::whose::{self, Whose};

/// Invitations older than this are over.
pub(super) fn oldest_invite() -> i64 {
    now() - INVITE_DAYS * 24 * 60 * 60
}

fn uuid(s: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(s).map_err(AppError::internal)
}

pub(super) fn blob_id(b: Vec<u8>) -> Result<Uuid, AppError> {
    Uuid::from_slice(&b).map_err(AppError::internal)
}

fn role(s: &str) -> Result<Role, AppError> {
    Role::parse(s).ok_or_else(|| AppError::internal("an unknown role is stored"))
}

pub(super) fn tell(c: &Connection, uid: &str, title: &str) -> Result<(), AppError> {
    notify::add(c, uid, Kind::Sharing, title, &About::link(link::SHARED)).map(|_| ())
}

fn row(c: &Connection, ws: Uuid, role: Role, current: &str) -> Result<SharedRow, AppError> {
    let blob = &ws.as_bytes()[..];
    Ok(c.query_row(
        "SELECT key_fp, sealed_to, revision,
                (SELECT COUNT(*) FROM workspace_members WHERE workspace = ?1)
         FROM shared_workspaces WHERE id = ?1",
        [blob],
        |r| {
            Ok(SharedRow {
                id: ws,
                role,
                key_fp: r.get(0)?,
                server_can_open: r.get::<_, String>(1)? == current,
                revision: r.get::<_, i64>(2)? as u64,
                members: r.get(3)?,
            })
        },
    )?)
}

/// `GET /v1/shared`.
pub async fn list(S(state): S<State>, user: AuthUser) -> Result<Json<SharedList>, AppError> {
    // So the hosts shared with the caller are as their owners have them now.
    if let Err(e) = guests::refresh(&state, &user.uid).await {
        tracing::warn!("hosts shared with {}: {e:?}", user.uid);
    }
    let invited = guests::invitations(&state, &user.uid, oldest_invite()).await?;
    let current = state.sessions_key.fingerprint.clone();
    let mut res = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let revision: i64 = tx.query_row(
                "SELECT sync_revision FROM users WHERE id = ?1",
                [&user.uid],
                |r| r.get(0),
            )?;
            let mut out = SharedList {
                server_revision: revision as u64,
                ..SharedList::default()
            };
            let mut all = super::of(&tx, &user.uid)?;
            all.extend(guests::workspace_of(&tx, &user.uid)?);
            for ws in all {
                if let Some(role) = role_of(&tx, &user.uid, ws)? {
                    out.workspaces.push(row(&tx, ws, role, &current)?);
                }
            }
            let mut q = tx.prepare(
                "SELECT i.id, i.workspace, i.role, i.at, COALESCE(u.username, u.email)
                 FROM workspace_invites i JOIN users u ON u.id = i.invited_by
                 WHERE i.user_id = ?1 AND i.at > ?2 ORDER BY i.at DESC, i.id",
            )?;
            type Kept = (String, Vec<u8>, String, i64, String);
            let rows: Vec<Kept> = q
                .query_map(params![user.uid, oldest_invite()], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<Result<_, _>>()?;
            for (id, ws, as_, at, from) in rows {
                out.invitations.push(Invitation {
                    id: uuid(&id)?,
                    workspace: blob_id(ws)?,
                    name: None,
                    role: role(&as_)?,
                    from,
                    at,
                    one_host: false,
                });
            }
            let mut q = tx.prepare(
                "SELECT workspace, why FROM workspace_gone WHERE user_id = ?1 ORDER BY at",
            )?;
            let rows: Vec<(Vec<u8>, String)> = q
                .query_map([&user.uid], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            for (ws, why) in rows {
                out.gone.push(Gone {
                    workspace: blob_id(ws)?,
                    why: match why.as_str() {
                        "left" => GoneWhy::Left,
                        "deleted" => GoneWhy::Deleted,
                        _ => GoneWhy::Removed,
                    },
                });
            }
            Ok(out)
        })
        .await?;
    res.rolled_back = state.updates.rolled_back().await;
    for i in &mut res.invitations {
        i.name = open::shared_name(&state, i.workspace).await;
    }
    res.invitations.extend(invited);
    Ok(Json(res))
}

/// `GET /v1/workspaces/{id}/members`.
pub async fn members(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<MemberList>, AppError> {
    let ws = parse_id(&id)?;
    let res = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let role = need(&tx, &user.uid, ws, Role::User)?;
            Ok(MemberList {
                role,
                members: members_of(&tx, ws)?,
                invites: if role.can_manage() {
                    invites_of(&tx, ws)?
                } else {
                    Vec::new()
                },
                muted: tx.query_row(
                    "SELECT muted FROM workspace_members WHERE workspace = ?1 AND user_id = ?2",
                    params![&ws.as_bytes()[..], user.uid],
                    |r| r.get(0),
                )?,
            })
        })
        .await?;
    Ok(Json(res))
}

/// `PUT /v1/workspaces/{id}/notices`: the caller's own choice.
pub async fn set_notices(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<NoticesRequest>,
) -> Result<Json<Empty>, AppError> {
    let ws = parse_id(&id)?;
    state
        .db
        .call(move |c| {
            need(c, &user.uid, ws, Role::User)?;
            c.execute(
                "UPDATE workspace_members SET muted = ?3 WHERE workspace = ?1 AND user_id = ?2",
                params![&ws.as_bytes()[..], user.uid, !req.on],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// The column of `users` a typed user name or email is in, and the name as
/// it is stored there.
pub(super) fn login_name(typed: &str) -> Result<(&'static str, String), AppError> {
    match LoginName::parse(typed) {
        Some(LoginName::Email(e)) if e.len() <= 254 => Ok(("email", e)),
        Some(LoginName::Username(u)) => Ok(("username", u)),
        _ => Err(AppError::bad_request("type a user name or an email")),
    }
}

/// The account a [`login_name`] is of.
pub(super) fn account(
    c: &Connection,
    column: &'static str,
    name: &str,
) -> Result<Option<String>, AppError> {
    let sql = format!("SELECT id FROM users WHERE {column} = ?1");
    Ok(c.query_row(&sql, [name], |r| r.get(0)).optional()?)
}

fn members_of(c: &Connection, ws: Uuid) -> Result<Vec<Member>, AppError> {
    let mut q = c.prepare(
        "SELECT m.user_id, COALESCE(u.username, u.email), m.role, m.joined, u.disabled
         FROM workspace_members m JOIN users u ON u.id = m.user_id
         WHERE m.workspace = ?1 ORDER BY 2",
    )?;
    type Kept = (String, String, String, i64, bool);
    let rows: Vec<Kept> = q
        .query_map([&ws.as_bytes()[..]], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(user, name, as_, joined, disabled)| {
            Ok(Member {
                user: uuid(&user)?,
                name,
                role: role(&as_)?,
                joined,
                disabled,
            })
        })
        .collect()
}

fn invites_of(c: &Connection, ws: Uuid) -> Result<Vec<SentInvite>, AppError> {
    let mut q = c.prepare(
        "SELECT id, name, role, at FROM workspace_invites
         WHERE workspace = ?1 AND at > ?2 ORDER BY name",
    )?;
    let rows: Vec<(String, String, String, i64)> = q
        .query_map(params![&ws.as_bytes()[..], oldest_invite()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(id, name, as_, at)| {
            Ok(SentInvite {
                id: uuid(&id)?,
                name,
                role: role(&as_)?,
                at,
            })
        })
        .collect()
}

/// `POST /v1/workspaces/{id}/invites`: invites someone by user name or
/// email. The same answer whether or not there is such an account. The first
/// invitation makes the caller's own workspace a shared one.
pub async fn invite(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<InviteRequest>,
) -> Result<Json<Empty>, AppError> {
    let ws = parse_id(&id)?;
    let (column, name) = login_name(&req.name)?;
    let uid = user.uid.clone();
    let converted = state
        .db
        .call(move |c| {
            // Kept also when the invitation is refused below.
            limit::reserve(c, &[Key::Invite(uid.clone())], now())?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let converted = if is_shared(&tx, ws)? {
                None
            } else {
                convert(&tx, &uid, ws)?;
                Some(whose::hand_to_workspace(&tx, &uid, ws)?)
            };
            need(&tx, &uid, ws, Role::Owner)?;
            let blob = &ws.as_bytes()[..];
            let to = account(&tx, column, &name)?;
            // Everyone in the workspace sees who is in it already.
            if let Some(to) = &to
                && role_of(&tx, to, ws)?.is_some()
            {
                return Err(AppError::bad_request("they are a member already"));
            }
            tx.execute(
                "DELETE FROM workspace_invites WHERE workspace = ?1 AND (at <= ?2 OR name = ?3)",
                params![blob, oldest_invite(), name],
            )?;
            let waiting: i64 = tx.query_row(
                "SELECT COUNT(*) FROM workspace_invites WHERE workspace = ?1",
                [blob],
                |r| r.get(0),
            )?;
            if waiting >= MAX_INVITES as i64 {
                return Err(AppError::bad_request(
                    "too many invitations are waiting for an answer",
                ));
            }
            tx.execute(
                "INSERT INTO workspace_invites (id, workspace, name, user_id, role, invited_by, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    Uuid::new_v4().to_string(),
                    blob,
                    name,
                    to,
                    req.role.as_str(),
                    uid,
                    now()
                ],
            )?;
            let by = name_of(&tx, &uid)?;
            let detail = format!("{name} as {}", req.role.label());
            log(&tx, ws, &by, "invited", Some(&detail))?;
            if let Some(to) = to {
                tell(&tx, &to, &format!("{by} invites you to a shared workspace"))?;
            }
            tx.commit()?;
            Ok(converted)
        })
        .await?;
    if let Some(tunnels) = converted {
        state.hub_keys.forget(&user.uid, ws);
        state.hub_opened.forget(&user.uid, ws);
        for host in tunnels {
            let was = Whose::Account(user.uid.clone());
            state.tunnels.refresh(&state, &was, host).await;
        }
        crate::sessions::tunnels::start(&state, &Whose::Shared(ws)).await;
        tracing::info!("workspace {ws} of {} is shared now", user.uid);
    }
    notify::wake(&state);
    Ok(Json(Empty {}))
}

/// `DELETE /v1/workspaces/{id}/invites/{invite}`: takes one back.
pub async fn uninvite(
    S(state): S<State>,
    user: AuthUser,
    Path((id, invite)): Path<(String, String)>,
) -> Result<Json<Empty>, AppError> {
    let (ws, invite) = (parse_id(&id)?, parse_id(&invite)?);
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            need(&tx, &user.uid, ws, Role::Owner)?;
            let name: Option<String> = tx
                .query_row(
                    "DELETE FROM workspace_invites WHERE workspace = ?1 AND id = ?2 RETURNING name",
                    params![&ws.as_bytes()[..], invite.to_string()],
                    |r| r.get(0),
                )
                .optional()?;
            let name = name.ok_or(AppError::code(ErrorCode::NotFound))?;
            let by = name_of(&tx, &user.uid)?;
            log(&tx, ws, &by, "invitation withdrawn", Some(&name))?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// The caller's waiting invitation `id`: its workspace, role and sender.
fn invitation(c: &Connection, uid: &str, id: Uuid) -> Result<(Uuid, Role, String), AppError> {
    let found: Option<(Vec<u8>, String, String)> = c
        .query_row(
            "SELECT workspace, role, invited_by FROM workspace_invites
             WHERE id = ?1 AND user_id = ?2 AND at > ?3",
            params![id.to_string(), uid, oldest_invite()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (ws, as_, by) = found.ok_or(AppError::code(ErrorCode::NotFound))?;
    Ok((blob_id(ws)?, role(&as_)?, by))
}

/// The workspace's key, sealed to `uid`'s identity key.
async fn key_for(state: &State, uid: &str, ws: Uuid) -> Result<SealedWorkspaceKey, AppError> {
    let id = uid.to_owned();
    let public: Option<Vec<u8>> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT public_key FROM admin_identities WHERE user_id = ?1",
                [&id],
                |r| r.get(0),
            )
            .optional()?)
        })
        .await?;
    let public: [u8; 32] = public
        .and_then(|p| p.try_into().ok())
        .ok_or_else(|| AppError::bad_request("store an identity key first"))?;
    let key = state.hub_keys.shared(state, ws).await?;
    seal_workspace_key(&public, uuid(uid)?, ws, key.as_bytes())
        .map_err(|_| AppError::bad_request("the identity key can't be used"))
}

/// `GET /v1/workspaces/{id}/key`.
pub async fn key(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<KeyResponse>, AppError> {
    key_of(&state, &user.uid, parse_id(&id)?).await.map(Json)
}

async fn key_of(state: &State, uid: &str, ws: Uuid) -> Result<KeyResponse, AppError> {
    let id = uid.to_owned();
    state
        .db
        .call(move |c| need(c, &id, ws, Role::User).map(|_| ()))
        .await?;
    let sealed = key_for(state, uid, ws).await?;
    let current = state.sessions_key.fingerprint.clone();
    let id = uid.to_owned();
    // Asked again: someone removed meanwhile gets no key.
    let workspace = state
        .db
        .call(move |c| {
            let role = need(c, &id, ws, Role::User)?;
            row(c, ws, role, &current)
        })
        .await?;
    Ok(KeyResponse { workspace, sealed })
}

/// `POST /v1/invitations/{id}/accept`.
pub async fn accept(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<KeyResponse>, AppError> {
    let id = parse_id(&id)?;
    // The server connects for moved accounts only.
    open::require_moved_to_join(&state, &user.uid).await?;
    if let Some(ws) = guests::accept(&state, &user.uid, id).await? {
        return key_of(&state, &user.uid, ws).await.map(Json);
    }
    let uid = user.uid.clone();
    let (ws, ..) = state.db.call(move |c| invitation(c, &uid, id)).await?;
    // First: without its key they would have joined nothing.
    let sealed = key_for(&state, &user.uid, ws).await?;
    let current = state.sessions_key.fingerprint.clone();
    let uid = user.uid;
    let workspace = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (ws, role, by) = invitation(&tx, &uid, id)?;
            let blob = &ws.as_bytes()[..];
            let members: i64 = tx.query_row(
                "SELECT COUNT(*) FROM workspace_members WHERE workspace = ?1",
                [blob],
                |r| r.get(0),
            )?;
            if members >= MAX_MEMBERS as i64 {
                return Err(AppError::bad_request("this workspace is full"));
            }
            tx.execute(
                "INSERT INTO workspace_members (workspace, user_id, role, joined)
                 VALUES (?1, ?2, ?3, ?4)",
                params![blob, uid, role.as_str(), now()],
            )?;
            tx.execute(
                "DELETE FROM workspace_invites WHERE workspace = ?1 AND user_id = ?2",
                params![blob, uid],
            )?;
            tx.execute(
                "DELETE FROM workspace_gone WHERE workspace = ?1 AND user_id = ?2",
                params![blob, uid],
            )?;
            let name = name_of(&tx, &uid)?;
            log(&tx, ws, &name, "joined", Some(role.label()))?;
            if role_of(&tx, &by, ws)?.is_some() {
                tell(&tx, &by, &format!("{name} joined your shared workspace"))?;
            }
            let row = row(&tx, ws, role, &current)?;
            tx.commit()?;
            Ok(row)
        })
        .await?;
    notify::wake(&state);
    Ok(Json(KeyResponse { workspace, sealed }))
}

/// `POST /v1/invitations/{id}/decline`.
pub async fn decline(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = parse_id(&id)?;
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if guests::decline(&tx, &user.uid, id)? {
                tx.commit()?;
                return Ok(());
            }
            let (ws, ..) = invitation(&tx, &user.uid, id)?;
            tx.execute(
                "DELETE FROM workspace_invites WHERE workspace = ?1 AND user_id = ?2",
                params![&ws.as_bytes()[..], user.uid],
            )?;
            log(&tx, ws, &name_of(&tx, &user.uid)?, "declined", None)?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

/// Whether an Owner who can sign in is left without `uid`.
fn other_owner(c: &Connection, ws: Uuid, uid: &str) -> Result<bool, AppError> {
    Ok(c.query_row(
        "SELECT EXISTS (SELECT 1 FROM workspace_members m JOIN users u ON u.id = m.user_id
                        WHERE m.workspace = ?1 AND m.role = 'owner' AND u.disabled = 0
                          AND m.user_id != ?2)",
        params![&ws.as_bytes()[..], uid],
        |r| r.get(0),
    )?)
}

/// `PUT /v1/workspaces/{id}/members/{user}`: another role.
pub async fn set_role(
    S(state): S<State>,
    user: AuthUser,
    Path((id, whom)): Path<(String, String)>,
    ApiJson(req): ApiJson<RoleRequest>,
) -> Result<Json<Empty>, AppError> {
    let (ws, whom) = (parse_id(&id)?, parse_id(&whom)?.to_string());
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            need(&tx, &user.uid, ws, Role::Owner)?;
            let had = role_of(&tx, &whom, ws)?.ok_or(AppError::code(ErrorCode::NotFound))?;
            if had == req.role {
                return Ok(());
            }
            if had == Role::Owner && !other_owner(&tx, ws, &whom)? {
                return Err(AppError::bad_request(LAST_OWNER));
            }
            change_role(&tx, ws, &whom, req.role, &name_of(&tx, &user.uid)?)?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    notify::wake(&state);
    Ok(Json(Empty {}))
}

fn change_role(c: &Connection, ws: Uuid, whom: &str, role: Role, by: &str) -> Result<(), AppError> {
    c.execute(
        "UPDATE workspace_members SET role = ?3 WHERE workspace = ?1 AND user_id = ?2",
        params![&ws.as_bytes()[..], whom, role.as_str()],
    )?;
    let detail = format!("{} is now {}", name_of(c, whom)?, role.label());
    log(c, ws, by, "role changed", Some(&detail))?;
    let title = format!("Your role in a shared workspace is now {}", role.label());
    tell(c, whom, &title)
}

/// `DELETE /v1/workspaces/{id}/members/{user}`: removes someone (Owners), or
/// the caller leaves. Their sessions on its hosts end.
pub async fn remove(
    S(state): S<State>,
    user: AuthUser,
    Path((id, whom)): Path<(String, String)>,
) -> Result<Json<Empty>, AppError> {
    let (ws, whom) = (parse_id(&id)?, parse_id(&whom)?.to_string());
    // Its hosts go one by one.
    if is_guest_workspace(ws) {
        return Err(AppError::code(ErrorCode::NotFound));
    }
    let gone = whom.clone();
    let leaves = whom == user.uid;
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let least = if leaves { Role::User } else { Role::Owner };
            need(&tx, &user.uid, ws, least)?;
            let had = role_of(&tx, &whom, ws)?.ok_or(AppError::code(ErrorCode::NotFound))?;
            if had == Role::Owner && !other_owner(&tx, ws, &whom)? {
                return Err(AppError::bad_request(LAST_OWNER));
            }
            let (by, name) = (name_of(&tx, &user.uid)?, name_of(&tx, &whom)?);
            if leaves {
                put_out(&tx, &whom, ws, GoneWhy::Left)?;
                log(&tx, ws, &by, "left", None)?;
            } else {
                put_out(&tx, &whom, ws, GoneWhy::Removed)?;
                log(&tx, ws, &by, "removed", Some(&name))?;
                tell(
                    &tx,
                    &whom,
                    &format!("{by} removed you from a shared workspace"),
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    let why = if leaves {
        "you left its workspace"
    } else {
        "you are no longer a member of its workspace"
    };
    state.live.end_workspace(Some(&gone), ws, why);
    notify::wake(&state);
    Ok(Json(Empty {}))
}

/// `DELETE /v1/workspaces/{id}` of a shared workspace (Owners): for every
/// member. `false`: it is not a shared one.
pub(crate) async fn delete(state: &State, uid: &str, ws: Uuid) -> Result<bool, AppError> {
    let uid = uid.to_owned();
    let deleted = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if role_of(&tx, &uid, ws)?.is_none() {
                return Ok(None);
            }
            need(&tx, &uid, ws, Role::Owner)?;
            let by = name_of(&tx, &uid)?;
            for m in members_of(&tx, ws)? {
                let m = m.user.to_string();
                put_out(&tx, &m, ws, GoneWhy::Deleted)?;
                if m != uid {
                    tell(&tx, &m, &format!("{by} deleted a shared workspace"))?;
                }
            }
            let guests = guests::of(&tx, &Whose::Shared(ws))?;
            tx.execute(
                "DELETE FROM shared_workspaces WHERE id = ?1",
                [&ws.as_bytes()[..]],
            )?;
            tx.commit()?;
            Ok(Some(guests))
        })
        .await?;
    let done = deleted.is_some();
    if let Some(guests) = deleted {
        state
            .live
            .end_workspace(None, ws, "its workspace was deleted");
        state.tunnels.stop(&Whose::Shared(ws));
        state.hub_keys.forget_shared(ws);
        state.hub_opened.forget(open::SHARED, ws);
        guests::refresh_all(state, guests).await;
        notify::wake(state);
        tracing::info!("shared workspace {ws} deleted");
    }
    Ok(done)
}

/// `GET /v1/workspaces/{id}/log` (Owners), newest first.
pub async fn read_log(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<WorkspaceLog>, AppError> {
    let ws = parse_id(&id)?;
    let entries = state
        .db
        .call(move |c| {
            need(c, &user.uid, ws, Role::Owner)?;
            let mut q = c.prepare(
                "SELECT at, by_name, event, detail FROM workspace_log
                 WHERE workspace = ?1 ORDER BY id DESC LIMIT ?2",
            )?;
            let rows = q.query_map(params![&ws.as_bytes()[..], LOG_PAGE as i64], |r| {
                Ok(LogEntry {
                    at: r.get(0)?,
                    by: r.get(1)?,
                    event: r.get(2)?,
                    detail: r.get(3)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await?;
    Ok(Json(WorkspaceLog { entries }))
}

fn is_orphan(c: &Connection, ws: Uuid) -> Result<bool, AppError> {
    Ok(is_shared(c, ws)? && !is_guest_workspace(ws) && !other_owner(c, ws, "")?)
}

/// `GET /v1/admin/orphans`.
pub async fn orphans(S(state): S<State>, _admin: AdminUser) -> Result<Json<OrphanList>, AppError> {
    let workspaces = state
        .db
        .call(|c| {
            let tx = c.transaction()?;
            let ids: Vec<Vec<u8>> = tx
                .prepare(
                    "SELECT id FROM shared_workspaces WHERE guest IS NULL ORDER BY created, id",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let mut out = Vec::new();
            for id in ids {
                let id = blob_id(id)?;
                if is_orphan(&tx, id)? {
                    let members = members_of(&tx, id)?;
                    out.push(Orphan { id, members });
                }
            }
            Ok(out)
        })
        .await?;
    Ok(Json(OrphanList { workspaces }))
}

/// `POST /v1/admin/orphans/{id}`: a member becomes the Owner, only while no
/// Owner can sign in. Every member is told.
pub async fn name_owner(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<NameOwner>,
) -> Result<Json<Empty>, AppError> {
    let ws = parse_id(&id)?;
    let whom = req.user.to_string();
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !is_orphan(&tx, ws)? {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            let members = members_of(&tx, ws)?;
            if !members.iter().any(|m| m.user == req.user && !m.disabled) {
                return Err(AppError::bad_request("pick a member who can sign in"));
            }
            let by = name_of(&tx, &admin.uid)?;
            change_role(&tx, ws, &whom, Role::Owner, &format!("{by} (admin)"))?;
            let title = format!(
                "The server\u{2019}s admin made {} the Owner of a shared workspace",
                name_of(&tx, &whom)?
            );
            for m in members.iter().filter(|m| m.user != req.user) {
                tell(&tx, &m.user.to_string(), &title)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    notify::wake(&state);
    Ok(Json(Empty {}))
}
