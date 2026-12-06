// SPDX-License-Identifier: AGPL-3.0-or-later
//! Resetting a forgotten master password with the personal recovery key.
//!
//! - `PUT /v1/account/recovery` (signed in, with the current auth key): the
//!   client enrolls the hash of its recovery proof and the account key sealed
//!   by the recovery key.
//! - `POST /v1/recovery/start` (before sign-in): the sealed account key, or a
//!   decoy for an address without an account, so it tells nobody which
//!   addresses have one. It is useless without the 256-bit recovery key.
//! - `POST /v1/recovery/reset` (before sign-in): the recovery proof, a code
//!   when two-factor is on, and the new password's auth key and header. All
//!   sessions end.
//!
//! The server never sees the recovery key, the account key or a password.
//! A one-time code from an admin (admin recovery, `admin_recovery.rs`) opens
//! `handoff` in the start answer and then resets the same way.

use super::auth::{auth_key, recovery_hash, recovery_row, revoke_sessions, validate_vault_fields};
use super::totp::{apply_factor, totp_state, verify_factor};
use super::{ApiJson, AuthUser, ClientIp, State, settle};
use crate::limit::{self, Key};
use crate::{error::AppError, now};
use axum::Json;
use axum::extract::State as S;
use opnterm_proto::{
    AccountRecoveryRequest, B64, Empty, ErrorCode, RecoveryResetRequest, RecoveryStartRequest,
    RecoveryStartResponse, normalize_email as normalize,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Enrolls or renews the recovery check of the signed-in account. The
/// current auth key is checked first (a wrong one counts toward the lockout).
pub async fn enroll(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    user: AuthUser,
    ApiJson(req): ApiJson<AccountRecoveryRequest>,
) -> Result<Json<Empty>, AppError> {
    let current = auth_key(&req.current_auth_key)?;
    let (hash, sealed) = recovery_row(&opnterm_proto::RecoveryEnrollRequest {
        recovery_auth: req.recovery_auth,
        sealed: req.sealed,
    })?;
    let uid = user.uid.clone();
    let keys = [Key::Ip(ip), Key::Account(user.email.clone())];
    let (auth_hash, reserved) = state
        .db
        .call(move |c| {
            let reserved = limit::reserve(c, &keys, now())?;
            let h: String =
                c.query_row("SELECT auth_hash FROM users WHERE id = ?1", [&uid], |r| {
                    r.get(0)
                })?;
            Ok((h, reserved))
        })
        .await?;
    let verdict = state.hasher.verify(current, Some(auth_hash.clone())).await;
    if !settle(&state, &reserved, verdict).await? {
        return Err(AppError::code(ErrorCode::InvalidCredentials));
    }
    let uid = user.uid;
    let held = reserved.clone();
    let done = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let n = tx.execute(
                "UPDATE users SET recovery_hash = ?3, recovery_sealed = ?4
                 WHERE id = ?1 AND auth_hash = ?2",
                params![uid, auth_hash, hash, sealed],
            )?;
            if n != 1 {
                return Err(AppError::code(ErrorCode::InvalidCredentials));
            }
            limit::release(&tx, &reserved)?;
            tx.commit()?;
            Ok(())
        })
        .await;
    settle(&state, &held, done).await?;
    tracing::info!("recovery key enrolled");
    Ok(Json(Empty {}))
}

