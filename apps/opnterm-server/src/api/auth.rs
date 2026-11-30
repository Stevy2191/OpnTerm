// SPDX-License-Identifier: AGPL-3.0-or-later
//! Prelogin, register, login, token refresh and logout.

use super::{ApiJson, State};
use crate::crypto::{ACCESS_TTL, AccessClaims, hash_token, new_token};
use crate::{AppState, db, error::AppError, now};
use axum::Json;
use axum::extract::State as S;
use opnterm_proto::{
    B64, Empty, ErrorCode, KdfParamsWire, LoginRequest, LoginResponse, LogoutRequest,
    PreloginRequest, PreloginResponse, RefreshRequest, RegisterRequest, Tokens, UserInfo,
    normalize_email,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use zeroize::Zeroizing;

/// KDF params returned for unknown emails: the client default.
const DEFAULT_KDF: KdfParamsWire = KdfParamsWire {
    m_kib: 65536,
    t: 3,
    p: 1,
};
const MAX_VAULT_HEADER: usize = 64 * 1024;
const MAX_DEVICE_NAME: usize = 64;

/// Same bounds as `opnterm-vault`'s `KdfParams::is_sane`.
fn kdf_is_sane(k: &KdfParamsWire) -> bool {
    (1..=16).contains(&k.p)
        && k.m_kib >= 8 * k.p
        && (8..=1024 * 1024).contains(&k.m_kib)
        && (1..=20).contains(&k.t)
}

fn device_name(s: &str) -> String {
    let name: String = s
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_DEVICE_NAME)
        .collect();
    let name = name.trim().to_string();
    if name.is_empty() {
        "Unknown device".into()
    } else {
        name
    }
}

fn auth_key(b: &B64) -> Result<Zeroizing<Vec<u8>>, AppError> {
    if b.len() != 32 {
        return Err(AppError::bad_request("auth_key must be 32 bytes"));
    }
    Ok(Zeroizing::new(b.as_bytes().to_vec()))
}

pub async fn prelogin(
    S(state): S<State>,
    ApiJson(req): ApiJson<PreloginRequest>,
) -> Result<Json<PreloginResponse>, AppError> {
    let email = normalize_email(&req.email).ok_or(AppError::bad_request("invalid email"))?;
    let lookup = email.clone();
    let known = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT kdf_salt, kdf_m, kdf_t, kdf_p FROM users WHERE email = ?1",
                [&lookup],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        KdfParamsWire {
                            m_kib: r.get(1)?,
                            t: r.get(2)?,
                            p: r.get(3)?,
                        },
                    ))
                },
            )
            .optional()?)
        })
        .await?;
    let (salt, kdf) = match known {
        Some((salt, kdf)) => (salt, kdf),
        None => (state.keys.fake_salt(&email).to_vec(), DEFAULT_KDF),
    };
    Ok(Json(PreloginResponse {
        salt: B64(salt),
        kdf,
    }))
}

struct NewUser {
    email: String,
    auth_hash: String,
    salt: Vec<u8>,
    kdf: KdfParamsWire,
    vault_header: Vec<u8>,
    setup_token: Option<String>,
    invite_token: Option<String>,
    device_name: String,
}

pub async fn register(
    S(state): S<State>,
    ApiJson(req): ApiJson<RegisterRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    let email = normalize_email(&req.email).ok_or(AppError::bad_request("invalid email"))?;
    let key = auth_key(&req.auth_key)?;
    if req.salt.len() != 16 {
        return Err(AppError::bad_request("salt must be 16 bytes"));
    }
    if !kdf_is_sane(&req.kdf) {
        return Err(AppError::bad_request("kdf parameters out of range"));
    }
    if req.vault_header.is_empty() || req.vault_header.len() > MAX_VAULT_HEADER {
        return Err(AppError::bad_request("vault_header is empty or too large"));
    }
    let auth_hash = state.hasher.hash(key).await?;
    let new = NewUser {
        email,
        auth_hash,
        salt: req.salt.0,
        kdf: req.kdf,
        vault_header: req.vault_header.0,
        setup_token: req.setup_token,
        invite_token: req.invite_token,
        device_name: device_name(&req.device_name),
    };
    let (user, sid, refresh) = state.db.call(move |c| create_user(c, new, now())).await?;
    if user.is_admin {
        tracing::info!("admin account created");
    } else {
        tracing::info!("account created");
    }
    Ok(Json(LoginResponse::Ok(tokens(&state, user, sid, refresh))))
}

