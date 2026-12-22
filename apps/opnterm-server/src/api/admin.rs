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
    DisableUserRequest, Empty, ErrorCode, RelayLogResponse,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// The admin's default sign-in animation (text).
pub(crate) const ANIMATION_SETTING: &str = "signin_animation";
/// Look for newer server releases (off by default).
pub(crate) const UPDATE_CHECK_SETTING: &str = "update_check";

/// How long an invite link stays valid.
const INVITE_TTL: i64 = 7 * 24 * 60 * 60;

fn bool_str(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

pub async fn get_settings(
    S(state): S<State>,
    _admin: AdminUser,
) -> Result<Json<AdminSettings>, AppError> {
    let web = state.web_dir.is_some();
    let mut s = state.db.call(move |c| read_settings(c, web)).await?;
    s.session_limits = Some(state.live.limits());
    Ok(Json(s))
}

/// The admin's session limits, as saved (#116); `None` until one saves
/// them, when the environment's apply.
pub(crate) const SESSION_LIMITS_SETTING: &str = "session_limits";

pub(crate) fn saved_limits(
    c: &rusqlite::Connection,
) -> Result<Option<opnterm_proto::server_sessions::Limits>, AppError> {
    Ok(db::get_text_setting(c, SESSION_LIMITS_SETTING)?
        .and_then(|v| serde_json::from_str::<opnterm_proto::server_sessions::Limits>(&v).ok())
        .filter(|l| l.check().is_ok()))
}

/// `web_client` is `None` when this server has no web client files, so the
/// app shows no switch for it.
fn read_settings(c: &rusqlite::Connection, web: bool) -> Result<AdminSettings, AppError> {
    Ok(AdminSettings {
        registration_open: db::get_setting(c, "registration_open")?,
        require_2fa: db::get_setting(c, "require_2fa")?,
        web_client: if web {
            Some(db::get_setting(c, "web_client")?)
        } else {
            None
        },
        server_sessions: Some(crate::sessions::read_policy(c)?),
        signin_animation: Some(super::account::default_animation(c)?),
        update_check: Some(db::get_setting(c, UPDATE_CHECK_SETTING)?),
        server_sessions_new_accounts: Some(db::get_setting(
            c,
            crate::sessions::NEW_ACCOUNTS_SETTING,
        )?),
        discovery: Some(crate::discovery::read_settings(c)?),
        remember_days: Some(super::auth::remember_days(c)?),
        monitoring: Some(crate::sessions::monitoring_on(c)?),
        device_unlock: Some(super::passkey::device_unlock_on(c)?),
        account_unlock: Some(super::passkey::account_unlock_on(c)?),
        // Filled in from the limits in force.
        session_limits: None,
        history_days: Some(super::history::days(c)?),
    })
}

/// Saves the settings and returns them as stored. `web_client: None` (an app
/// that predates the web client) leaves that setting as it is.
pub async fn put_settings(
    S(state): S<State>,
    _admin: AdminUser,
    ApiJson(req): ApiJson<AdminSettings>,
) -> Result<Json<AdminSettings>, AppError> {
    let web = state.web_dir.is_some();
    if req
        .signin_animation
        .as_deref()
        .is_some_and(|a| !opnterm_proto::known_signin_animation(a))
    {
        return Err(AppError::bad_request("unknown sign-in animation"));
    }
    if req
        .remember_days
        .is_some_and(|d| d > opnterm_proto::REMEMBER_DAYS_MAX)
    {
        // REMEMBER_DAYS_MAX.
        return Err(AppError::bad_request(
            "Remember me can last at most 365 days",
        ));
    }
    if req
        .server_sessions
        .is_some_and(|p| p.stored && !p.per_session)
    {
        return Err(AppError::bad_request(
            "keeping credentials on the server needs server sessions turned on",
        ));
    }
    if req
        .server_sessions
        .is_some_and(|p| p.per_session || p.stored)
        && state.sessions_key.is_none()
    {
        return Err(AppError::bad_request(
            "server sessions need OPNTERM_SESSIONS_KEY in the server's .env (re-run install.sh to add it)",
        ));
    }
    if let Some(l) = &req.session_limits {
        l.check().map_err(AppError::bad_request)?;
    }
    if req.history_days.is_some_and(|d| {
        !(opnterm_proto::history::DAYS_MIN..=opnterm_proto::history::DAYS_MAX).contains(&d)
    }) {
        return Err(AppError::bad_request(
            "run history is kept for 1 to 365 days",
        ));
    }
    if req.account_unlock == Some(true) && state.sessions_key.is_none() {
        return Err(AppError::bad_request(
            "unlocking with the account needs OPNTERM_SESSIONS_KEY in the server's .env (re-run install.sh to add it)",
        ));
    }
    let req_limits = req.session_limits;
    let s = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            let mut changes = vec![
                ("registration_open", req.registration_open),
                ("require_2fa", req.require_2fa),
            ];
            if let Some(w) = req.web_client {
                changes.push(("web_client", w));
            }
            if let Some(p) = req.server_sessions {
                changes.push((crate::sessions::PER_SESSION_SETTING, p.per_session));
                changes.push((crate::sessions::STORED_SETTING, p.stored));
            }
            if let Some(u) = req.update_check {
                changes.push((UPDATE_CHECK_SETTING, u));
            }
            if let Some(n) = req.server_sessions_new_accounts {
                changes.push((crate::sessions::NEW_ACCOUNTS_SETTING, n));
            }
            if let Some(m) = req.monitoring {
                changes.push((crate::sessions::MONITORING_SETTING, m));
            }
            if let Some(d) = req.device_unlock {
                changes.push((super::passkey::DEVICE_UNLOCK_SETTING, d));
                // Off: every device's server part goes, so none opens again.
                if !d {
                    tx.execute("DELETE FROM device_unlocks", [])?;
                }
            }
            if let Some(a) = req.account_unlock {
                changes.push((super::passkey::ACCOUNT_UNLOCK_SETTING, a));
                // Off: what every account kept goes.
                if !a {
                    tx.execute("DELETE FROM account_unlocks", [])?;
                }
            }
            let put = |k: &str, v: &str| {
                tx.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![k, v],
                )
            };
            for (k, v) in changes {
                put(k, bool_str(v))?;
            }
            if let Some(a) = &req.signin_animation {
                put(ANIMATION_SETTING, a)?;
            }
            if let Some(d) = req.remember_days {
                put(super::auth::REMEMBER_DAYS_SETTING, &d.to_string())?;
            }
            if let Some(l) = &req.session_limits {
                let json = serde_json::to_string(l).unwrap_or_default();
                put(SESSION_LIMITS_SETTING, &json)?;
            }
            if let Some(d) = &req.discovery {
                crate::discovery::save_settings(&tx, d)?;
            }
            if let Some(d) = req.history_days {
                put(super::history::DAYS_SETTING, &d.to_string())?;
                // A shorter time drops what is now past it at once.
                super::history::sweep_now(&tx)?;
            }
            let s = read_settings(&tx, web)?;
            tx.commit()?;
            Ok(s)
        })
        .await?;
    // A level turned off ends its handoffs and its sessions at once.
    let mut s = s;
    if let Some(l) = req_limits {
        state.live.set_limits(l);
    }
    s.session_limits = Some(state.live.limits());
    let policy = s.server_sessions.unwrap_or_default();
    for (on, level) in [
        (
            policy.per_session,
            opnterm_proto::server_sessions::Level::PerSession,
        ),
        (policy.stored, opnterm_proto::server_sessions::Level::Stored),
    ] {
        if !on {
            state.handoffs.forget_level(level);
            state
                .live
                .end_level(level, "an admin turned server sessions off");
        }
    }
    if let Some(d) = &s.discovery {
        crate::discovery::settings_changed(&state, d);
    }
    // Level 2 off: everything kept is deleted (credentials, tunnels,
    // schedules and their runs, metrics).
    if !policy.stored {
        crate::sessions::stored::forget_all(&state).await?;
    }
    tracing::info!(
        "settings changed: registration_open={} require_2fa={} web_client={} \
         server_sessions={}/{} new_accounts={} signin_animation={} update_check={} \
         remember_days={} monitoring={} device_unlock={} account_unlock={} \
         history_days={}",
        s.registration_open,
        s.require_2fa,
        s.web_client.unwrap_or(false),
        policy.per_session,
        policy.stored,
        s.server_sessions_new_accounts.unwrap_or(false),
        s.signin_animation.as_deref().unwrap_or(""),
        s.update_check.unwrap_or(false),
        s.remember_days.unwrap_or(0),
        s.monitoring.unwrap_or(true),
        s.device_unlock.unwrap_or(true),
        s.account_unlock.unwrap_or(false),
        s.history_days.unwrap_or(0)
    );
    if let Some(l) = req_limits {
        tracing::info!(
            "session limits: {} per account, {} in all, idle {} h ({} h with tmux)",
            l.max_per_user,
            l.max_total,
            l.idle_hours,
            l.idle_tmux_hours
        );
    }
    Ok(Json(s))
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
                "SELECT id, email, is_admin, totp_enabled, disabled, created, server_sessions,
                 discovery,
                 (SELECT COUNT(*) FROM passkeys p WHERE p.user_id = users.id)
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
                        server_sessions: r.get(6)?,
                        discovery: r.get(7)?,
                        passkeys: Some(r.get(8)?),
                        moved: false,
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
    let id_for_handoffs = id.clone();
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
    if disabled {
        state.handoffs.forget_user(&id_for_handoffs);
        state
            .live
            .end_user(&id_for_handoffs, "the account was disabled");
        crate::sessions::stored::forget_user(&state, &id_for_handoffs).await?;
        crate::discovery::forget_user(&state, &id_for_handoffs);
    }
    tracing::info!("account {}", if disabled { "disabled" } else { "enabled" });
    Ok(Json(Empty {}))
}

