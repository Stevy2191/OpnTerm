// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared workspaces (#131) on a device. Each is a stream of its own beside
//! the account's, synced by the same rounds ([`crate::engine`]):
//!
//! 1. [`listed`], before the account's round: which shared workspaces the
//!    person is in and with what role, which are gone, and who invites them.
//! 2. The account's round, as ever. It brings the keys the account's other
//!    devices stored.
//! 3. [`rounds`]: a key for every workspace that lacks one, then a round for
//!    each that changed here or there.
//!
//! A copy is only ever deleted when the server names its workspace as gone,
//! never because it is missing from the list or a request failed.
//!
//! The apps keep their data in different places and send requests in
//! different ways: [`SharedHome`] and [`SharedEnv`] are what they give.

use std::collections::BTreeMap;
use std::future::Future;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::store::RecordKind;
use opnterm_core::sync_store::{Applied, ConflictNotice, ConflictReason, LocalRecord};
use opnterm_proto::hub::{
    RegisterRequest, SealedWorkspaceKey, open_workspace_key, seal_workspace_key,
};
use opnterm_proto::sharing::{
    GUEST_WORKSPACE, GoneWhy, InviteRequest, KeyResponse, MemberList, NameOwner, NoticesRequest,
    OrphanList, Role, RoleRequest, SharedList, SharedPull, SharedPush, SharedRow, WorkspaceLog,
};
use opnterm_proto::sync_limits::PAGE_MAX_ITEMS;
use opnterm_proto::{Empty, ErrorCode, PullResponse, PushResponse, paths};
use opnterm_vault::admin_recovery::KeyPair;
use opnterm_vault::{UnlockedVault, WorkspaceKey};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::account::{SharedSession, fresh_access};
use crate::approvals::ensure_identity;
use crate::client::ServerClient;
use crate::engine::{NetRequest, NetResponse, Round, RoundReport, SyncStore, open_kept};
use crate::envelope::Envelope;
use crate::hub_move::register_workspace;
use crate::transport::{Method, Transport};
use crate::{SyncError, unix_now};

// ----- the server's API -----

pub(crate) async fn call<T: Transport, R: DeserializeOwned>(
    client: &ServerClient<T>,
    session: &SharedSession,
    method: Method,
    path: &str,
    body: Option<&impl Serialize>,
) -> Result<R, SyncError> {
    let body = body
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| SyncError::Protocol(e.to_string()))?;
    let access = fresh_access(client, session).await?;
    session.note(client.authed(method, path, body, access.expose()).await)
}

pub(crate) const NONE: Option<&Empty> = None;

fn at(ws: Uuid, rest: &str) -> String {
    format!("{}/{ws}/{rest}", paths::WORKSPACES)
}

/// The person's shared workspaces and invitations.
pub async fn list<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
) -> Result<SharedList, SyncError> {
    call(client, session, Method::Get, paths::SHARED, NONE).await
}

pub async fn members<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
) -> Result<MemberList, SyncError> {
    call(client, session, Method::Get, &at(ws, "members"), NONE).await
}

/// Invites someone by user name or email. The first invitation makes the
/// workspace a shared one.
pub async fn invite<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
    name: &str,
    role: Role,
) -> Result<(), SyncError> {
    let req = InviteRequest {
        name: name.trim().to_string(),
        role,
    };
    let _: Empty = call(
        client,
        session,
        Method::Post,
        &at(ws, "invites"),
        Some(&req),
    )
    .await?;
    Ok(())
}

/// Takes an invitation back.
pub async fn uninvite<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
    invite: Uuid,
) -> Result<(), SyncError> {
    let path = at(ws, &format!("invites/{invite}"));
    let _: Empty = call(client, session, Method::Delete, &path, NONE).await?;
    Ok(())
}

pub async fn set_role<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
    user: Uuid,
    role: Role,
) -> Result<(), SyncError> {
    let path = at(ws, &format!("members/{user}"));
    let _: Empty = call(
        client,
        session,
        Method::Put,
        &path,
        Some(&RoleRequest { role }),
    )
    .await?;
    Ok(())
}