/// One transaction: authorize (setup / open / invite), insert the user, start
/// a session. Any error rolls everything back, so a failed sign-up does not
/// consume the invite or the setup token.
fn create_user(
    c: &mut Connection,
    new: NewUser,
    now: i64,
) -> Result<(UserInfo, String, String), AppError> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let is_admin = if db::user_count(&tx)? == 0 {
        let hash = new
            .setup_token
            .as_deref()
            .map(hash_token)
            .ok_or(AppError::code(ErrorCode::SetupTokenInvalid))?;
        let found = tx
            .query_row(
                "SELECT 1 FROM setup WHERE token_hash = ?1",
                [&hash[..]],
                |_| Ok(()),
            )
            .optional()?;
        if found.is_none() {
            return Err(AppError::code(ErrorCode::SetupTokenInvalid));
        }
        tx.execute("DELETE FROM setup", [])?;
        true
    } else {
        if !db::get_setting(&tx, "registration_open")? {
            let hash = new
                .invite_token
                .as_deref()
                .map(hash_token)
                .ok_or(AppError::code(ErrorCode::RegistrationClosed))?;
            let n = tx.execute(
                "UPDATE invites SET used = 1 WHERE token_hash = ?1 AND used = 0 AND expires > ?2",
                params![&hash[..], now],
            )?;
            if n != 1 {
                return Err(AppError::code(ErrorCode::InviteInvalid));
            }
        }
        false
    };
    let taken = tx
        .query_row("SELECT 1 FROM users WHERE email = ?1", [&new.email], |_| {
            Ok(())
        })
        .optional()?;
    if taken.is_some() {
        return Err(AppError::code(ErrorCode::EmailTaken));
    }
    let id = uuid::Uuid::new_v4();
    tx.execute(
        "INSERT INTO users (id, email, auth_hash, kdf_salt, kdf_m, kdf_t, kdf_p, vault_header,
                            totp_enabled, is_admin, created, disabled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, 0)",
        params![
            id.to_string(),
            new.email,
            new.auth_hash,
            new.salt,
            new.kdf.m_kib,
            new.kdf.t,
            new.kdf.p,
            new.vault_header,
            is_admin,
            now
        ],
    )?;
    let (sid, refresh) = start_session(&tx, &id.to_string(), &new.device_name, now)?;
    tx.commit()?;
    let user = UserInfo {
        id,
        email: new.email,
        is_admin,
        totp_enabled: false,
    };
    Ok((user, sid, refresh))
}

/// Insert a session and its first refresh token; returns (session id, token).
fn start_session(
    c: &Connection,
    uid: &str,
    device_name: &str,
    now: i64,
) -> Result<(String, String), AppError> {
    let sid = uuid::Uuid::new_v4().to_string();
    c.execute(
        "INSERT INTO sessions (id, user_id, device_name, created, last_used) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![sid, uid, device_name, now],
    )?;
    let refresh = issue_refresh(c, &sid, now)?;
    Ok((sid, refresh))
}

fn issue_refresh(c: &Connection, sid: &str, now: i64) -> Result<String, AppError> {
    let token = new_token();
    c.execute(
        "INSERT INTO refresh_tokens (token_hash, session_id, used, created) VALUES (?1, ?2, 0, ?3)",
        params![&hash_token(&token)[..], sid, now],
    )?;
    Ok(token)
}

fn revoke_session(c: &Connection, sid: &str) -> Result<(), AppError> {
    c.execute("DELETE FROM refresh_tokens WHERE session_id = ?1", [sid])?;
    c.execute("DELETE FROM sessions WHERE id = ?1", [sid])?;
    Ok(())
}

fn tokens(state: &AppState, user: UserInfo, sid: String, refresh_token: String) -> Tokens {
    let access_token = state.keys.sign_access(&AccessClaims {
        sid,
        uid: user.id.to_string(),
        exp: now() + ACCESS_TTL as i64,
    });
    Tokens {
        access_token,
        access_expires_in: ACCESS_TTL,
        refresh_token,
        user,
    }
}

struct UserRow {
    info: UserInfo,
    auth_hash: String,
    disabled: bool,
}

fn user_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<UserRow> {
    let id: String = r.get(0)?;
    Ok(UserRow {
        info: UserInfo {
            id: uuid::Uuid::parse_str(&id).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
            })?,
            email: r.get(1)?,
            is_admin: r.get(2)?,
            totp_enabled: r.get(3)?,
        },
        auth_hash: r.get(4)?,
        disabled: r.get(5)?,
    })
}

const USER_COLUMNS: &str = "u.id, u.email, u.is_admin, u.totp_enabled, u.auth_hash, u.disabled";

