// SPDX-License-Identifier: AGPL-3.0-or-later
//! HTTP routing, the API version check, JSON and bearer-token extractors.

mod account;
mod auth;
mod info;

use crate::{AppState, error::AppError, pages};
use axum::extract::{DefaultBodyLimit, FromRequest, FromRequestParts, MatchedPath, Request};
use axum::http::{StatusCode, header, request::Parts};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use opnterm_proto::{API_VERSION, API_VERSION_HEADER, ErrorCode, paths};
use serde::de::DeserializeOwned;
use std::sync::Arc;

pub const BODY_LIMIT: usize = 128 * 1024;

pub(crate) type State = Arc<AppState>;

pub fn router(state: State) -> Router {
    Router::new()
        .route(paths::INFO, get(info::info))
        .route(paths::PRELOGIN, post(auth::prelogin))
        .route(paths::REGISTER, post(auth::register))
        .route(paths::LOGIN, post(auth::login))
        .route(paths::TOKEN_REFRESH, post(auth::refresh))
        .route(paths::LOGOUT, post(auth::logout))
        .route(paths::ACCOUNT_VAULT, get(account::vault))
        .route(paths::HEALTHZ, get(|| async { "ok" }))
        .route("/setup/{token}", get(pages::setup))
        .route("/invite/{token}", get(pages::invite))
        .fallback(|| async { AppError::code(ErrorCode::NotFound) })
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn(require_api_version))
        .layer(middleware::from_fn(log_request))
        .with_state(state)
}

/// Every `/v1/*` request except `GET /v1/info` must send `OpnTerm-Api: 1`.
async fn require_api_version(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if path.starts_with("/v1/") && path != paths::INFO {
        let expected = API_VERSION.to_string();
        let ok = req
            .headers()
            .get(API_VERSION_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == expected);
        if !ok {
            return AppError::code(ErrorCode::UnsupportedApiVersion).into_response();
        }
    }
    next.run(req).await
}

/// One line per request: method, route template (never the raw path, which
/// can hold a token) and status.
async fn log_request(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "<unmatched>".into());
    let res = next.run(req).await;
    tracing::info!("{method} {route} {}", res.status().as_u16());
    res
}

/// JSON body whose rejections become `bad_request` without echoing the body.
pub(crate) struct ApiJson<T>(pub T);

impl<T, S> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(ApiJson(v)),
            Err(r) if r.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                Err(AppError::bad_request("request body too large"))
            }
            Err(_) => Err(AppError::bad_request("invalid request body")),
        }
    }
}

/// A valid access token for a live session of an enabled user.
pub(crate) struct AuthUser {
    pub uid: String,
    #[allow(dead_code)]
    pub sid: String,
}

impl FromRequestParts<State> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &State) -> Result<Self, AppError> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .ok_or_else(AppError::unauthorized)?;
        let claims = state
            .keys
            .verify_access(token, crate::now())
            .ok_or_else(AppError::unauthorized)?;
        let (sid, uid) = (claims.sid.clone(), claims.uid.clone());
        let disabled: Option<bool> = state
            .db
            .call(move |c| {
                let r = c.query_row(
                    "SELECT u.disabled FROM sessions s JOIN users u ON u.id = s.user_id
                     WHERE s.id = ?1 AND s.user_id = ?2",
                    [&sid, &uid],
                    |r| r.get::<_, bool>(0),
                );
                match r {
                    Ok(d) => Ok(Some(d)),
                    Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            })
            .await?;
        match disabled {
            None => Err(AppError::unauthorized()),
            Some(true) => Err(AppError::code(ErrorCode::AccountDisabled)),
            Some(false) => Ok(AuthUser {
                uid: claims.uid,
                sid: claims.sid,
            }),
        }
    }
}
