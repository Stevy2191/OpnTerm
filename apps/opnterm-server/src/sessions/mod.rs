// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server sessions: the server's sessions key, who may use them, and what
//! the server runs on the hosts of the workspaces it was handed
//! (`crate::hub`): sessions ([`live`], attached to with [`attach`]),
//! [`tunnels`], [`monitor`]ing and [`schedules`].
//!
//! A host's address, credential and trusted host keys are read from its
//! workspace in memory only, and dropped once signed in. Nothing secret is
//! written to the database or the log; the log keeps which sessions ran,
//! when.
//!
//! The private key comes from `OPNTERM_SESSIONS_KEY` (or its `_FILE`), never
//! from the database, so backups can't open what is sealed to it.

pub mod attach;
mod connect;
pub mod live;
pub mod monitor;
pub mod schedules;
mod screen;
pub mod tunnels;
mod work;

use crate::api::{AdminUser, ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::{db, now};
use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::hub::{self, SealedWorkspaceKey};
use opnterm_proto::server_sessions::{
    self as ss, AllowRequest, LogEntry, LogResponse, Policy, Status, Target,
};
use opnterm_proto::{B64, Empty, ErrorCode};
use opnterm_vault::WorkspaceKey;
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;
use zeroize::Zeroizing;

/// The settings key of the admin's switch. The name is from when there were
/// two levels, so a server set up then keeps its choice.
pub const ON_SETTING: &str = "server_sessions_per_session";
/// New accounts may use server sessions.
pub const NEW_ACCOUNTS_SETTING: &str = "server_sessions_new_accounts";

/// What the log's `level` column says now; older rows have the levels.
const LOG_LEVEL: &str = "hub";
const LOG_KEEP_SECS: i64 = 90 * 24 * 60 * 60;
const LOG_KEEP_ROWS: i64 = 10_000;
const LOG_PAGE: i64 = 200;

/// The server's X25519 key pair for server sessions, and the key derived
/// from it that encrypts data at rest (snippet bodies and output).
pub struct SessionsKey {
    secret: Zeroizing<[u8; 32]>,
    data: Zeroizing<[u8; 32]>,
    pub public: [u8; 32],
    pub fingerprint: String,
}

const DATA_INFO: &[u8] = b"opnterm server sessions data at rest v1";

impl SessionsKey {
    pub fn new(secret: Zeroizing<[u8; 32]>) -> SessionsKey {
        let public = ss::public_key(&secret);
        let mut data = Zeroizing::new([0u8; 32]);
        hkdf::Hkdf::<sha2::Sha256>::new(None, secret.as_ref())
            .expand(DATA_INFO, data.as_mut())
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        SessionsKey {
            fingerprint: ss::fingerprint(&public),
            secret,
            data,
            public,
        }
    }

    /// Opens a workspace's key an app handed over (`crate::hub`).
    pub(crate) fn open_workspace_key(
        &self,
        s: &SealedWorkspaceKey,
    ) -> Result<WorkspaceKey, ss::SealError> {
        hub::open_workspace_key(&self.secret, s).map(|k| WorkspaceKey::from_bytes(*k))
    }

    pub(crate) fn seal_workspace_key(
        &self,
        user: Uuid,
        ws: Uuid,
        key: &WorkspaceKey,
    ) -> Result<SealedWorkspaceKey, ss::SealError> {
        hub::seal_workspace_key(&self.public, user, ws, key.as_bytes())
    }

    /// Encrypts `plain` at rest; `context` (the row's id and column) is
    /// bound to it, so it can't be moved to another row.
    pub(crate) fn seal_data(&self, context: &str, plain: &[u8]) -> Vec<u8> {
        use chacha20poly1305::aead::{Aead, Payload};
        use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
        let nonce_bytes = crate::crypto::random_bytes::<24>();
        let nonce = XNonce::try_from(&nonce_bytes[..]).expect("24-byte nonce");
        let ct = XChaCha20Poly1305::new((&*self.data).into())
            .encrypt(
                &nonce,
                Payload {
                    msg: plain,
                    aad: context.as_bytes(),
                },
            )
            .expect("XChaCha20Poly1305 encryption cannot fail for in-memory input");
        let mut out = Vec::with_capacity(24 + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    /// [`Self::seal_data`] undone; `None` for another key, row or change.
    pub(crate) fn open_data(&self, context: &str, sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        use chacha20poly1305::aead::{Aead, Payload};
        use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
        if sealed.len() < 24 + 16 {
            return None;
        }
        let (nonce, ct) = sealed.split_at(24);
        let nonce = XNonce::try_from(nonce).ok()?;
        XChaCha20Poly1305::new((&*self.data).into())
            .decrypt(
                &nonce,
                Payload {
                    msg: ct,
                    aad: context.as_bytes(),
                },
            )
            .ok()
            .map(Zeroizing::new)
    }
}

/// Ends idle sessions and those no longer allowed, every 30 seconds, for as
/// long as the server runs.
pub fn spawn_sweeper(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            tick.tick().await;
            live::sweep(&state).await;
        }
    });
}

/// Monitoring's switch (#83): on unless an admin turned it off.
pub const MONITORING_SETTING: &str = "monitoring";

/// Whether monitoring is on (it also needs server sessions on).
pub fn monitoring_on(c: &rusqlite::Connection) -> Result<bool, AppError> {
    db::get_setting_or(c, MONITORING_SETTING, true)
}

