// SPDX-License-Identifier: AGPL-3.0-or-later
//! Two-factor: `POST /v1/login/totp` and `/v1/account/totp/setup|confirm|disable`.

use super::auth::{
    CHALLENGE_MAX_FAILURES, CHALLENGE_TOTP, CHALLENGE_TOTP_SETUP, Challenge, auth_key,
    consume_challenge, find_challenge, start_session, tokens, user_by_id,
};
use super::{ApiJson, AuthUser, ClientIp, State, bearer_user, settle};
use crate::crypto::random_bytes;
use crate::limit::{self, Key};
use crate::{db, error::AppError, now, totp};
use axum::Json;
use axum::extract::State as S;
use axum::http::HeaderMap;
use opnterm_proto::{
    Empty, ErrorCode, LoginResponse, TotpConfirmRequest, TotpConfirmResponse, TotpDisableRequest,
    TotpLoginRequest, TotpSetupRequest, TotpSetupResponse, UserInfo,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Recovery code rows: salt (16) || Argon2id(code, salt) (32).
const RECOVERY_SALT_LEN: usize = 16;
const RECOVERY_ROW_LEN: usize = RECOVERY_SALT_LEN + 32;

/// A verified second factor, applied to the database only on success.
pub(super) enum Factor {
    /// The matched time step (stored for replay protection).
    Totp(i64),
    /// The rowid of the matched, unused recovery code.
    Recovery(i64),
}

/// What is needed to check a user's second factor.
pub(super) struct TotpState {
    sealed: Vec<u8>,
    last_step: Option<i64>,
}

pub(super) fn totp_state(c: &Connection, uid: &str) -> Result<Option<TotpState>, AppError> {
    let row: Option<(bool, Option<Vec<u8>>, Option<i64>)> = c
        .query_row(
            "SELECT totp_enabled, totp_secret, totp_last_step FROM users WHERE id = ?1",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(match row {
        Some((true, Some(sealed), last_step)) => Some(TotpState { sealed, last_step }),
        _ => None,
    })
}

/// Check a TOTP code (±1 step, newer than the last accepted one) or an unused
/// recovery code. Nothing is written here.
pub(super) async fn verify_factor(
    state: &State,
    uid: &str,
    ts: &TotpState,
    code: &str,
) -> Result<Option<Factor>, AppError> {
    if totp::is_totp_code(code) {
        let secret = totp::unseal(&state.keys.totp_seal, uid, &ts.sealed)?;
        return Ok(totp::check(&secret, code, ts.last_step, now()).map(Factor::Totp));
    }
    let Some(typed) = totp::normalize_recovery(code) else {
        return Ok(None);
    };
    let owner = uid.to_string();
    let rows: Vec<(i64, Vec<u8>)> = state
        .db
        .call(move |c| {
            Ok(c.prepare(
                "SELECT rowid, code_hash FROM recovery_codes WHERE user_id = ?1 AND used = 0",
            )?
            .query_map([&owner], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?)
        })
        .await?;
    // All of a user's codes normally share one salt: one Argon2 run per salt.
    let mut salts: Vec<[u8; RECOVERY_SALT_LEN]> = Vec::new();
    for (_, h) in &rows {
        if h.len() == RECOVERY_ROW_LEN {
            let salt: [u8; RECOVERY_SALT_LEN] = h[..RECOVERY_SALT_LEN].try_into().expect("16");
            if !salts.contains(&salt) {
                salts.push(salt);
            }
        }
    }
    let mut found = None;
    for salt in salts {
        let input = Zeroizing::new(typed.as_bytes().to_vec());
        let hash = state.hasher.derive_many(vec![input], salt).await?;
        for (id, h) in &rows {
            // Compare against every row, in constant time per row.
            let matches = h.len() == RECOVERY_ROW_LEN
                && h[..RECOVERY_SALT_LEN] == salt
                && bool::from(h[RECOVERY_SALT_LEN..].ct_eq(&hash[0][..]));
            if matches && found.is_none() {
                found = Some(*id);
            }
        }
    }
    Ok(found.map(Factor::Recovery))
}

/// Record a verified factor; `totp_invalid` if a concurrent request used the
/// same step or code first.
pub(super) fn apply_factor(c: &Connection, uid: &str, f: &Factor) -> Result<(), AppError> {
    let n = match f {
        Factor::Totp(step) => c.execute(
            "UPDATE users SET totp_last_step = ?2
             WHERE id = ?1 AND (totp_last_step IS NULL OR totp_last_step < ?2)",
            params![uid, step],
        )?,
        Factor::Recovery(id) => c.execute(
            "UPDATE recovery_codes SET used = 1 WHERE rowid = ?1 AND user_id = ?2 AND used = 0",
            params![id, uid],
        )?,
    };
    if n != 1 {
        return Err(AppError::code(ErrorCode::TotpInvalid));
    }
    if matches!(f, Factor::Recovery(_)) {
        tracing::info!("recovery code used");
    }
    Ok(())
}

/// `POST /v1/login/totp`: the second step of a sign-in.
pub async fn login_totp(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(req): ApiJson<TotpLoginRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    let code = Zeroizing::new(req.code);
    let token = req.challenge;
    let (ch, user, ts, reserved) = state
        .db
        .call(move |c| {
            let now = now();
            let ch = find_challenge(c, &token, CHALLENGE_TOTP, now)?
                .ok_or_else(AppError::unauthorized)?;
            let user = user_by_id(c, &ch.uid)?.ok_or_else(AppError::unauthorized)?;
            if user.disabled {
                return Err(AppError::code(ErrorCode::AccountDisabled));
            }
            // TOTP was turned off since the password step: sign in again.
            let ts = totp_state(c, &ch.uid)?.ok_or_else(AppError::unauthorized)?;
            let keys = [Key::Ip(ip), Key::Account(user.info.email.clone())];
            let reserved = limit::reserve(c, &keys, now)?;
            Ok((ch, user, ts, reserved))
        })
        .await?;
    let factor = verify_factor(&state, &ch.uid, &ts, &code).await;
    let Some(factor) = settle(&state, &reserved, factor).await? else {
        let hash = ch.hash;
        let uid = ch.uid.clone();
        state
            .db
            .call(move |c| {
                limit::note_sign_in_failure(c, Some(&uid), crate::now())?;
                c.execute(
                    "UPDATE challenges SET failures = failures + 1,
                         used = CASE WHEN failures + 1 >= ?2 THEN 1 ELSE used END
                     WHERE token_hash = ?1",
                    params![&hash[..], CHALLENGE_MAX_FAILURES],
                )?;
                Ok(())
            })
            .await?;
        return Err(AppError::code(ErrorCode::TotpInvalid));
    };
    let email = user.info.email.clone();
    let held = reserved.clone();
    let session = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            apply_factor(&tx, &ch.uid, &factor)?;
            consume_challenge(&tx, &ch.hash)?;
            limit::release(&tx, &reserved)?;
            limit::clear_account(&tx, &email)?;
            let r = start_session(&tx, &ch.uid, &ch.device_name, now)?;
            crate::notify::signed_in(&tx, &ch.uid, &ch.device_name)?;
            tx.commit()?;
            Ok(r)
        })
        .await;
    let (sid, refresh) = settle(&state, &held, session).await?;
    crate::notify::wake(&state);
    Ok(Json(LoginResponse::Ok(tokens(
        &state, user.info, sid, refresh,
    ))))
}

/// Who is setting up TOTP: a signed-in user, or one holding a setup challenge.
struct Who {
    user: UserInfo,
    challenge: Option<Challenge>,
}

async fn resolve(
    state: &State,
    headers: &HeaderMap,
    challenge: Option<String>,
) -> Result<Who, AppError> {
    match challenge {
        Some(token) => {
            state
                .db
                .call(move |c| {
                    let ch = find_challenge(c, &token, CHALLENGE_TOTP_SETUP, now())?
                        .ok_or_else(AppError::unauthorized)?;
                    let user = user_by_id(c, &ch.uid)?.ok_or_else(AppError::unauthorized)?;
                    if user.disabled {
                        return Err(AppError::code(ErrorCode::AccountDisabled));
                    }
                    Ok(Who {
                        user: user.info,
                        challenge: Some(ch),
                    })
                })
                .await
        }
        None => {
            let auth = bearer_user(state, headers).await?;
            let uid = auth.uid.clone();
            let user = state
                .db
                .call(move |c| user_by_id(c, &uid)?.ok_or_else(AppError::unauthorized))
                .await?;
            Ok(Who {
                user: user.info,
                challenge: None,
            })
        }
    }
}

/// `POST /v1/account/totp/setup`: a new pending secret (replacing any earlier
/// one), sealed at rest until confirmed.
///
/// With a bearer token the request must also carry the current auth key
/// (checked with Argon2, counted toward the lockout like a password change),
/// so a stolen access token alone can't enroll an attacker's secret. A setup
/// challenge needs no key: it was issued for a fresh, correct one.
pub async fn setup(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    ApiJson(req): ApiJson<TotpSetupRequest>,
) -> Result<Json<TotpSetupResponse>, AppError> {
    let via_bearer = req.challenge.is_none();
    let who = resolve(&state, &headers, req.challenge).await?;
    let uid = who.user.id.to_string();
    let mut reserved = Vec::new();
    if via_bearer {
        let key = req
            .current_auth_key
            .as_ref()
            .ok_or(AppError::code(ErrorCode::InvalidCredentials))?;
        let key = auth_key(key)?;
        let keys = [Key::Ip(ip), Key::Account(who.user.email.clone())];
        let lookup = uid.clone();
        let (auth_hash, ids) = state
            .db
            .call(move |c| {
                let ids = limit::reserve(c, &keys, now())?;
                let hash: String = c.query_row(
                    "SELECT auth_hash FROM users WHERE id = ?1",
                    [&lookup],
                    |r| r.get(0),
                )?;
                Ok((hash, ids))
            })
            .await?;
        reserved = ids;
        let verdict = state.hasher.verify(key, Some(auth_hash)).await;
        if !settle(&state, &reserved, verdict).await? {
            return Err(AppError::code(ErrorCode::InvalidCredentials));
        }
    }
    let secret = totp::new_secret();
    let sealed = totp::seal(&state.keys.totp_seal, &uid, secret.as_ref());
    let held = reserved.clone();
    let n = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let n = tx.execute(
                "UPDATE users SET totp_pending = ?2 WHERE id = ?1 AND totp_enabled = 0",
                params![uid, sealed],
            )?;
            // A correct key is not a failure, whatever the outcome.
            limit::release(&tx, &reserved)?;
            tx.commit()?;
            Ok(n)
        })
        .await;
    let n = settle(&state, &held, n).await?;
    if n != 1 {
        return Err(AppError::bad_request("two-factor is already on"));
    }
    Ok(Json(totp::setup_response(
        secret.as_ref(),
        &who.user.email,
    )?))
}

