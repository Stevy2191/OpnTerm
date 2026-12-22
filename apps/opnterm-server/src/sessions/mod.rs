// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server sessions (option 2): the server's sessions key, who may use
//! server sessions, the level 1 handoff, and the sessions themselves
//! ([`live`]: started from a handoff, kept running, attached to with
//! [`attach`]).
//!
//! An app that starts a server session for a host it opted in seals the
//! host's address, credential and trusted host keys to the sessions key and
//! posts the bundle here. The server opens it and keeps it **in memory
//! only**, for a few minutes, until a session uses it (which forgets it
//! once signed in) or it is withdrawn or expires. Nothing secret is written
//! to the database or the log; the log keeps who handed over which host,
//! and which sessions ran, when.
//!
//! The private key comes from `OPNTERM_SESSIONS_KEY` (or its `_FILE`), never
//! from the database, so backups can't open bundles.

pub mod attach;
mod connect;
pub mod live;
pub mod monitor;
pub mod schedules;
mod screen;
pub mod stored;
pub mod tunnels;
mod work;

use crate::api::{AdminUser, ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::{db, now};
use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::hub::{self, SealedWorkspaceKey};
use opnterm_proto::server_sessions::{
    self as ss, AllowRequest, HANDOFF_TTL_SECS, HandoffResponse, Level, LogEntry, LogResponse,
    Policy, SealedBundle, Status, Target,
};
use opnterm_proto::{B64, Empty, ErrorCode};
use opnterm_vault::WorkspaceKey;
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;
use std::sync::Mutex;
use uuid::Uuid;
use zeroize::Zeroizing;

/// Settings keys of the two levels.
pub const PER_SESSION_SETTING: &str = "server_sessions_per_session";
pub const STORED_SETTING: &str = "server_sessions_stored";
/// New accounts may use server sessions.
pub const NEW_ACCOUNTS_SETTING: &str = "server_sessions_new_accounts";

/// Handoffs one account may hold at once; the oldest goes first.
const MAX_PER_USER: usize = 20;
const LOG_KEEP_SECS: i64 = 90 * 24 * 60 * 60;
const LOG_KEEP_ROWS: i64 = 10_000;
const LOG_PAGE: i64 = 200;

/// The server's X25519 key pair for server sessions, and the key derived
/// from it that encrypts level 2 data at rest (snippet bodies and output).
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

    fn open(&self, b: &SealedBundle) -> Result<Target, ss::SealError> {
        ss::open(&self.secret, b)
    }

    /// `target` sealed again, to this key (rotating the sessions key).
    fn reseal(&self, b: &SealedBundle, target: &Target) -> Result<SealedBundle, ss::SealError> {
        ss::seal(&self.public, b.user, b.host, b.level, now(), target)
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

/// What a handoff holds until a session uses it. The target's secrets are
/// wiped when it is dropped.
pub struct Handoff {
    pub user: String,
    pub host: Uuid,
    pub level: Level,
    pub target: Target,
    pub expires: i64,
}

/// Handoffs, in memory only: a restart forgets them all.
#[derive(Default)]
pub struct Handoffs {
    map: Mutex<HashMap<Uuid, Handoff>>,
}

impl Handoffs {
    fn insert(&self, id: Uuid, h: Handoff) {
        let mut m = self.map.lock().expect("handoffs lock");
        let mut mine: Vec<(i64, Uuid)> = m
            .iter()
            .filter(|(_, x)| x.user == h.user)
            .map(|(id, x)| (x.expires, *id))
            .collect();
        if mine.len() >= MAX_PER_USER {
            mine.sort();
            for (_, old) in &mine[..=mine.len() - MAX_PER_USER] {
                m.remove(old);
            }
        }
        m.insert(id, h);
    }

    /// Removes the account's handoff `id` and returns it.
    pub(crate) fn withdraw(&self, user: &str, id: Uuid) -> Option<Handoff> {
        let mut m = self.map.lock().expect("handoffs lock");
        if m.get(&id).is_some_and(|h| h.user == user) {
            m.remove(&id)
        } else {
            None
        }
    }

    /// Forgets every handoff of an account (disabled, or no longer allowed).
    pub fn forget_user(&self, user: &str) -> usize {
        let mut m = self.map.lock().expect("handoffs lock");
        let before = m.len();
        m.retain(|_, h| h.user != user);
        before - m.len()
    }

    /// Forgets every handoff at a level an admin turned off.
    pub fn forget_level(&self, level: Level) -> usize {
        let mut m = self.map.lock().expect("handoffs lock");
        let before = m.len();
        m.retain(|_, h| h.level != level);
        before - m.len()
    }

    /// Removes the handoffs past their time, and returns them for the log.
    fn sweep(&self, now: i64) -> Vec<Handoff> {
        let mut m = self.map.lock().expect("handoffs lock");
        let gone: Vec<Uuid> = m
            .iter()
            .filter(|(_, h)| h.expires <= now)
            .map(|(id, _)| *id)
            .collect();
        gone.into_iter().filter_map(|id| m.remove(&id)).collect()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.lock().expect("handoffs lock").len()
    }
}

/// Forgets expired handoffs, and ends idle sessions and those no longer
/// allowed, every 30 seconds, for as long as the server runs.
pub fn spawn_sweeper(state: State) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            tick.tick().await;
            live::sweep(&state).await;
            let gone = state.handoffs.sweep(now());
            for h in gone {
                let _ = log(
                    &state,
                    &h.user,
                    h.host,
                    h.level,
                    "expired",
                    place(&h.target),
                    None,
                )
                .await;
            }
        }
    });
}

