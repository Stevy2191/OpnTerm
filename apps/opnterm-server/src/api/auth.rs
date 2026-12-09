// SPDX-License-Identifier: AGPL-3.0-or-later
//! Prelogin, register, login, token refresh and logout.

use super::{ApiJson, AuthUser, ClientIp, State, settle};
use crate::crypto::{ACCESS_TTL, AccessClaims, hash_token, new_token};
use crate::limit::{self, Key};
use crate::{AppState, db, error::AppError, now};
use axum::Json;
use axum::extract::State as S;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use opnterm_proto::{
    AccountSetupRequest, B64, Empty, ErrorCode, KdfParamsWire, LoginName, LoginRequest,
    LoginResponse, LogoutRequest, PreloginRequest, PreloginResponse, REMEMBER_DAYS_DEFAULT,
    REMEMBER_DAYS_MAX, RefreshRequest, RegisterRequest, RememberRequest, ResumeResponse, Tokens,
    UserInfo, normalize_email,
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

/// Login challenge after a correct auth key, when TOTP is on.
pub(super) const CHALLENGE_TOTP: &str = "totp";
/// Challenge to set up TOTP before the first session, when the server requires it.
pub(super) const CHALLENGE_TOTP_SETUP: &str = "totp_setup";
/// Challenge to choose the master password, after the temporary password
/// of an account the installer made.
pub(super) const CHALLENGE_ACCOUNT_SETUP: &str = "account_setup";
const CHALLENGE_TOTP_TTL: i64 = 5 * 60;
const CHALLENGE_SETUP_TTL: i64 = 15 * 60;
/// Wrong codes after which a login challenge is used up.
pub(super) const CHALLENGE_MAX_FAILURES: i64 = 5;

/// Same bounds as `opnterm-vault`'s `KdfParams::is_sane`.
fn kdf_is_sane(k: &KdfParamsWire) -> bool {
    (1..=16).contains(&k.p)
        && k.m_kib >= 8 * k.p
        && (8..=1024 * 1024).contains(&k.m_kib)
        && (1..=20).contains(&k.t)
}

/// Checks the client-made vault fields of a registration or password change.
pub(super) fn validate_vault_fields(
    salt: &B64,
    kdf: &KdfParamsWire,
    vault_header: &B64,
) -> Result<(), AppError> {
    if salt.len() != 16 {
        return Err(AppError::bad_request("salt must be 16 bytes"));
    }
    if !kdf_is_sane(kdf) {
        return Err(AppError::bad_request("kdf parameters out of range"));
    }
    if vault_header.is_empty() || vault_header.len() > MAX_VAULT_HEADER {
        return Err(AppError::bad_request("vault_header is empty or too large"));
    }
    Ok(())
}

pub(super) fn device_name(s: &str) -> String {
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

/// The stored form of a recovery enrollment: the SHA-256 of the proof (it is
/// a 256-bit key, so a plain hash is enough) and the sealed account key.
pub(super) fn recovery_row(
    r: &opnterm_proto::RecoveryEnrollRequest,
) -> Result<(Vec<u8>, Vec<u8>), AppError> {
    if r.recovery_auth.len() != 32 {
        return Err(AppError::bad_request("recovery_auth must be 32 bytes"));
    }
    if r.sealed.len() != crate::crypto::SEALED_LEN {
        return Err(AppError::bad_request("sealed has the wrong length"));
    }
    Ok((recovery_hash(&r.recovery_auth), r.sealed.0.clone()))
}

pub(super) fn recovery_hash(proof: &B64) -> Vec<u8> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(b"opnterm recovery auth v1");
    h.update(&proof.0);
    h.finalize().to_vec()
}

pub(super) fn auth_key(b: &B64) -> Result<Zeroizing<Vec<u8>>, AppError> {
    if b.len() != 32 {
        return Err(AppError::bad_request("auth_key must be 32 bytes"));
    }
    Ok(Zeroizing::new(b.as_bytes().to_vec()))
}

/// The column and value to find an account by what it signs in with.
pub(super) fn name_column(name: &LoginName) -> (&'static str, &str) {
    match name {
        LoginName::Email(e) => ("email", e),
        LoginName::Username(u) => ("username", u),
    }
}

/// What an unknown name's decoy salt is made from: the email as before,
/// and user names apart from emails.
fn fake_salt_key(name: &LoginName) -> String {
    match name {
        LoginName::Email(e) => e.clone(),
        LoginName::Username(u) => format!("user:{u}"),
    }
}

/// Every request counts toward the per-address prelogin limit.
pub async fn prelogin(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(req): ApiJson<PreloginRequest>,
) -> Result<Json<PreloginResponse>, AppError> {
    let name = LoginName::parse(&req.email);
    let lookup = name.clone();
    let known = state
        .db
        .call(move |c| {
            limit::reserve(c, &[Key::Prelogin(ip)], now())?;
            let Some(lookup) = lookup else {
                return Ok(None);
            };
            let (column, value) = name_column(&lookup);
            Ok(c.query_row(
                &format!("SELECT kdf_salt, kdf_m, kdf_t, kdf_p FROM users WHERE {column} = ?1"),
                [value],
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
    let name = name.ok_or(AppError::bad_request("invalid email or user name"))?;
    let (salt, kdf) = match known {
        Some((salt, kdf)) => (salt, kdf),
        None => (
            state.keys.fake_salt(&fake_salt_key(&name)).to_vec(),
            DEFAULT_KDF,
        ),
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
    /// The recovery proof's hash and the sealed account key.
    recovery: Option<(Vec<u8>, Vec<u8>)>,
}

/// A bad setup or invite token: counts as a failure for the address.
fn is_token_failure(e: &AppError) -> bool {
    matches!(
        e,
        AppError::Api(ErrorCode::SetupTokenInvalid | ErrorCode::InviteInvalid, _)
    )
}

pub async fn register(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(req): ApiJson<RegisterRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    let email = normalize_email(&req.email).ok_or(AppError::bad_request("invalid email"))?;
    let key = auth_key(&req.auth_key)?;
    validate_vault_fields(&req.salt, &req.kdf, &req.vault_header)?;
    let recovery = req.recovery.as_ref().map(recovery_row).transpose()?;
    // Authorize before Argon2, so requests without a valid setup token,
    // invite or open registration cost no hashing. Nothing is consumed here;
    // the transaction below checks again.
    let (setup, invite, lookup) = (
        req.setup_token.clone(),
        req.invite_token.clone(),
        email.clone(),
    );
    state
        .db
        .call(move |c| {
            let now = now();
            limit::check(c, &[Key::Ip(ip)], now)?;
            if let Err(e) = authorize(c, setup.as_deref(), invite.as_deref(), now, false) {
                if is_token_failure(&e) {
                    limit::record(c, &[Key::Ip(ip)], now)?;
                }
                return Err(e);
            }
            email_free(c, &lookup)
        })
        .await?;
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
        recovery,
    };
    let sessions = state.sessions_key.is_some();
    let (user, started) = state
        .db
        .call(move |c| create_user(c, new, sessions, now()))
        .await?;
    if user.is_admin {
        tracing::info!("admin account created");
    } else {
        tracing::info!("account created");
    }
    Ok(Json(match started {
        Started::Session(sid, refresh) => LoginResponse::Ok(tokens(&state, user, sid, refresh)),
        Started::TotpSetup(challenge) => LoginResponse::TotpSetupRequired { challenge },
    }))
}

/// The setup token (no users yet), open registration, or an invite. Returns
/// whether the new account is the admin. With `consume`, uses up the setup
/// token or the invite.
fn authorize(
    c: &Connection,
    setup_token: Option<&str>,
    invite_token: Option<&str>,
    now: i64,
    consume: bool,
) -> Result<bool, AppError> {
    if db::user_count(c)? == 0 {
        let hash = setup_token
            .map(hash_token)
            .ok_or(AppError::code(ErrorCode::SetupTokenInvalid))?;
        let found = c
            .query_row(
                "SELECT 1 FROM setup WHERE token_hash = ?1",
                [&hash[..]],
                |_| Ok(()),
            )
            .optional()?;
        if found.is_none() {
            return Err(AppError::code(ErrorCode::SetupTokenInvalid));
        }
        if consume {
            c.execute("DELETE FROM setup", [])?;
        }
        return Ok(true);
    }
    if !db::get_setting(c, "registration_open")? {
        let hash = invite_token
            .map(hash_token)
            .ok_or(AppError::code(ErrorCode::RegistrationClosed))?;
        let sql = if consume {
            "UPDATE invites SET used = 1 WHERE token_hash = ?1 AND used = 0 AND expires > ?2"
        } else {
            "SELECT 1 FROM invites WHERE token_hash = ?1 AND used = 0 AND expires > ?2"
        };
        let n = if consume {
            c.execute(sql, params![&hash[..], now])?
        } else {
            c.query_row(sql, params![&hash[..], now], |_| Ok(()))
                .optional()?
                .map_or(0, |_| 1)
        };
        if n != 1 {
            return Err(AppError::code(ErrorCode::InviteInvalid));
        }
    }
    Ok(false)
}

fn email_free(c: &Connection, email: &str) -> Result<(), AppError> {
    let taken = c
        .query_row("SELECT 1 FROM users WHERE email = ?1", [email], |_| Ok(()))
        .optional()?;
    if taken.is_some() {
        return Err(AppError::code(ErrorCode::EmailTaken));
    }
    Ok(())
}

/// What a correct sign-up or sign-in leads to.
enum Started {
    Session(String, String),
    /// The server requires 2FA: no session until it is set up.
    TotpSetup(String),
}

/// One transaction: authorize (setup / open / invite), insert the user, start
/// a session (or a TOTP setup challenge). Any error rolls everything back, so
/// a failed sign-up does not consume the invite or the setup token.
fn create_user(
    c: &mut Connection,
    new: NewUser,
    sessions_key: bool,
    now: i64,
) -> Result<(UserInfo, Started), AppError> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let is_admin = authorize(
        &tx,
        new.setup_token.as_deref(),
        new.invite_token.as_deref(),
        now,
        true,
    )?;
    email_free(&tx, &new.email)?;
    if is_admin {
        new_server_defaults(&tx, sessions_key)?;
    }
    let server_sessions = db::get_setting(&tx, crate::sessions::NEW_ACCOUNTS_SETTING)?;
    let recovery = new.recovery;
    let id = uuid::Uuid::new_v4();
    let uid = id.to_string();
    let (recovery_hash, recovery_sealed) = recovery.clone().unzip();
    let username = db::free_username(&tx, &opnterm_proto::username_from_email(&new.email))?;
    tx.execute(
        "INSERT INTO users (id, email, auth_hash, kdf_salt, kdf_m, kdf_t, kdf_p, vault_header,
                            totp_enabled, is_admin, created, disabled, server_sessions,
                            recovery_hash, recovery_sealed, username)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, 0, ?11, ?12, ?13, ?14)",
        params![
            uid,
            new.email,
            new.auth_hash,
            new.salt,
            new.kdf.m_kib,
            new.kdf.t,
            new.kdf.p,
            new.vault_header,
            is_admin,
            now,
            server_sessions,
            recovery_hash,
            recovery_sealed,
            username
        ],
    )?;
    let started = if db::get_setting(&tx, "require_2fa")? {
        Started::TotpSetup(new_challenge(
            &tx,
            &uid,
            CHALLENGE_TOTP_SETUP,
            &new.device_name,
            now,
        )?)
    } else {
        let (sid, refresh) = start_session(&tx, &uid, &new.device_name, now)?;
        Started::Session(sid, refresh)
    };
    tx.commit()?;
    let user = UserInfo {
        id,
        email: new.email,
        is_admin,
        totp_enabled: false,
        recovery_enrolled: Some(recovery.is_some()),
        username: Some(username),
    };
    Ok((user, started))
}

/// What a new server starts with, written as its first admin account is
/// made: browser terminals on and, when the server has a sessions key, both
/// server-session levels on and new accounts allowed to use them (each host
/// still opts in to keeping its credential here). Only settings never
/// written are set, and this runs once: a server set up before keeps what
/// it has.
pub(crate) fn new_server_defaults(c: &Connection, sessions_key: bool) -> Result<(), AppError> {
    let mut on = vec!["web_client"];
    if sessions_key {
        on.extend([
            crate::sessions::PER_SESSION_SETTING,
            crate::sessions::STORED_SETTING,
            crate::sessions::NEW_ACCOUNTS_SETTING,
        ]);
    }
    for k in on {
        c.execute(
            "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, 'true')",
            [k],
        )?;
    }
    Ok(())
}

/// Insert a session and its first refresh token; returns (session id, token).
pub(super) fn start_session(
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

/// Revoke every session of `uid` except `keep`.
pub(super) fn revoke_sessions(
    c: &Connection,
    uid: &str,
    keep: Option<&str>,
) -> Result<(), AppError> {
    let keep = keep.unwrap_or("");
    c.execute(
        "DELETE FROM refresh_tokens WHERE session_id IN
             (SELECT id FROM sessions WHERE user_id = ?1 AND id != ?2)",
        [uid, keep],
    )?;
    c.execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND id != ?2",
        [uid, keep],
    )?;
    Ok(())
}

/// A new single-use challenge of `kind` for `uid`; returns the token.
pub(super) fn new_challenge(
    c: &Connection,
    uid: &str,
    kind: &str,
    device_name: &str,
    now: i64,
) -> Result<String, AppError> {
    let ttl = if kind == CHALLENGE_TOTP {
        CHALLENGE_TOTP_TTL
    } else {
        CHALLENGE_SETUP_TTL
    };
    let token = new_token();
    c.execute(
        "INSERT INTO challenges (token_hash, user_id, kind, device_name, expires, used, failures)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
        params![&hash_token(&token)[..], uid, kind, device_name, now + ttl],
    )?;
    Ok(token)
}

/// A live (unused, unexpired) challenge.
pub(super) struct Challenge {
    pub hash: [u8; 32],
    pub uid: String,
    pub device_name: String,
}

pub(super) fn find_challenge(
    c: &Connection,
    token: &str,
    kind: &str,
    now: i64,
) -> Result<Option<Challenge>, AppError> {
    let hash = hash_token(token);
    Ok(c.query_row(
        "SELECT user_id, device_name FROM challenges
         WHERE token_hash = ?1 AND kind = ?2 AND used = 0 AND expires > ?3",
        params![&hash[..], kind, now],
        |r| {
            Ok(Challenge {
                hash,
                uid: r.get(0)?,
                device_name: r.get(1)?,
            })
        },
    )
    .optional()?)
}

/// Use up a challenge; `unauthorized` if someone else just did.
pub(super) fn consume_challenge(c: &Connection, hash: &[u8; 32]) -> Result<(), AppError> {
    let n = c.execute(
        "UPDATE challenges SET used = 1 WHERE token_hash = ?1 AND used = 0",
        [&hash[..]],
    )?;
    if n != 1 {
        return Err(AppError::unauthorized());
    }
    Ok(())
}

pub(super) fn tokens(
    state: &AppState,
    user: UserInfo,
    sid: String,
    refresh_token: String,
) -> Tokens {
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
        device_unlock_secret: None,
        account_unlock: None,
    }
}

pub(super) struct UserRow {
    pub info: UserInfo,
    pub auth_hash: String,
    pub disabled: bool,
    /// Made by the installer and waiting for its first sign-in until then.
    pub pending_until: Option<i64>,
}

pub(super) fn user_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<UserRow> {
    let id: String = r.get(0)?;
    Ok(UserRow {
        info: UserInfo {
            id: uuid::Uuid::parse_str(&id).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
            })?,
            email: r.get(1)?,
            is_admin: r.get(2)?,
            totp_enabled: r.get(3)?,
            recovery_enrolled: Some(r.get(6)?),
            username: r.get(7)?,
        },
        auth_hash: r.get(4)?,
        disabled: r.get(5)?,
        pending_until: r.get(8)?,
    })
}

