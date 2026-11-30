// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin endpoints (admin accounts only): settings, invites, users.

use super::auth::revoke_sessions;
use super::{AdminUser, ApiJson, State};
use crate::crypto::{hash_token, new_token};
use crate::{db, error::AppError, now};
use axum::Json;
use axum::extract::{Path, State as S};
use opnterm_proto::{
    AdminSettings, AdminUser as AdminUserInfo, AdminUsersResponse, CreateInviteResponse,
    DisableUserRequest, Empty, ErrorCode,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// How long an invite link stays valid.
const INVITE_TTL: i64 = 7 * 24 * 60 * 60;

fn bool_str(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

pub async fn get_settings(
    S(state): S<State>,
    _admin: AdminUser,
) -> Result<Json<AdminSettings>, AppError> {
    let s = state
        .db
        .call(|c| {
            Ok(AdminSettings {
                registration_open: db::get_setting(c, "registration_open")?,
                require_2fa: db::get_setting(c, "require_2fa")?,
            })
        })
        .await?;
    Ok(Json(s))
}

pub async fn put_settings(
    S(state): S<State>,
    _admin: AdminUser,
    ApiJson(req): ApiJson<AdminSettings>,
) -> Result<Json<AdminSettings>, AppError> {
    let s = req.clone();
    state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            for (k, v) in [
                ("registration_open", s.registration_open),
                ("require_2fa", s.require_2fa),
            ] {
                tx.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![k, bool_str(v)],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    tracing::info!(
        "settings changed: registration_open={} require_2fa={}",
        req.registration_open,
        req.require_2fa
    );
    Ok(Json(req))
}

/// A single-use invite link, valid for 7 days. Only the token's hash is stored.
pub async fn create_invite(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
) -> Result<Json<CreateInviteResponse>, AppError> {
    let token = new_token();
    let hash = hash_token(&token);
    let now = now();
    let expires_at = now + INVITE_TTL;
    state
        .db
        .call(move |c| {
            c.execute(
                "INSERT INTO invites (token_hash, created_by, created, expires, used)
                 VALUES (?1, ?2, ?3, ?4, 0)",
                params![&hash[..], admin.uid, now, expires_at],
            )?;
            Ok(())
        })
        .await?;
    tracing::info!("invite created");
    Ok(Json(CreateInviteResponse {
        url: format!("{}/invite/{token}", state.public_url),
        token,
        expires_at,
    }))
}

/// All users, oldest first. No hashes, secrets or vault data.
pub async fn list_users(
    S(state): S<State>,
    _admin: AdminUser,
) -> Result<Json<AdminUsersResponse>, AppError> {
    let users = state
        .db
        .call(|c| {
            let mut st = c.prepare(
                "SELECT id, email, is_admin, totp_enabled, disabled, created
                 FROM users ORDER BY created, rowid",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    AdminUserInfo {
                        id: uuid::Uuid::nil(),
                        email: r.get(1)?,
                        is_admin: r.get(2)?,
                        totp_enabled: r.get(3)?,
                        disabled: r.get(4)?,
                        created_at: r.get(5)?,
                    },
                ))
            })?;
            let mut users = Vec::new();
            for row in rows {
                let (id, mut u) = row?;
                u.id = uuid::Uuid::parse_str(&id).map_err(AppError::internal)?;
                users.push(u);
            }
            Ok(users)
        })
        .await?;
    Ok(Json(AdminUsersResponse { users }))
}

/// Disable or enable an account. A disabled account's tokens are refused with
/// `account_disabled`, and it can't sign in. Enabling it again deletes all its
/// sessions, so tokens issued before it was disabled never work again.
pub async fn set_disabled(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<DisableUserRequest>,
) -> Result<Json<Empty>, AppError> {
    let id = uuid::Uuid::parse_str(&id)
        .map_err(|_| AppError::code(ErrorCode::NotFound))?
        .to_string();
    if id == admin.uid {
        return Err(AppError::bad_request("you can't disable your own account"));
    }
    let disabled = req.disabled;
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let was: bool = tx
                .query_row("SELECT disabled FROM users WHERE id = ?1", [&id], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or(AppError::code(ErrorCode::NotFound))?;
            if was == disabled {
                // Nothing changes: an enabled user keeps their sessions.
                return Ok(());
            }
            tx.execute(
                "UPDATE users SET disabled = ?2 WHERE id = ?1",
                params![id, disabled],
            )?;
            if !disabled {
                // Disabled -> enabled: tokens from before never come back.
                revoke_sessions(&tx, &id, None)?;
            }
            tx.execute("UPDATE challenges SET used = 1 WHERE user_id = ?1", [&id])?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    tracing::info!("account {}", if disabled { "disabled" } else { "enabled" });
    Ok(Json(Empty {}))
}
