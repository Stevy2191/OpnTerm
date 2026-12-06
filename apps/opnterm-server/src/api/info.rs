// SPDX-License-Identifier: AGPL-3.0-or-later
//! `GET /v1/info`.

use super::State;
use crate::{db, error::AppError};
use axum::Json;
use axum::extract::State as S;
use opnterm_proto::{API_VERSION, B64, InfoResponse};

pub async fn info(S(state): S<State>) -> Result<Json<InfoResponse>, AppError> {
    let (
        registration_open,
        require_2fa,
        users,
        terminals,
        remember,
        monitoring,
        device_unlock,
        account_unlock,
    ) = state
        .db
        .call(|c| {
            Ok((
                db::get_setting(c, "registration_open")?,
                db::get_setting(c, "require_2fa")?,
                db::user_count(c)?,
                db::get_setting(c, "web_client")?,
                super::auth::remember_days(c)?,
                crate::sessions::monitoring_on(c)?,
                super::passkey::device_unlock_on(c)?,
                super::passkey::account_unlock_on(c)?,
            ))
        })
        .await?;
    Ok(Json(InfoResponse {
        server_version: env!("CARGO_PKG_VERSION").into(),
        api_version: API_VERSION,
        registration_open,
        setup_needed: users == 0,
        require_2fa,
        sessions_key: state.sessions_key.as_ref().map(|k| B64(k.public.to_vec())),
        browser_terminals: Some(terminals && state.web_dir.is_some()),
        remember_days: Some(remember),
        monitoring: Some(monitoring),
        device_unlock: Some(device_unlock),
        account_unlock: Some(account_unlock && state.sessions_key.is_some()),
    }))
}