pub(super) const USER_COLUMNS: &str =
    "u.id, u.email, u.is_admin, u.totp_enabled, u.auth_hash, u.disabled,
     u.recovery_hash IS NOT NULL, u.username, u.pending_until";

pub(super) fn user_by_id(c: &Connection, uid: &str) -> Result<Option<UserRow>, AppError> {
    Ok(c.query_row(
        &format!("SELECT {USER_COLUMNS} FROM users u WHERE u.id = ?1"),
        [uid],
        user_from_row,
    )
    .optional()?)
}

enum LoginOutcome {
    Session(UserInfo, String, String),
    Challenge(LoginResponse),
}

pub async fn login(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(req): ApiJson<LoginRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    let key = auth_key(&req.auth_key)?;
    // An invalid name can't have an account: same path as an unknown one.
    let lookup = LoginName::parse(&req.email);
    // Limits are checked (and this attempt reserved) before any Argon2 work.
    // The account's limit is by its email, whichever name was typed.
    let (row, reserved) = state
        .db
        .call(move |c| {
            let row = match &lookup {
                Some(name) => {
                    let (column, value) = name_column(name);
                    c.query_row(
                        &format!("SELECT {USER_COLUMNS} FROM users u WHERE u.{column} = ?1"),
                        [value],
                        user_from_row,
                    )
                    .optional()?
                }
                None => None,
            };
            let mut keys = vec![Key::Ip(ip)];
            match (&row, &lookup) {
                (Some(r), _) => keys.push(Key::Account(r.info.email.clone())),
                (None, Some(name)) => keys.push(Key::Account(fake_salt_key(name))),
                (None, None) => {}
            }
            let reserved = limit::reserve(c, &keys, now())?;
            Ok((row, reserved))
        })
        .await?;
    let verdict = state
        .hasher
        .verify(key, row.as_ref().map(|r| r.auth_hash.clone()))
        .await;
    let ok = settle(&state, &reserved, verdict).await?;
    // A wrong key keeps the reserved attempts: they are the failures.
    let row = match row {
        Some(r) if ok => r,
        _ => {
            let uid = row.map(|r| r.info.id.to_string());
            state
                .db
                .call(move |c| limit::note_sign_in_failure(c, uid.as_deref(), now()))
                .await?;
            return Err(AppError::code(ErrorCode::InvalidCredentials));
        }
    };
    let device = device_name(&req.device_name);
    let held = reserved.clone();
    let outcome = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            limit::release(&tx, &reserved)?;
            // Read again: the account may have changed while Argon2 ran.
            let current = user_by_id(&tx, &row.info.id.to_string())?;
            let user = match current {
                Some(u) if u.auth_hash == row.auth_hash => u,
                _ => return Err(AppError::code(ErrorCode::InvalidCredentials)),
            };
            if user.disabled {
                tx.commit()?;
                return Err(AppError::code(ErrorCode::AccountDisabled));
            }
            let uid = user.info.id.to_string();
            // An account the installer made: its temporary password is good
            // only until it expires, and only to choose the master password.
            if let Some(until) = user.pending_until {
                if until <= now {
                    tx.commit()?;
                    return Err(AppError::code(ErrorCode::InvalidCredentials));
                }
                limit::clear_account(&tx, &user.info.email)?;
                let challenge = new_challenge(&tx, &uid, CHALLENGE_ACCOUNT_SETUP, &device, now)?;
                tx.commit()?;
                return Ok(LoginOutcome::Challenge(
                    LoginResponse::AccountSetupRequired { challenge },
                ));
            }
            let outcome = if user.info.totp_enabled {
                let challenge = new_challenge(&tx, &uid, CHALLENGE_TOTP, &device, now)?;
                LoginOutcome::Challenge(LoginResponse::TotpRequired { challenge })
            } else if db::get_setting(&tx, "require_2fa")? {
                let challenge = new_challenge(&tx, &uid, CHALLENGE_TOTP_SETUP, &device, now)?;
                LoginOutcome::Challenge(LoginResponse::TotpSetupRequired { challenge })
            } else {
                limit::clear_account(&tx, &user.info.email)?;
                let (sid, refresh) = start_session(&tx, &uid, &device, now)?;
                crate::notify::signed_in(&tx, &uid, &device)?;
                LoginOutcome::Session(user.info, sid, refresh)
            };
            tx.commit()?;
            Ok(outcome)
        })
        .await;
    let outcome = settle(&state, &held, outcome).await?;
    crate::notify::wake(&state);
    Ok(Json(match outcome {
        LoginOutcome::Session(user, sid, refresh) => {
            LoginResponse::Ok(tokens(&state, user, sid, refresh))
        }
        LoginOutcome::Challenge(r) => r,
    }))
}