/// Server sessions as an admin set them.
pub fn read_policy(c: &rusqlite::Connection) -> Result<Policy, AppError> {
    Ok(Policy {
        on: db::get_setting(c, ON_SETTING)?,
    })
}

/// Where a target connects, for the log.
pub(crate) fn place(t: &Target) -> Option<(String, u16)> {
    Some((t.address.clone(), t.port))
}

/// One line in the log: metadata only (the target's address and port, never
/// its credential).
pub(crate) async fn log(
    state: &State,
    user: &str,
    host: Uuid,
    event: &'static str,
    place: Option<(String, u16)>,
    detail: Option<String>,
) -> Result<(), AppError> {
    let (address, port) = place.unzip();
    let row = (user.to_string(), host.to_string(), address, port);
    state
        .db
        .call(move |c| {
            let now = now();
            c.execute(
                "DELETE FROM server_sessions_log WHERE at < ?1",
                [now - LOG_KEEP_SECS],
            )?;
            c.execute(
                "DELETE FROM server_sessions_log WHERE id <= (SELECT id FROM server_sessions_log
                 ORDER BY id DESC LIMIT 1 OFFSET ?1)",
                [LOG_KEEP_ROWS],
            )?;
            c.execute(
                "INSERT INTO server_sessions_log (at, user_id, email, host, level, event, address,
                 port, detail)
                 SELECT ?1, id, email, ?3, ?4, ?5, ?6, ?7, ?8 FROM users WHERE id = ?2",
                params![now, row.0, row.1, LOG_LEVEL, event, row.2, row.3, detail],
            )?;
            Ok(())
        })
        .await
}

/// Whether the account may use server sessions here: on for the server and
/// for the account.
pub(crate) async fn permitted(state: &State, uid: &str) -> Result<bool, AppError> {
    let uid = uid.to_string();
    let (policy, allowed) = state
        .db
        .call(move |c| {
            let allowed: Option<bool> = c
                .query_row(
                    "SELECT server_sessions FROM users WHERE id = ?1 AND disabled = 0",
                    [&uid],
                    |r| r.get(0),
                )
                .optional()?;
            Ok((read_policy(c)?, allowed.unwrap_or(false)))
        })
        .await?;
    Ok(allowed && policy.on)
}

/// Refused unless [`permitted`].
pub(crate) async fn allowed(state: &State, uid: &str) -> Result<(), AppError> {
    if permitted(state, uid).await? {
        return Ok(());
    }
    Err(AppError::Api(
        ErrorCode::ServerSessionsOff,
        "server sessions are not on for your account on this server",
    ))
}

/// `GET /v1/server-sessions`.
pub async fn status(S(state): S<State>, user: AuthUser) -> Result<Json<Status>, AppError> {
    let uid = user.uid.clone();
    let (policy, allowed) = state
        .db
        .call(move |c| {
            let allowed: bool = c.query_row(
                "SELECT server_sessions FROM users WHERE id = ?1",
                [&uid],
                |r| r.get(0),
            )?;
            Ok((read_policy(c)?, allowed))
        })
        .await?;
    Ok(Json(Status {
        on: policy.on,
        allowed,
        key: Some(B64(state.sessions_key.public.to_vec())),
    }))
}

/// `PUT /v1/admin/users/{id}/server-sessions`. Taking it away ends
/// what the server runs for the account at once.
pub async fn set_allowed(
    S(state): S<State>,
    _admin: AdminUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<AllowRequest>,
) -> Result<Json<Empty>, AppError> {
    let id = Uuid::parse_str(&id)
        .map_err(|_| AppError::code(ErrorCode::NotFound))?
        .to_string();
    let uid = id.clone();
    let changed = state
        .db
        .call(move |c| {
            Ok(c.execute(
                "UPDATE users SET server_sessions = ?2 WHERE id = ?1",
                params![uid, req.allowed],
            )?)
        })
        .await?;
    if changed == 0 {
        return Err(AppError::code(ErrorCode::NotFound));
    }
    if !req.allowed {
        state
            .live
            .end_user(&id, "an admin took server sessions away from your account");
        state.tunnels.stop_user(&id);
        state.monitor.forget_user(&id);
    } else {
        tunnels::start_user(&state, &id).await;
    }
    tracing::info!(
        "server sessions {} for an account",
        if req.allowed { "allowed" } else { "taken away" }
    );
    Ok(Json(Empty {}))
}

/// `GET /v1/admin/server-sessions-log`: the newest events, newest first.
pub async fn read_log(
    S(state): S<State>,
    _admin: AdminUser,
) -> Result<Json<LogResponse>, AppError> {
    let entries = state
        .db
        .call(|c| {
            let mut st = c.prepare(
                "SELECT at, user_id, email, host, event, address, port, detail
                 FROM server_sessions_log ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = st.query_map([LOG_PAGE], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<u16>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (at, user, email, host, event, address, port, detail) = row?;
                out.push(LogEntry {
                    at,
                    user: Uuid::parse_str(&user).map_err(AppError::internal)?,
                    email,
                    host: Uuid::parse_str(&host).map_err(AppError::internal)?,
                    event,
                    address,
                    port,
                    detail,
                });
            }
            Ok(out)
        })
        .await?;
    Ok(Json(LogResponse { entries }))
}