/// `POST /v1/admin/users/{id}/reset-2fa`: for someone who lost their
/// authenticator and recovery codes. Turns two-factor off, deletes the
/// recovery codes and signs the account out everywhere; it then signs in
/// with the master password alone (and sets two-factor up again when the
/// server requires it). Not for the admin's own account, which has its own
/// settings for that.
pub async fn reset_two_factor(
    S(state): S<State>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
) -> Result<Json<Empty>, AppError> {
    let id = uuid::Uuid::parse_str(&id)
        .map_err(|_| AppError::code(ErrorCode::NotFound))?
        .to_string();
    if id == admin.uid {
        return Err(AppError::bad_request(
            "turn your own two-factor off in your account settings",
        ));
    }
    let who = id.clone();
    state
        .db
        .call(move |c| {
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let n = tx.execute(
                "UPDATE users SET totp_enabled = 0, totp_secret = NULL, totp_pending = NULL,
                     totp_last_step = NULL
                 WHERE id = ?1",
                [&id],
            )?;
            if n != 1 {
                return Err(AppError::code(ErrorCode::NotFound));
            }
            tx.execute("DELETE FROM recovery_codes WHERE user_id = ?1", [&id])?;
            revoke_sessions(&tx, &id, None)?;
            tx.execute("UPDATE challenges SET used = 1 WHERE user_id = ?1", [&id])?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    tracing::info!("two-factor reset by an admin; the account was signed out everywhere");
    crate::notify::event(
        &state,
        &who,
        opnterm_proto::notify::Kind::TwoFactor,
        "An admin turned off two-factor on your OpnTerm account".into(),
        crate::notify::About::link(opnterm_proto::notify::link::ACCOUNT),
    )
    .await;
    Ok(Json(Empty {}))
}

/// The newest relayed connections (web client), newest first: metadata only.
pub async fn relay_log(
    S(state): S<State>,
    _admin: AdminUser,
) -> Result<Json<RelayLogResponse>, AppError> {
    let entries = state.db.call(|c| crate::relay::read_log(c)).await?;
    Ok(Json(RelayLogResponse { entries }))
}