/// The first sign-in of an account the installer made, after its temporary
/// password: the master password's vault replaces the temporary password,
/// the account becomes a normal one, and the sign-in goes on as after
/// registration (a session, or two-factor set-up when the server requires
/// it). The challenge is used up whatever happens next.
pub async fn account_setup(
    S(state): S<State>,
    ApiJson(req): ApiJson<AccountSetupRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    let key = auth_key(&req.auth_key)?;
    validate_vault_fields(&req.salt, &req.kdf, &req.vault_header)?;
    let recovery = req.recovery.as_ref().map(recovery_row).transpose()?;
    let challenge = req.challenge.clone();
    let found = state
        .db
        .call(move |c| find_challenge(c, &challenge, CHALLENGE_ACCOUNT_SETUP, now()))
        .await?
        .ok_or_else(AppError::unauthorized)?;
    let auth_hash = state.hasher.hash(key).await?;
    let sessions_key = state.sessions_key.is_some();
    let (salt, kdf, header) = (req.salt.0, req.kdf, req.vault_header.0);
    let (user, started) = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            consume_challenge(&tx, &found.hash)?;
            let user = user_by_id(&tx, &found.uid)?.ok_or_else(AppError::unauthorized)?;
            if user.disabled {
                tx.commit()?;
                return Err(AppError::code(ErrorCode::AccountDisabled));
            }
            match user.pending_until {
                Some(until) if until > now => {}
                _ => {
                    tx.commit()?;
                    return Err(AppError::unauthorized());
                }
            }
            let (recovery_hash, recovery_sealed) = recovery.clone().unzip();
            tx.execute(
                "UPDATE users SET auth_hash = ?2, kdf_salt = ?3, kdf_m = ?4, kdf_t = ?5,
                    kdf_p = ?6, vault_header = ?7, recovery_hash = ?8, recovery_sealed = ?9,
                    pending_until = NULL
                 WHERE id = ?1",
                params![
                    found.uid,
                    auth_hash,
                    salt,
                    kdf.m_kib,
                    kdf.t,
                    kdf.p,
                    header,
                    recovery_hash,
                    recovery_sealed
                ],
            )?;
            if user.info.is_admin {
                new_server_defaults(&tx, sessions_key)?;
            }
            let started = if db::get_setting(&tx, "require_2fa")? {
                Started::TotpSetup(new_challenge(
                    &tx,
                    &found.uid,
                    CHALLENGE_TOTP_SETUP,
                    &found.device_name,
                    now,
                )?)
            } else {
                let (sid, refresh) = start_session(&tx, &found.uid, &found.device_name, now)?;
                Started::Session(sid, refresh)
            };
            tx.commit()?;
            let mut info = user.info;
            info.recovery_enrolled = Some(recovery.is_some());
            Ok((info, started))
        })
        .await?;
    tracing::info!("account set up after its temporary password");
    Ok(Json(match started {
        Started::Session(sid, refresh) => LoginResponse::Ok(tokens(&state, user, sid, refresh)),
        Started::TotpSetup(challenge) => LoginResponse::TotpSetupRequired { challenge },
    }))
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