/// `POST /v1/account/totp/confirm`: a code from the pending secret turns TOTP
/// on and returns 10 new recovery codes, once. Via a setup challenge it also
/// starts the session.
pub async fn confirm(
    S(state): S<State>,
    headers: HeaderMap,
    ApiJson(req): ApiJson<TotpConfirmRequest>,
) -> Result<Json<TotpConfirmResponse>, AppError> {
    let code = Zeroizing::new(req.code);
    let who = resolve(&state, &headers, req.challenge).await?;
    let uid = who.user.id.to_string();
    let lookup = uid.clone();
    let pending: Option<Vec<u8>> = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT totp_pending FROM users WHERE id = ?1 AND totp_enabled = 0",
                [&lookup],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
        })
        .await?;
    let pending = pending.ok_or(AppError::bad_request("set up two-factor first"))?;
    let secret = totp::unseal(&state.keys.totp_seal, &uid, &pending)?;
    let step =
        totp::check(&secret, &code, None, now()).ok_or(AppError::code(ErrorCode::TotpInvalid))?;
    drop(secret);

    let codes = totp::new_recovery_codes();
    let salt = random_bytes::<RECOVERY_SALT_LEN>();
    let inputs = codes
        .iter()
        .map(|c| {
            let n = totp::normalize_recovery(c).expect("generated codes are valid");
            Zeroizing::new(n.as_bytes().to_vec())
        })
        .collect();
    let hashes = state.hasher.derive_many(inputs, salt).await?;
    let rows: Vec<Vec<u8>> = hashes
        .iter()
        .map(|h| [&salt[..], &h[..]].concat())
        .collect();

    let mut user = who.user;
    let challenge = who.challenge;
    let email = user.email.clone();
    let session = state
        .db
        .call(move |c| {
            let now = now();
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Only the secret that was checked: a concurrent setup may have
            // replaced it.
            let n = tx.execute(
                "UPDATE users SET totp_secret = totp_pending, totp_pending = NULL,
                     totp_enabled = 1, totp_last_step = ?3
                 WHERE id = ?1 AND totp_enabled = 0 AND totp_pending = ?2",
                params![uid, pending, step],
            )?;
            if n != 1 {
                return Err(AppError::bad_request("set up two-factor again"));
            }
            tx.execute("DELETE FROM recovery_codes WHERE user_id = ?1", [&uid])?;
            for row in &rows {
                tx.execute(
                    "INSERT INTO recovery_codes (user_id, code_hash, used) VALUES (?1, ?2, 0)",
                    params![uid, row],
                )?;
            }
            let session = match &challenge {
                Some(ch) => {
                    consume_challenge(&tx, &ch.hash)?;
                    limit::clear_account(&tx, &email)?;
                    crate::notify::signed_in(&tx, &uid, &ch.device_name)?;
                    Some(start_session(&tx, &uid, &ch.device_name, now)?)
                }
                None => None,
            };
            tx.commit()?;
            Ok(session)
        })
        .await?;
    tracing::info!("two-factor enabled");
    crate::notify::event(
        &state,
        &user.id.to_string(),
        opnterm_proto::notify::Kind::TwoFactor,
        "Two-factor was turned on for your OpnTerm account".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    user.totp_enabled = true;
    let tokens = session.map(|(sid, refresh)| tokens(&state, user, sid, refresh));
    Ok(Json(TotpConfirmResponse {
        recovery_codes: codes.iter().map(|c| c.to_string()).collect(),
        tokens,
    }))
}