/// Turns the person's own notices about the workspace's hosts and schedules
/// on or off.
pub async fn set_notices<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
    on: bool,
) -> Result<(), SyncError> {
    let path = at(ws, "notices");
    let req = NoticesRequest { on };
    let _: Empty = call(client, session, Method::Put, &path, Some(&req)).await?;
    Ok(())
}

/// Removes someone, or leaves (the person's own id).
pub async fn remove<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
    user: Uuid,
) -> Result<(), SyncError> {
    let path = at(ws, &format!("members/{user}"));
    let _: Empty = call(client, session, Method::Delete, &path, NONE).await?;
    Ok(())
}

pub async fn log<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
) -> Result<WorkspaceLog, SyncError> {
    call(client, session, Method::Get, &at(ws, "log"), NONE).await
}

/// Joins a shared workspace. It appears with the next sync, which fetches
/// its key.
pub async fn accept<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    vault: &UnlockedVault,
    invitation: Uuid,
) -> Result<WorkspaceId, SyncError> {
    // The server seals the workspace's key to it.
    ensure_identity(client, session, vault).await?;
    let path = format!("{}/{invitation}/accept", paths::INVITATIONS);
    let r: KeyResponse = call(client, session, Method::Post, &path, NONE).await?;
    Ok(WorkspaceId(r.workspace.id))
}

pub async fn decline<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    invitation: Uuid,
) -> Result<(), SyncError> {
    let path = format!("{}/{invitation}/decline", paths::INVITATIONS);
    let _: Empty = call(client, session, Method::Post, &path, NONE).await?;
    Ok(())
}

/// Shared workspaces no Owner can manage any more (admins).
pub async fn orphans<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
) -> Result<OrphanList, SyncError> {
    call(client, session, Method::Get, paths::ADMIN_ORPHANS, NONE).await
}

/// Makes a member the Owner of such a workspace (admins).
pub async fn name_owner<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
    user: Uuid,
) -> Result<(), SyncError> {
    let path = format!("{}/{ws}", paths::ADMIN_ORPHANS);
    let _: Empty = call(
        client,
        session,
        Method::Post,
        &path,
        Some(&NameOwner { user }),
    )
    .await?;
    Ok(())
}

/// What the app says about a workspace a sync removed here: `why` for a
/// shared one, and how many changes made here went with it.
pub fn gone_text(name: &str, why: Option<GoneWhy>, unsent: usize) -> String {
    let mut text = match why {
        // The one the server makes for single hosts goes with the last.
        Some(_) if name == GUEST_WORKSPACE => "No host is shared with you any more.".into(),
        Some(GoneWhy::Removed) => {
            format!("You are no longer a member of the shared workspace \u{201c}{name}\u{201d}.")
        }
        Some(GoneWhy::Left) => format!("You left the shared workspace \u{201c}{name}\u{201d}."),
        Some(GoneWhy::Deleted) => {
            format!("The shared workspace \u{201c}{name}\u{201d} was deleted.")
        }
        None => format!("{name} was deleted on another device."),
    };
    match unsent {
        0 => {}
        1 => text.push_str(" 1 change that was not synced yet is lost."),
        n => text.push_str(&format!(" {n} changes that were not synced yet are lost.")),
    }
    text
}

// ----- syncing -----

/// A request the sync wants sent ([`send`]).
pub enum SharedRequest {
    List,
    /// The account's identity key, made first if it has none.
    Identity(UnlockedVault),
    Key(Uuid),
    Members(Uuid),
    Pull {
        ws: Uuid,
        since: u64,
    },
    Push(Uuid, SharedPush),
    /// Hands a workspace's key over again, to a server that lost its copy.
    Register(Uuid, RegisterRequest),
}

pub enum SharedResponse {
    List(SharedList),
    Identity(KeyPair),
    Key(KeyResponse),
    Members(MemberList),
    Pull(SharedPull),
    Push(PushResponse),
    Registered,
}