/// The cookie a browser keeps its resume token in (#77): a refresh token of
/// its own for the page's session, so a reload does not sign the page out.
/// `HttpOnly` (the page's scripts never see it), `SameSite=Strict` (another
/// site's requests don't carry it), sent only to [`paths::TOKEN_RESUME`],
/// and `Secure` when the server is reached over HTTPS. No `Max-Age`, so it
/// ends when the browser closes, unless "Remember me" was ticked (#78).
const RESUME_COOKIE: &str = "opnterm_resume";

/// The admin's "Remember me" period, in days (text; 0 turns it off).
pub(crate) const REMEMBER_DAYS_SETTING: &str = "remember_days";

/// How many days "Remember me" keeps a browser signed in: the admin's
/// setting, [`REMEMBER_DAYS_DEFAULT`] until one is saved.
pub(crate) fn remember_days(c: &Connection) -> Result<u32, AppError> {
    Ok(db::get_text_setting(c, REMEMBER_DAYS_SETTING)?
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(REMEMBER_DAYS_DEFAULT)
        .min(REMEMBER_DAYS_MAX))
}

/// What the resume cookie should live for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CookieLife {
    /// Until the browser closes.
    Browser,
    /// This many more seconds ("Remember me").
    Seconds(i64),
}

/// A remembered session's cookie life at `now`, or `None` once its period
/// is over. `remember_from` is `None` for a session that was not
/// remembered; `days` is the admin's period now (0: off, so the cookie ends
/// with the browser from here on).
fn remembered_life(remember_from: Option<i64>, days: u32, now: i64) -> Option<CookieLife> {
    match remember_from {
        Some(from) if days > 0 => {
            let left = from + i64::from(days) * 24 * 60 * 60 - now;
            (left > 0).then_some(CookieLife::Seconds(left))
        }
        _ => Some(CookieLife::Browser),
    }
}