/// `POST /v1/account/totp/disable`: needs the current auth key and a TOTP or
/// recovery code; refused while the server requires 2FA.
pub async fn disable(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    user: AuthUser,
    ApiJson(req): ApiJson<TotpDisableRequest>,
) -> Result<Json<Empty>, AppError> {
    let key = auth_key(&req.current_auth_key)?;
    let code = Zeroizing::new(req.code);
    let who = user.uid.clone();
    let uid = user.uid.clone();
    let keys = [Key::Ip(ip), Key::Account(user.email.clone())];
    let (auth_hash, ts, reserved) = state
        .db
        .call(move |c| {
            if db::get_setting(c, "require_2fa")? {
                return Err(AppError::code(ErrorCode::TwoFactorRequired));
            }
            // The app matches this exact text (crates/opnterm-sync/src/account.rs,
            // `disable_two_factor`); tests/api.rs pins it.
            let ts = totp_state(c, &uid)?.ok_or(AppError::bad_request("two-factor is not on"))?;
            let reserved = limit::reserve(c, &keys, now())?;
            let hash: String =
                c.query_row("SELECT auth_hash FROM users WHERE id = ?1", [&uid], |r| {
                    r.get(0)
                })?;
            Ok((hash, ts, reserved))
        })
        .await?;
    let verdict = state.hasher.verify(key, Some(auth_hash.clone())).await;
    if !settle(&state, &reserved, verdict).await? {
        return Err(AppError::code(ErrorCode::InvalidCredentials));
    }
    let factor = verify_factor(&state, &user.uid, &ts, &code).await;
    let factor = settle(&state, &reserved, factor)
        .await?
        .ok_or(AppError::code(ErrorCode::TotpInvalid))?;
    let (uid, email) = (user.uid, user.email);
    let held = reserved.clone();
    let done = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            apply_factor(&tx, &uid, &factor)?;
            if db::get_setting(&tx, "require_2fa")? {
                return Err(AppError::code(ErrorCode::TwoFactorRequired));
            }
            let n = tx.execute(
                "UPDATE users SET totp_enabled = 0, totp_secret = NULL, totp_pending = NULL,
                     totp_last_step = NULL
                 WHERE id = ?1 AND auth_hash = ?2",
                params![uid, auth_hash],
            )?;
            if n != 1 {
                return Err(AppError::code(ErrorCode::InvalidCredentials));
            }
            tx.execute("DELETE FROM recovery_codes WHERE user_id = ?1", [&uid])?;
            limit::release(&tx, &reserved)?;
            limit::clear_account(&tx, &email)?;
            tx.commit()?;
            Ok(())
        })
        .await;
    settle(&state, &held, done).await?;
    tracing::info!("two-factor disabled");
    crate::notify::event(
        &state,
        &who,
        opnterm_proto::notify::Kind::TwoFactor,
        "Two-factor was turned off for your OpnTerm account".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    Ok(Json(Empty {}))
}