/// The two levels as an admin set them.
/// Monitoring's switch (#83): on unless an admin turned it off.
pub const MONITORING_SETTING: &str = "monitoring";

/// Whether monitoring is on (it also needs credentials kept on the server).
pub fn monitoring_on(c: &rusqlite::Connection) -> Result<bool, AppError> {
    db::get_setting_or(c, MONITORING_SETTING, true)
}

pub fn read_policy(c: &rusqlite::Connection) -> Result<Policy, AppError> {
    Ok(Policy {
        per_session: db::get_setting(c, PER_SESSION_SETTING)?,
        stored: db::get_setting(c, STORED_SETTING)?,
    })
}

fn level_name(l: Level) -> &'static str {
    match l {
        Level::PerSession => "per_session",
        Level::Stored => "stored",
    }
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
    level: Level,
    event: &'static str,
    place: Option<(String, u16)>,
    detail: Option<String>,
) -> Result<(), AppError> {
    let (address, port) = place.unzip();
    let row = (
        user.to_string(),
        host.to_string(),
        level_name(level),
        address,
        port,
    );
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
                params![now, row.0, row.1, row.2, event, row.3, row.4, detail],
            )?;
            Ok(())
        })
        .await
}

/// Whether the account may use server sessions at `level` here.
pub(crate) async fn permitted(state: &State, uid: &str, level: Level) -> Result<bool, AppError> {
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
    let on = match level {
        Level::PerSession => policy.per_session,
        Level::Stored => policy.stored,
    };
    Ok(allowed && on)
}

/// Whether the account may use server sessions here at all: on for the
/// server (at either level, until the levels go) and for the account.
pub(crate) async fn permitted_any(state: &State, uid: &str) -> Result<bool, AppError> {
    Ok(permitted(state, uid, Level::PerSession).await?
        || permitted(state, uid, Level::Stored).await?)
}

/// Refused unless [`permitted_any`].
pub(crate) async fn allowed(state: &State, uid: &str) -> Result<(), AppError> {
    if permitted_any(state, uid).await? {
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
        per_session: policy.per_session,
        stored: policy.stored,
        allowed,
        key: Some(B64(state.sessions_key.public.to_vec())),
    }))
}