fn resume_cookie(state: &AppState, token: Option<(&str, CookieLife)>) -> HeaderValue {
    // A token is URL-safe base64, so this is always a valid header value.
    HeaderValue::from_str(&cookie_text(&state.public_url, token)).expect("cookie is ASCII")
}

/// The `Set-Cookie` value: the token and how long it lives, or `None` to
/// forget the cookie.
fn cookie_text(public_url: &str, token: Option<(&str, CookieLife)>) -> String {
    let secure = if public_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let (value, age) = match token {
        Some((t, CookieLife::Browser)) => (t, String::new()),
        Some((t, CookieLife::Seconds(s))) => (t, format!("; Max-Age={s}")),
        None => ("", "; Max-Age=0".to_string()),
    };
    format!(
        "{RESUME_COOKIE}={value}; Path={}; HttpOnly; SameSite=Strict{secure}{age}",
        opnterm_proto::paths::TOKEN_RESUME
    )
}

/// The resume token the browser sent, if any.
fn resume_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, v)| *k == RESUME_COOKIE && !v.is_empty())
        .map(|(_, v)| v.to_string())
}

/// Signed in, in a browser: sets the resume cookie for this session. With
/// "Remember me" (and the admin allowing it) the cookie outlives the
/// browser for the admin's period; otherwise it ends with the browser.
pub async fn remember(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<RememberRequest>,
) -> Result<Response, AppError> {
    let sid = user.sid;
    let (token, life) = state
        .db
        .call(move |c| {
            let now = now();
            let days = remember_days(c)?;
            let from = (req.remember && days > 0).then_some(now);
            c.execute(
                "UPDATE sessions SET remember_from = ?2 WHERE id = ?1",
                params![sid, from],
            )?;
            let life = remembered_life(from, days, now).unwrap_or(CookieLife::Browser);
            Ok((issue_refresh(c, &sid, now)?, life))
        })
        .await?;
    let cookie = resume_cookie(&state, Some((&token, life)));
    Ok(([(header::SET_COOKIE, cookie)], Json(Empty {})).into_response())
}