/// Sends `r` with a signed-in session.
pub async fn send<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    r: SharedRequest,
) -> Result<SharedResponse, SyncError> {
    Ok(match r {
        SharedRequest::List => SharedResponse::List(list(client, session).await?),
        SharedRequest::Identity(vault) => {
            SharedResponse::Identity(ensure_identity(client, session, &vault).await?)
        }
        SharedRequest::Key(ws) => {
            SharedResponse::Key(call(client, session, Method::Get, &at(ws, "key"), NONE).await?)
        }
        SharedRequest::Members(ws) => SharedResponse::Members(members(client, session, ws).await?),
        SharedRequest::Pull { ws, since } => {
            let path = at(ws, &format!("items?since={since}&limit={PAGE_MAX_ITEMS}"));
            SharedResponse::Pull(call(client, session, Method::Get, &path, NONE).await?)
        }
        SharedRequest::Push(ws, p) => SharedResponse::Push(
            call(client, session, Method::Post, &at(ws, "items"), Some(&p)).await?,
        ),
        SharedRequest::Register(ws, req) => {
            register_workspace(client, session, ws, &req).await?;
            SharedResponse::Registered
        }
    })
}

/// What an app does with the store of a shared workspace.
pub type StoreStep<'a> =
    &'a mut dyn FnMut(&mut dyn SyncStore, &UnlockedVault) -> Result<(), SyncError>;