/// `POST /v1/server-sessions/handoff`: opens the bundle and keeps it in
/// memory for [`HANDOFF_TTL_SECS`].
pub async fn handoff(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(bundle): ApiJson<SealedBundle>,
) -> Result<Json<HandoffResponse>, AppError> {
    if bundle.user.to_string() != user.uid {
        return Err(AppError::Api(
            ErrorCode::Forbidden,
            "the bundle is for another account",
        ));
    }
    if !permitted(&state, &user.uid, bundle.level).await? {
        log(
            &state,
            &user.uid,
            bundle.host,
            bundle.level,
            "refused",
            None,
            Some("not allowed".into()),
        )
        .await?;
        return Err(AppError::Api(
            ErrorCode::ServerSessionsOff,
            "server sessions are not on for this account at that level",
        ));
    }
    let key = &state.sessions_key;
    if bundle.key != key.fingerprint {
        log(
            &state,
            &user.uid,
            bundle.host,
            bundle.level,
            "refused",
            None,
            Some("sealed to another key".into()),
        )
        .await?;
        return Err(AppError::Api(
            ErrorCode::SessionsKeyChanged,
            "the bundle is sealed to a key this server does not have",
        ));
    }
    let now = now();
    if (bundle.created - now).abs() > ss::BUNDLE_MAX_SKEW_SECS {
        return Err(AppError::bad_request(
            "the bundle is too old or from the future: check this device's clock",
        ));
    }
    if bundle.level == Level::Stored {
        return Err(AppError::bad_request(
            "a level 2 credential is kept with PUT /v1/server-sessions/stored/{host}",
        ));
    }
    let target = key.open(&bundle).map_err(|_| {
        AppError::bad_request("the bundle could not be opened (changed, or not for this server)")
    })?;
    if target.address.trim().is_empty() || target.port == 0 {
        return Err(AppError::bad_request("the bundle names no host"));
    }
    let id = Uuid::new_v4();
    let expires_at = now + HANDOFF_TTL_SECS;
    log(
        &state,
        &user.uid,
        bundle.host,
        bundle.level,
        "handoff",
        place(&target),
        None,
    )
    .await?;
    state.handoffs.insert(
        id,
        Handoff {
            user: user.uid.clone(),
            host: bundle.host,
            level: bundle.level,
            target,
            expires: expires_at,
        },
    );
    tracing::info!("server session handoff received");
    Ok(Json(HandoffResponse {
        handoff: id,
        expires_at,
    }))
}

/// `DELETE /v1/server-sessions/handoff/{id}`.
pub async fn withdraw(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = Uuid::parse_str(&id).map_err(|_| AppError::code(ErrorCode::NotFound))?;
    let h = state
        .handoffs
        .withdraw(&user.uid, id)
        .ok_or(AppError::code(ErrorCode::NotFound))?;
    log(
        &state,
        &user.uid,
        h.host,
        h.level,
        "withdrawn",
        place(&h.target),
        None,
    )
    .await?;
    Ok(Json(Empty {}))
}

/// `PUT /v1/admin/users/{id}/server-sessions`. Taking it away forgets the
/// account's handoffs at once.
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
        state.handoffs.forget_user(&id);
        state
            .live
            .end_user(&id, "an admin took server sessions away from your account");
        stored::forget_user(&state, &id).await?;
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
                "SELECT at, user_id, email, host, level, event, address, port, detail
                 FROM server_sessions_log ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = st.query_map([LOG_PAGE], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<u16>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (at, user, email, host, level, event, address, port, detail) = row?;
                out.push(LogEntry {
                    at,
                    user: Uuid::parse_str(&user).map_err(AppError::internal)?,
                    email,
                    host: Uuid::parse_str(&host).map_err(AppError::internal)?,
                    level: if level == "stored" {
                        Level::Stored
                    } else {
                        Level::PerSession
                    },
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

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::server_sessions::{Protocol, Secret};

    fn h(user: &str, expires: i64, level: Level) -> Handoff {
        Handoff {
            user: user.into(),
            host: Uuid::new_v4(),
            level,
            target: Target {
                protocol: Protocol::Ssh,
                address: "h".into(),
                port: 22,
                username: "u".into(),
                secret: Secret::None,
                known_hosts: vec![],
                jump: None,
                algorithms: vec![],
            },
            expires,
        }
    }

    #[test]
    fn handoffs_expire_are_per_user_and_capped() {
        let hs = Handoffs::default();
        let mine = Uuid::new_v4();
        hs.insert(mine, h("a", 100, Level::PerSession));
        hs.insert(Uuid::new_v4(), h("b", 200, Level::PerSession));
        // Only the owner can withdraw it.
        assert!(hs.withdraw("b", mine).is_none());
        assert!(hs.withdraw("a", mine).is_some());
        hs.insert(Uuid::new_v4(), h("a", 100, Level::PerSession));
        assert_eq!(hs.sweep(150).len(), 1);
        assert_eq!(hs.len(), 1);
        for i in 0..(MAX_PER_USER as i64 + 5) {
            hs.insert(Uuid::new_v4(), h("c", 1000 + i, Level::PerSession));
        }
        assert_eq!(hs.len(), 1 + MAX_PER_USER);
        assert_eq!(hs.forget_user("c"), MAX_PER_USER);
        assert_eq!(hs.forget_level(Level::PerSession), 1);
        assert_eq!(hs.len(), 0);
    }
}