enum ResumeOutcome {
    Ok(UserInfo, String, String, String, CookieLife),
    /// Already rotated: another tab of this browser resumed with it a
    /// moment ago, and the browser now holds the newer one.
    Rotated,
    Disabled,
    Unauthorized,
}

/// Resumes the session of the resume cookie (after a reload): new tokens
/// for the page, and the cookie rotated. Unlike a refresh token, a cookie
/// used twice does not revoke the session: tabs restored together send the
/// same cookie at once, and the cookie can't be read by a script anyway.
pub async fn resume(
    S(state): S<State>,
    headers: HeaderMap,
    ApiJson(_): ApiJson<Empty>,
) -> Result<Response, AppError> {
    let Some(token) = resume_token(&headers) else {
        return Ok(Json(ResumeResponse::Nothing).into_response());
    };
    let hash = hash_token(&token);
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
                return Ok(ResumeOutcome::Unauthorized);
            };
            if used {
                return Ok(ResumeOutcome::Rotated);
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
                return Ok(ResumeOutcome::Unauthorized);
            };
            if user.disabled {
                return Ok(ResumeOutcome::Disabled);
            }
            let from: Option<i64> = tx.query_row(
                "SELECT remember_from FROM sessions WHERE id = ?1",
                [&sid],
                |r| r.get(0),
            )?;
            let Some(life) = remembered_life(from, remember_days(&tx)?, now) else {
                // "Remember me" ran out: the session ends, and the browser
                // signs in again.
                revoke_session(&tx, &sid)?;
                tx.commit()?;
                return Ok(ResumeOutcome::Unauthorized);
            };
            tx.execute(
                "UPDATE refresh_tokens SET used = 1 WHERE token_hash = ?1",
                [&hash[..]],
            )?;
            tx.execute(
                "UPDATE sessions SET last_used = ?2 WHERE id = ?1",
                params![sid, now],
            )?;
            let refresh = issue_refresh(&tx, &sid, now)?;
            let cookie = issue_refresh(&tx, &sid, now)?;
            tx.commit()?;
            Ok(ResumeOutcome::Ok(user.info, sid, refresh, cookie, life))
        })
        .await?;
    let forget = [(header::SET_COOKIE, resume_cookie(&state, None))];
    Ok(match outcome {
        ResumeOutcome::Ok(user, sid, refresh, cookie, life) => (
            [(
                header::SET_COOKIE,
                resume_cookie(&state, Some((&cookie, life))),
            )],
            Json(ResumeResponse::Resumed(tokens(&state, user, sid, refresh))),
        )
            .into_response(),
        // The browser's cookie is newer than this one: leave it.
        ResumeOutcome::Rotated => Json(ResumeResponse::Nothing).into_response(),
        // Signing in says why.
        ResumeOutcome::Disabled | ResumeOutcome::Unauthorized => {
            (forget, Json(ResumeResponse::Nothing)).into_response()
        }
    })
}

