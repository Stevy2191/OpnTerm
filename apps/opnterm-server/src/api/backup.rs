// SPDX-License-Identifier: AGPL-3.0-or-later
//! Backup endpoints (admins): status, settings, a new backup key, "back up
//! now" and checking an SFTP server's host key. Changing the settings or the
//! key needs the admin's current auth key: with only a stolen access token
//! nobody can send backups somewhere else or learn a key that opens them.
//! Restoring is not here; it is a command-line step with the server stopped.

use super::auth::auth_key;
use super::{AdminUser, ApiJson, ClientIp, State, settle};
use crate::backup::{schedule, target};
use crate::limit::{self, Key};
use crate::{error::AppError, now};
use axum::Json;
use axum::extract::State as S;
use opnterm_proto::{
    B64, BackupProbeRequest, BackupProbeResponse, BackupStatus, BackupTarget, ErrorCode,
    NewBackupKeyRequest, NewBackupKeyResponse, SetBackupRequest,
};
use std::net::IpAddr;

/// The most backups kept at a target.
pub const MAX_KEEP: u32 = 365;

pub async fn status(S(state): S<State>, _admin: AdminUser) -> Result<Json<BackupStatus>, AppError> {
    Ok(Json(state.backups.status().await?))
}

pub async fn set_settings(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    AdminUser(admin): AdminUser,
    ApiJson(req): ApiJson<SetBackupRequest>,
) -> Result<Json<BackupStatus>, AppError> {
    let s = &req.settings;
    if !schedule::valid(&s.schedule) {
        return Err(AppError::bad_request(
            "the schedule's hour or weekday is out of range",
        ));
    }
    if !(1..=MAX_KEEP).contains(&s.keep) {
        return Err(AppError::bad_request("keep 1 to 365 backups"));
    }
    if let BackupTarget::Sftp(t) = &s.target {
        target::valid_target(t).map_err(AppError::bad_request)?;
    }
    reauth(&state, ip, &admin.uid, &admin.email, &req.current_auth_key).await?;
    state.backups.save_settings(req.settings).await?;
    tracing::info!("backup settings changed");
    Ok(Json(state.backups.status().await?))
}

pub async fn new_key(
    S(state): S<State>,
    ClientIp(ip): ClientIp,
    AdminUser(admin): AdminUser,
    ApiJson(req): ApiJson<NewBackupKeyRequest>,
) -> Result<Json<NewBackupKeyResponse>, AppError> {
    reauth(&state, ip, &admin.uid, &admin.email, &req.current_auth_key).await?;
    let (key, key_id) = state.backups.new_key().await?;
    tracing::info!("new backup key created");
    Ok(Json(NewBackupKeyResponse {
        key: key.to_string(),
        key_id,
    }))
}

/// Starts a backup (if none is running) and returns the status at once;
/// the app polls the status until `running` is false.
pub async fn run(S(state): S<State>, _admin: AdminUser) -> Result<Json<BackupStatus>, AppError> {
    state.backups.start().await?;
    tracing::info!("backup started by an admin");
    Ok(Json(state.backups.status().await?))
}

pub async fn probe(
    S(_state): S<State>,
    _admin: AdminUser,
    ApiJson(req): ApiJson<BackupProbeRequest>,
) -> Result<Json<BackupProbeResponse>, AppError> {
    let host = req.host.trim();
    if host.is_empty() || host.len() > 255 || host.contains(char::is_whitespace) || req.port == 0 {
        return Err(AppError::bad_request(
            "enter the SFTP server's host name and port",
        ));
    }
    match target::probe(host, req.port).await {
        Ok((host_key, key_type)) => Ok(Json(BackupProbeResponse { host_key, key_type })),
        Err(_) => Err(AppError::Api(
            ErrorCode::BadRequest,
            "could not reach that SFTP server",
        )),
    }
}

/// Checks the admin's current auth key; wrong keys count toward the
/// account lockout like any sign-in.
pub(super) async fn reauth(
    state: &State,
    ip: IpAddr,
    uid: &str,
    email: &str,
    key: &B64,
) -> Result<(), AppError> {
    let key = auth_key(key)?;
    let keys = [Key::Ip(ip), Key::Account(email.to_string())];
    let lookup = uid.to_string();
    let (hash, reserved) = state
        .db
        .call(move |c| {
            let reserved = limit::reserve(c, &keys, now())?;
            let hash: String = c.query_row(
                "SELECT auth_hash FROM users WHERE id = ?1",
                [&lookup],
                |r| r.get(0),
            )?;
            Ok((hash, reserved))
        })
        .await?;
    let verdict = state.hasher.verify(key, Some(hash)).await;
    if !settle(state, &reserved, verdict).await? {
        return Err(AppError::code(ErrorCode::InvalidCredentials));
    }
    let email = email.to_string();
    state
        .db
        .call(move |c| {
            limit::release(c, &reserved)?;
            limit::clear_account(c, &email)?;
            Ok(())
        })
        .await
}