/// The account key sealed by the recovery key, or a decoy. Limited like
/// prelogin.
pub async fn start(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(req): ApiJson<RecoveryStartRequest>,
) -> Result<Json<RecoveryStartResponse>, AppError> {
    let email = normalize(&req.email).ok_or(AppError::bad_request("invalid email"))?;
    let lookup = email.clone();
    let (sealed, handoff): (Option<Vec<u8>>, Option<Vec<u8>>) = state
        .db
        .call(move |c| {
            limit::reserve(c, &[Key::Prelogin(ip)], now())?;
            let sealed = c
                .query_row(
                    "SELECT recovery_sealed FROM users
                     WHERE email = ?1 AND recovery_hash IS NOT NULL AND disabled = 0",
                    [&lookup],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            Ok((sealed, super::admin_recovery::handoff(c, &lookup)?))
        })
        .await?;
    let sealed = sealed.unwrap_or_else(|| state.keys.fake_sealed(&email));
    let handoff = handoff.unwrap_or_else(|| state.keys.fake_handoff(&email));
    Ok(Json(RecoveryStartResponse {
        sealed: B64(sealed),
        handoff: Some(B64(handoff)),
    }))
}

/// What the reset checks, read before any work.
struct Account {
    uid: String,
    recovery_hash: Option<Vec<u8>>,
    disabled: bool,
}

/// A new master password with the recovery key. A wrong proof counts toward
/// the address's and the account's lockout, like a wrong password.
pub async fn reset(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    ApiJson(req): ApiJson<RecoveryResetRequest>,
) -> Result<Json<Empty>, AppError> {
    let new_key = auth_key(&req.new_auth_key)?;
    validate_vault_fields(&req.new_salt, &req.new_kdf, &req.new_vault_header)?;
    let (_, new_sealed) = recovery_row(&opnterm_proto::RecoveryEnrollRequest {
        recovery_auth: req.recovery_auth.clone(),
        sealed: req.new_sealed.clone(),
    })?;
    let email = normalize(&req.email);
    let mut keys = vec![Key::Ip(ip)];
    if let Some(e) = &email {
        keys.push(Key::Account(e.clone()));
    }
    let lookup = email.clone();
    let (account, reserved) = state
        .db
        .call(move |c| {
            let reserved = limit::reserve(c, &keys, now())?;
            let account = match lookup {
                Some(e) => c
                    .query_row(
                        "SELECT id, recovery_hash, disabled FROM users WHERE email = ?1",
                        [&e],
                        |r| {
                            Ok(Account {
                                uid: r.get(0)?,
                                recovery_hash: r.get(1)?,
                                disabled: r.get(2)?,
                            })
                        },
                    )
                    .optional()?,
                None => None,
            };
            Ok((account, reserved))
        })
        .await?;
    let proof = recovery_hash(&req.recovery_auth);
    // Compared in constant time; an unknown address compares against nothing
    // and fails the same way.
    let account = match account {
        Some(a)
            if a.recovery_hash
                .as_deref()
                .is_some_and(|h| bool::from(h.ct_eq(&proof))) =>
        {
            a
        }
        // The reserved attempts stay: they are the failures.
        _ => return Err(AppError::code(ErrorCode::InvalidCredentials)),
    };
    let email = email.expect("an account was found by it");
    if account.disabled {
        release(&state, reserved).await;
        return Err(AppError::code(ErrorCode::AccountDisabled));
    }
    // Two-factor still applies: a recovery key alone does not take over an
    // account that has it.
    let uid = account.uid.clone();
    let ts = state.db.call(move |c| totp_state(c, &uid)).await?;
    let factor = match &ts {
        None => None,
        Some(ts) => {
            let Some(code) = req
                .totp_code
                .as_deref()
                .map(|c| Zeroizing::new(c.trim().to_string()))
            else {
                release(&state, reserved).await;
                return Err(AppError::code(ErrorCode::TwoFactorRequired));
            };
            let f = verify_factor(&state, &account.uid, ts, &code).await;
            Some(
                settle(&state, &reserved, f)
                    .await?
                    .ok_or(AppError::code(ErrorCode::TotpInvalid))?,
            )
        }
    };
    let new_hash = state.hasher.hash(new_key).await;
    let new_hash = settle(&state, &reserved, new_hash).await?;
    let held = reserved.clone();
    let uid = account.uid;
    let done = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(f) = &factor {
                apply_factor(&tx, &uid, f)?;
            }
            // Unchanged since it was checked (no concurrent reset).
            let n = tx.execute(
                "UPDATE users SET auth_hash = ?3, kdf_salt = ?4, kdf_m = ?5, kdf_t = ?6,
                     kdf_p = ?7, vault_header = ?8, recovery_sealed = ?9
                 WHERE id = ?1 AND recovery_hash = ?2",
                params![
                    uid,
                    proof,
                    new_hash,
                    req.new_salt.0,
                    req.new_kdf.m_kib,
                    req.new_kdf.t,
                    req.new_kdf.p,
                    req.new_vault_header.0,
                    new_sealed
                ],
            )?;
            if n != 1 {
                return Err(AppError::code(ErrorCode::InvalidCredentials));
            }
            revoke_sessions(&tx, &uid, None)?;
            // Passkey unlock kept the keys of the old password.
            tx.execute("DELETE FROM device_unlocks WHERE user_id = ?1", [&uid])?;
            tx.execute("DELETE FROM account_unlocks WHERE id = ?1", [&uid])?;
            tx.execute("UPDATE challenges SET used = 1 WHERE user_id = ?1", [&uid])?;
            // A code an admin made is used up by any reset.
            super::admin_recovery::used(&tx, &uid)?;
            limit::release(&tx, &reserved)?;
            limit::clear_account(&tx, &email)?;
            tx.commit()?;
            Ok(())
        })
        .await;
    settle(&state, &held, done).await?;
    tracing::info!("master password reset with the recovery key; all sessions ended");
    Ok(Json(Empty {}))
}

/// The proof was right; the request stopped for another reason.
async fn release(state: &State, reserved: Vec<i64>) {
    if let Err(e) = state.db.call(move |c| limit::release(c, &reserved)).await {
        tracing::warn!("could not release reserved attempts: {e}");
    }
}