/// Revokes the device session of the refresh token. Idempotent. Forgets
/// the browser's resume cookie too.
pub async fn logout(
    S(state): S<State>,
    ApiJson(req): ApiJson<LogoutRequest>,
) -> Result<Response, AppError> {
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
    let forget = [(header::SET_COOKIE, resume_cookie(&state, None))];
    Ok((forget, Json(Empty {})).into_response())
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
    fn resume_cookie_text() {
        let browser = Some(("abc", CookieLife::Browser));
        assert_eq!(
            cookie_text("https://opnterm.example.net/", browser),
            "opnterm_resume=abc; Path=/v1/token/resume; HttpOnly; SameSite=Strict; Secure"
        );
        assert_eq!(
            cookie_text("http://localhost/", browser),
            "opnterm_resume=abc; Path=/v1/token/resume; HttpOnly; SameSite=Strict"
        );
        assert_eq!(
            cookie_text(
                "https://opnterm.example.net/",
                Some(("abc", CookieLife::Seconds(3600)))
            ),
            "opnterm_resume=abc; Path=/v1/token/resume; HttpOnly; SameSite=Strict; Secure; \
             Max-Age=3600"
        );
        assert_eq!(
            cookie_text("https://opnterm.example.net/", None),
            "opnterm_resume=; Path=/v1/token/resume; HttpOnly; SameSite=Strict; Secure; Max-Age=0"
        );
    }

    #[test]
    fn remembered_cookie_life() {
        const DAY: i64 = 24 * 60 * 60;
        // Not remembered: ends with the browser, whatever the period.
        assert_eq!(remembered_life(None, 30, 1000), Some(CookieLife::Browser));
        // Remembered: what is left of the period.
        assert_eq!(
            remembered_life(Some(1000), 30, 1000 + DAY),
            Some(CookieLife::Seconds(29 * DAY))
        );
        // A shorter period applies to browsers already remembered.
        assert_eq!(
            remembered_life(Some(1000), 7, 1000 + DAY),
            Some(CookieLife::Seconds(6 * DAY))
        );
        // Over: the session ends.
        assert_eq!(remembered_life(Some(1000), 1, 1000 + DAY), None);
        assert_eq!(remembered_life(Some(1000), 7, 1000 + 8 * DAY), None);
        // Turned off: the cookie ends with the browser from now on.
        assert_eq!(
            remembered_life(Some(1000), 0, 1000 + 8 * DAY),
            Some(CookieLife::Browser)
        );
    }

    #[test]
    fn device_names() {
        assert_eq!(device_name("  Mac  "), "Mac");
        assert_eq!(device_name(""), "Unknown device");
        assert_eq!(device_name("a\u{0}b\nc"), "abc");
        assert_eq!(device_name(&"é".repeat(100)).chars().count(), 64);
    }
}