pub async fn login(
    S(state): S<State>,
    ApiJson(req): ApiJson<LoginRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    let key = auth_key(&req.auth_key)?;
    // An invalid email can't have an account: same path as an unknown one.
    let email = normalize_email(&req.email);
    let row = match email {
        Some(email) => {
            state
                .db
                .call(move |c| {
                    Ok(c.query_row(
                        &format!("SELECT {USER_COLUMNS} FROM users u WHERE u.email = ?1"),
                        [&email],
                        user_from_row,
                    )
                    .optional()?)
                })
                .await?
        }
        None => None,
    };
    let ok = state
        .hasher
        .verify(key, row.as_ref().map(|r| r.auth_hash.clone()))
        .await?;
    let row = match row {
        Some(r) if ok => r,
        _ => return Err(AppError::code(ErrorCode::InvalidCredentials)),
    };
    if row.disabled {
        return Err(AppError::code(ErrorCode::AccountDisabled));
    }
    let uid = row.info.id.to_string();
    let device = device_name(&req.device_name);
    let (sid, refresh) = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let r = start_session(&tx, &uid, &device, now())?;
            tx.commit()?;
            Ok(r)
        })
        .await?;
    Ok(Json(LoginResponse::Ok(tokens(
        &state, row.info, sid, refresh,
    ))))
}

enum RefreshOutcome {
    Ok(UserInfo, String, String),
    Disabled,
    Unauthorized,
}

pub async fn refresh(
    S(state): S<State>,
    ApiJson(req): ApiJson<RefreshRequest>,
) -> Result<Json<Tokens>, AppError> {
    let hash = hash_token(&req.refresh_token);
    let outcome = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let found = tx
                .query_row(
                    "SELECT session_id, used FROM refresh_tokens WHERE token_hash = ?1",
                    [&hash[..]],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
                )
                .optional()?;
            let Some((sid, used)) = found else {
                return Ok(RefreshOutcome::Unauthorized);
            };
            if used {
                // Reuse of a rotated token: someone else may hold the newer
                // one. Revoke the whole session.
                revoke_session(&tx, &sid)?;
                tx.commit()?;
                tracing::warn!("refresh token reuse detected; session revoked");
                return Ok(RefreshOutcome::Unauthorized);
            }
            let user = tx
                .query_row(
                    &format!(
                        "SELECT {USER_COLUMNS} FROM sessions s JOIN users u ON u.id = s.user_id
                         WHERE s.id = ?1"
                    ),
                    [&sid],
                    user_from_row,
                )
                .optional()?;
            let Some(user) = user else {
                return Ok(RefreshOutcome::Unauthorized);
            };
            if user.disabled {
                return Ok(RefreshOutcome::Disabled);
            }
            tx.execute(
                "UPDATE refresh_tokens SET used = 1 WHERE token_hash = ?1",
                [&hash[..]],
            )?;
            tx.execute(
                "UPDATE sessions SET last_used = ?2 WHERE id = ?1",
                params![sid, now],
            )?;
            let token = issue_refresh(&tx, &sid, now)?;
            tx.commit()?;
            Ok(RefreshOutcome::Ok(user.info, sid, token))
        })
        .await?;
    match outcome {
        RefreshOutcome::Ok(user, sid, token) => Ok(Json(tokens(&state, user, sid, token))),
        RefreshOutcome::Disabled => Err(AppError::code(ErrorCode::AccountDisabled)),
        RefreshOutcome::Unauthorized => Err(AppError::unauthorized()),
    }
}

/// Revokes the device session of the refresh token. Idempotent.
pub async fn logout(
    S(state): S<State>,
    ApiJson(req): ApiJson<LogoutRequest>,
) -> Result<Json<Empty>, AppError> {
    let hash = hash_token(&req.refresh_token);
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let sid: Option<String> = tx
                .query_row(
                    "SELECT session_id FROM refresh_tokens WHERE token_hash = ?1",
                    [&hash[..]],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(sid) = sid {
                revoke_session(&tx, &sid)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kdf_bounds_match_vault() {
        let k = |m_kib, t, p| KdfParamsWire { m_kib, t, p };
        assert!(kdf_is_sane(&k(65536, 3, 1)));
        assert!(kdf_is_sane(&k(8, 1, 1)));
        assert!(kdf_is_sane(&k(1024 * 1024, 20, 16)));
        assert!(!kdf_is_sane(&k(7, 1, 1)));
        assert!(!kdf_is_sane(&k(16, 1, 4)));
        assert!(!kdf_is_sane(&k(1024 * 1024 + 1, 1, 1)));
        assert!(!kdf_is_sane(&k(64, 0, 1)));
        assert!(!kdf_is_sane(&k(64, 21, 1)));
        assert!(!kdf_is_sane(&k(64, 1, 0)));
        assert!(!kdf_is_sane(&k(1024, 1, 17)));
    }

    #[test]
    fn device_names() {
        assert_eq!(device_name("  Mac  "), "Mac");
        assert_eq!(device_name(""), "Unknown device");
        assert_eq!(device_name("a\u{0}b\nc"), "abc");
        assert_eq!(device_name(&"é".repeat(100)).chars().count(), 64);
    }
}