/// An app's data, for one signed-in and unlocked account.
pub trait SharedHome {
    /// The account's id.
    fn user(&self) -> Uuid;
    /// A second handle to the account key.
    fn vault(&self) -> Result<UnlockedVault, SyncError>;
    /// The server's sessions key this device trusts.
    fn pinned(&self) -> Option<[u8; 32]>;
    /// [`crate::check_rollback`] with the account's own store.
    fn check_rollback(&mut self, page: &PullResponse) -> Result<(), SyncError>;
    /// Keeps what the list says: roles, invitations, and which workspaces
    /// are gone (removed here, with everything in them). `follow`: the
    /// device takes the server's older data, so one the list does not name
    /// is the account's own again. Returns those to sync with this account.
    fn take_list(&mut self, list: &SharedList, follow: bool) -> Result<Vec<SharedRow>, SyncError>;
    /// Runs `f` with the store of `ws`'s stream.
    fn with_store(&mut self, ws: WorkspaceId, f: StoreStep<'_>) -> Result<(), SyncError>;
    /// Keeps the workspace's key for the account's other devices.
    fn keep_key(&mut self, ws: WorkspaceId, key: &WorkspaceKey) -> Result<(), SyncError>;
    /// Whether every one of `users` is known by name in `ws`.
    fn knows(&self, ws: WorkspaceId, users: &[Uuid]) -> bool;
    fn keep_people(&mut self, ws: WorkspaceId, list: &MemberList) -> Result<(), SyncError>;
    /// After a round of `ws`: shows it (under `name`, if the round brought
    /// one) with what changed, and by whom.
    fn synced(
        &mut self,
        ws: WorkspaceId,
        name: Option<&str>,
        changed_by: &BTreeMap<Uuid, Uuid>,
    ) -> Result<(), SyncError>;
}

/// How an app reaches its data and sends requests. Nothing holds the data
/// while a request is out.
pub trait SharedEnv {
    fn with<R>(&mut self, f: impl FnOnce(&mut dyn SharedHome) -> R) -> R;
    fn send(&mut self, r: SharedRequest)
    -> impl Future<Output = Result<SharedResponse, SyncError>>;
}

fn odd() -> SyncError {
    SyncError::Protocol("an answer to another request".into())
}

fn with_store<R>(
    env: &mut impl SharedEnv,
    ws: WorkspaceId,
    mut f: impl FnMut(&mut dyn SyncStore, &UnlockedVault) -> Result<R, SyncError>,
) -> Result<R, SyncError> {
    let mut out = None;
    env.with(|h| {
        h.with_store(ws, &mut |store, vault| {
            out = Some(f(store, vault)?);
            Ok(())
        })
    })?;
    out.ok_or_else(|| SyncError::Protocol("the workspace is not here".into()))
}

/// Before the account's round. `None`: a server without shared workspaces.
pub async fn listed(
    env: &mut impl SharedEnv,
    follow: bool,
) -> Result<Option<Vec<SharedRow>>, SyncError> {
    let list = match env.send(SharedRequest::List).await {
        Ok(SharedResponse::List(l)) => l,
        Ok(_) => return Err(odd()),
        Err(e) if e.code() == Some(ErrorCode::NotFound) => return Ok(None),
        Err(e) => return Err(e),
    };
    if !follow {
        // One that went back may call a workspace gone that is not.
        let page = PullResponse {
            items: Vec::new(),
            server_revision: list.server_revision,
            has_more: false,
            rolled_back: list.rolled_back.clone(),
        };
        env.with(|h| h.check_rollback(&page))?;
    }
    env.with(|h| h.take_list(&list, follow)).map(Some)
}

/// After the account's round: one for each shared workspace something
/// changed in, added to `report`. `follow`: takes the server's data as it
/// is, as [`Round::following`].
pub async fn rounds(
    env: &mut impl SharedEnv,
    rows: &[SharedRow],
    follow: bool,
    report: &mut RoundReport,
) -> Result<(), SyncError> {
    for row in rows {
        match one(env, row, follow).await {
            Ok(r) => report.add(r),
            // Removed, or the role changed, since the list was read: the
            // next sync hears of it.
            Err(e) if matches!(e.code(), Some(ErrorCode::NotFound | ErrorCode::Forbidden)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

async fn one(
    env: &mut impl SharedEnv,
    row: &SharedRow,
    follow: bool,
) -> Result<RoundReport, SyncError> {
    let ws = WorkspaceId(row.id);
    let held = |env: &mut _| {
        with_store(env, ws, |store, _| {
            let keys = store.workspace_keys().map_err(local)?;
            Ok(keys.into_iter().map(|(_, k)| k).next())
        })
    };
    let key = match held(env)?.filter(|k| k.fingerprint() == row.key_fp) {
        Some(k) => k,
        None => fetch_key(env, row).await?,
    };
    if !row.server_can_open && row.role.can_edit() {
        hand_over_again(env, row, &key).await?;
    }
    let undone = !row.role.can_edit()
        && with_store(env, ws, |store, vault| undo_changes(store, vault, ws, &key))?;
    let idle = with_store(env, ws, |store, _| {
        let known = store.server_revision().map_err(local)?;
        let more = store.skipped().map_err(local)?;
        Ok(known == row.revision
            && known > 0
            && !more.is_some_and(|s| s.now_known())
            && store.dirty().map_err(local)?.is_empty())
    })?;
    let mut report = RoundReport::default();
    if follow || !idle {
        let mut changed_by = BTreeMap::new();
        report = round(env, row, follow, &mut changed_by).await?;
        let name = (report.workspace_infos.iter().rev())
            .find_map(|(w, n)| (*w == ws).then_some(n.as_deref()).flatten());
        env.with(|h| h.synced(ws, name, &changed_by))?;
        let mut users: Vec<Uuid> = changed_by.into_values().collect();
        users.sort();
        users.dedup();
        if !env.with(|h| h.knows(ws, &users)) {
            let SharedResponse::Members(m) = env.send(SharedRequest::Members(row.id)).await? else {
                return Err(odd());
            };
            env.with(|h| h.keep_people(ws, &m))?;
        }
    }
    if undone && idle {
        env.with(|h| h.synced(ws, None, &BTreeMap::new()))?;
    }
    Ok(report)
}

fn local(e: opnterm_core::store::StoreError) -> SyncError {
    SyncError::Protocol(format!("local data: {e}"))
}

async fn round(
    env: &mut impl SharedEnv,
    row: &SharedRow,
    follow: bool,
    changed_by: &mut BTreeMap<Uuid, Uuid>,
) -> Result<RoundReport, SyncError> {
    let ws = WorkspaceId(row.id);
    let mut round = if follow {
        Round::following()
    } else {
        Round::new()
    };
    while let Some(req) = with_store(env, ws, |s, v| round.next(s, v))? {
        let resp = match req {
            NetRequest::Pull { since } => {
                match env.send(SharedRequest::Pull { ws: row.id, since }).await? {
                    SharedResponse::Pull(p) => {
                        changed_by.extend(p.changed_by);
                        NetResponse::Pull(p.page)
                    }
                    _ => return Err(odd()),
                }
            }
            NetRequest::Push(p) => {
                let push = SharedPush {
                    key_fp: row.key_fp.clone(),
                    items: p.items,
                };
                match env.send(SharedRequest::Push(row.id, push)).await? {
                    SharedResponse::Push(r) => NetResponse::Push(r),
                    _ => return Err(odd()),
                }
            }
        };
        let mut resp = Some(resp);
        with_store(env, ws, |s, v| {
            round.handle(s, v, resp.take().ok_or_else(odd)?)
        })?;
    }
    Ok(round.into_report())
}

/// The workspace's key from the server, opened with the account's identity
/// key and kept for the account's other devices.
async fn fetch_key(env: &mut impl SharedEnv, row: &SharedRow) -> Result<WorkspaceKey, SyncError> {
    let vault = env.with(|h| h.vault())?;
    let SharedResponse::Identity(id) = env.send(SharedRequest::Identity(vault)).await? else {
        return Err(odd());
    };
    let SharedResponse::Key(k) = env.send(SharedRequest::Key(row.id)).await? else {
        return Err(odd());
    };
    let user = env.with(|h| h.user());
    let key = open_key(&id, &k.sealed, user, row)?;
    env.with(|h| h.keep_key(WorkspaceId(row.id), &key))?;
    Ok(key)
}

fn open_key(
    id: &KeyPair,
    sealed: &SealedWorkspaceKey,
    user: Uuid,
    row: &SharedRow,
) -> Result<WorkspaceKey, SyncError> {
    let bad = || SyncError::Protocol("the workspace\u{2019}s key does not open".into());
    if sealed.workspace != row.id || sealed.user != user {
        return Err(bad());
    }
    let key = open_workspace_key(&id.secret(), sealed).map_err(|_| bad())?;
    let key = WorkspaceKey::from_bytes(*key);
    if key.fingerprint() != row.key_fp {
        return Err(bad());
    }
    Ok(key)
}

/// The server lost its sessions key, and its copy of this key with it. It
/// takes the same key again from an Owner or Editor, sealed to the sessions
/// key this device trusts (the account's own workspaces ask about a new one).
async fn hand_over_again(
    env: &mut impl SharedEnv,
    row: &SharedRow,
    key: &WorkspaceKey,
) -> Result<(), SyncError> {
    let (user, pinned) = env.with(|h| (h.user(), h.pinned()));
    let Some(pinned) = pinned else { return Ok(()) };
    let sealed = seal_workspace_key(&pinned, user, row.id, key.as_bytes())
        .map_err(|e| SyncError::Protocol(e.to_string()))?;
    let req = RegisterRequest {
        key_fp: row.key_fp.clone(),
        sealed,
    };
    match env.send(SharedRequest::Register(row.id, req)).await {
        // Sealed to a key the server no longer has: once the new one is
        // trusted.
        Err(SyncError::Api(_)) | Ok(_) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Undoes what was changed here before the person's role stopped allowing
/// it. Each change is kept as a conflict notice. `false`: there was nothing.
fn undo_changes(
    store: &mut dyn SyncStore,
    vault: &UnlockedVault,
    ws: WorkspaceId,
    key: &WorkspaceKey,
) -> Result<bool, SyncError> {
    let mut back = Vec::new();
    let dirty = store.dirty().map_err(local)?;
    let any = !dirty.is_empty();
    for r in dirty {
        if r.kind != RecordKind::KnownHost {
            store.save_conflict(ws, &undone(&r)).map_err(local)?;
        }
        match store.base(ws, r.id).map_err(local)? {
            Some((v, ct)) if v > 0 => {
                let env: Envelope = open_kept(vault, Some(key), ws, r.id, v, &ct)?;
                back.push(Applied::agreed(env.to_local(r.id, v)?, ct));
            }
            _ => store.forget(ws, r.id).map_err(local)?,
        }
    }
    store.apply(&back, None).map_err(local)?;
    Ok(any)
}

fn undone(r: &LocalRecord) -> ConflictNotice {
    let lost: serde_json::Value = serde_json::from_slice(&r.payload).unwrap_or_default();
    let name = lost.get("name").or_else(|| lost.get("host"));
    ConflictNotice {
        record_id: r.id,
        kind: r.kind.as_str().into(),
        label: name
            .and_then(|n| n.as_str())
            .unwrap_or(r.kind.as_str())
            .to_string(),
        lost_payload: lost,
        reason: ConflictReason::ReadOnly,
        at: unix_now() as i64 * 1000,
    }
}
