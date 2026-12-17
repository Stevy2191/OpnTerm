// SPDX-License-Identifier: AGPL-3.0-or-later
//! Account endpoints: `GET /v1/account/vault`, `POST /v1/account/password`,
//! and `GET`/`PUT /v1/account/preferences` (the web page's own settings).

use super::auth::{auth_key, revoke_sessions, validate_vault_fields};
use super::{ApiJson, AuthUser, ClientIp, State, settle};
use crate::limit::{self, Key};
use crate::{error::AppError, now};
use axum::Json;
use axum::extract::State as S;
use opnterm_proto::{
    AccountPreferences, B64, ChangePasswordRequest, Empty, ErrorCode, KdfParamsWire,
    UsernameRequest, VaultResponse, known_signin_animation, normalize_username,
};
use rusqlite::OptionalExtension;
use rusqlite::{TransactionBehavior, params};

/// `PUT /v1/account/username`: a new user name for this account (signing
/// in with the email still works). One another account has is refused.
pub async fn set_username(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<UsernameRequest>,
) -> Result<Json<Empty>, AppError> {
    let name = normalize_username(&req.username).ok_or(AppError::bad_request(
        "a user name is 1 to 32 letters, digits, dots, dashes or underscores, starting with a letter or a digit",
    ))?;
    let uid = user.uid;
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let other = tx
                .query_row(
                    "SELECT 1 FROM users WHERE username = ?1 AND id != ?2",
                    params![name, uid],
                    |_| Ok(()),
                )
                .optional()?;
            if other.is_some() {
                return Err(AppError::code(ErrorCode::UsernameTaken));
            }
            tx.execute(
                "UPDATE users SET username = ?2 WHERE id = ?1",
                params![uid, name],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(Json(Empty {}))
}

pub async fn vault(S(state): S<State>, user: AuthUser) -> Result<Json<VaultResponse>, AppError> {
    let uid = user.uid;
    let v = state
        .db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT vault_header, kdf_salt, kdf_m, kdf_t, kdf_p FROM users WHERE id = ?1",
                [&uid],
                |r| {
                    Ok(VaultResponse {
                        vault_header: B64(r.get(0)?),
                        salt: B64(r.get(1)?),
                        kdf: KdfParamsWire {
                            m_kib: r.get(2)?,
                            t: r.get(3)?,
                            p: r.get(4)?,
                        },
                    })
                },
            )?)
        })
        .await?;
    Ok(Json(v))
}

/// New auth key, KDF salt/params and vault header in one transaction, after
/// checking the current auth key (a wrong one counts toward the lockout). All
/// other sessions and all open sign-in challenges of the user are revoked;
/// this session stays.
pub async fn change_password(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    user: AuthUser,
    ApiJson(req): ApiJson<ChangePasswordRequest>,
) -> Result<Json<Empty>, AppError> {
    let current = auth_key(&req.current_auth_key)?;
    let new_key = auth_key(&req.new_auth_key)?;
    validate_vault_fields(&req.new_salt, &req.new_kdf, &req.new_vault_header)?;
    let who = user.uid.clone();
    let uid = user.uid.clone();
    let keys = [Key::Ip(ip), Key::Account(user.email.clone())];
    let (old_hash, reserved) = state
        .db
        .call(move |c| {
            let reserved = limit::reserve(c, &keys, now())?;
            let hash: String =
                c.query_row("SELECT auth_hash FROM users WHERE id = ?1", [&uid], |r| {
                    r.get(0)
                })?;
            Ok((hash, reserved))
        })
        .await?;
    let verdict = state.hasher.verify(current, Some(old_hash.clone())).await;
    if !settle(&state, &reserved, verdict).await? {
        return Err(AppError::code(ErrorCode::InvalidCredentials));
    }
    let new_hash = state.hasher.hash(new_key).await;
    let new_hash = settle(&state, &reserved, new_hash).await?;
    let (uid, sid, email) = (user.uid, user.sid, user.email);
    let held = reserved.clone();
    let done = state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Unchanged since we checked it (no concurrent password change).
            let n = tx.execute(
                "UPDATE users SET auth_hash = ?3, kdf_salt = ?4, kdf_m = ?5, kdf_t = ?6,
                     kdf_p = ?7, vault_header = ?8
                 WHERE id = ?1 AND auth_hash = ?2",
                params![
                    uid,
                    old_hash,
                    new_hash,
                    req.new_salt.0,
                    req.new_kdf.m_kib,
                    req.new_kdf.t,
                    req.new_kdf.p,
                    req.new_vault_header.0
                ],
            )?;
            if n != 1 {
                return Err(AppError::code(ErrorCode::InvalidCredentials));
            }
            revoke_sessions(&tx, &uid, Some(&sid))?;
            // Passkey unlock kept the keys of the old password.
            tx.execute("DELETE FROM device_unlocks WHERE user_id = ?1", [&uid])?;
            tx.execute("DELETE FROM account_unlocks WHERE id = ?1", [&uid])?;
            // Challenges handed out under the old password (TOTP sign-in or
            // setup) must not outlive it.
            tx.execute("UPDATE challenges SET used = 1 WHERE user_id = ?1", [&uid])?;
            limit::release(&tx, &reserved)?;
            limit::clear_account(&tx, &email)?;
            tx.commit()?;
            Ok(())
        })
        .await;
    settle(&state, &held, done).await?;
    tracing::info!("password changed; other sessions revoked");
    crate::notify::event(
        &state,
        &who,
        opnterm_proto::notify::Kind::Password,
        "The master password of your OpnTerm account was changed".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    Ok(Json(Empty {}))
}

/// The admin's default sign-in animation. A stored animation that was
/// removed (Molten pour and the like) reads as Match skin.
pub(crate) fn default_animation(c: &rusqlite::Connection) -> Result<String, AppError> {
    Ok(
        crate::db::get_text_setting(c, crate::api::admin::ANIMATION_SETTING)?
            .map(|a| opnterm_proto::read_signin_animation(&a).to_string())
            .unwrap_or_else(|| opnterm_proto::DEFAULT_SIGNIN_ANIMATION.to_string()),
    )
}

fn read_preferences(c: &rusqlite::Connection, uid: &str) -> Result<AccountPreferences, AppError> {
    let own: Option<String> = c.query_row(
        "SELECT signin_animation FROM users WHERE id = ?1",
        [uid],
        |r| r.get(0),
    )?;
    Ok(AccountPreferences {
        // A person's stored choice that was removed reads as Match skin.
        signin_animation: own.map(|a| opnterm_proto::read_signin_animation(&a).to_string()),
        server_signin_animation: Some(default_animation(c)?),
    })
}

pub async fn preferences(
    S(state): S<State>,
    user: AuthUser,
) -> Result<Json<AccountPreferences>, AppError> {
    let uid = user.uid;
    let p = state.db.call(move |c| read_preferences(c, &uid)).await?;
    Ok(Json(p))
}

/// Saves the person's own settings; `signin_animation: null` goes back to
/// the server's default.
pub async fn set_preferences(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<AccountPreferences>,
) -> Result<Json<AccountPreferences>, AppError> {
    if req
        .signin_animation
        .as_deref()
        .is_some_and(|a| !known_signin_animation(a))
    {
        return Err(AppError::bad_request("unknown sign-in animation"));
    }
    let uid = user.uid;
    let p = state
        .db
        .call(move |c| {
            c.execute(
                "UPDATE users SET signin_animation = ?1 WHERE id = ?2",
                params![req.signin_animation, &uid],
            )?;
            read_preferences(c, &uid)
        })
        .await?;
    Ok(Json(p))
}
