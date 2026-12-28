// SPDX-License-Identifier: AGPL-3.0-or-later
//! HTTP routing, the API version check, JSON and bearer-token extractors.

mod account;
pub(crate) mod admin;
mod admin_recovery;
mod auth;
mod backup;
pub(crate) mod history;
mod info;
pub(crate) mod passkey;
mod recovery;
pub(crate) mod sync;
mod totp;
pub(crate) mod update;

use crate::{
    AppState, discovery, error::AppError, hub, limit, pages, relay, sessions, shared, web,
};
use axum::extract::{
    ConnectInfo, DefaultBodyLimit, FromRequest, FromRequestParts, MatchedPath, Request,
};
use axum::http::{HeaderMap, StatusCode, header, request::Parts};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use opnterm_proto::server_sessions as ss;
use opnterm_proto::{API_VERSION, API_VERSION_HEADER, ErrorCode, paths, sync_limits};
use serde::de::DeserializeOwned;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

pub const BODY_LIMIT: usize = 128 * 1024;

pub(crate) type State = Arc<AppState>;

pub fn router(state: State) -> Router {
    Router::new()
        .route(paths::INFO, get(info::info))
        .route(paths::STATUS, get(info::status))
        .route(paths::PRELOGIN, post(auth::prelogin))
        .route(paths::REGISTER, post(auth::register))
        .route(paths::LOGIN, post(auth::login))
        .route(paths::LOGIN_TOTP, post(totp::login_totp))
        .route(paths::LOGIN_ACCOUNT_SETUP, post(auth::account_setup))
        .route(paths::TOKEN_REFRESH, post(auth::refresh))
        .route(paths::TOKEN_REMEMBER, post(auth::remember))
        .route(paths::TOKEN_RESUME, post(auth::resume))
        .route(paths::LOGOUT, post(auth::logout))
        .route(paths::ACCOUNT_VAULT, get(account::vault))
        .route(paths::ACCOUNT_PASSWORD, post(account::change_password))
        .route(paths::ACCOUNT_USERNAME, put(account::set_username))
        .route(paths::LOGIN_PASSKEY_START, post(passkey::login_start))
        .route(paths::LOGIN_PASSKEY, post(passkey::login))
        .route(
            paths::ACCOUNT_PASSKEYS,
            get(passkey::get_passkeys).post(passkey::add),
        )
        .route(paths::ACCOUNT_PASSKEYS_START, post(passkey::add_start))
        .route(
            "/v1/account/passkeys/{id}",
            axum::routing::delete(passkey::remove),
        )
        .route(paths::DEVICE_UNLOCK_START, post(passkey::unlock_start))
        .route(paths::DEVICE_UNLOCKS, post(passkey::unlock_enroll))
        .route(
            paths::ACCOUNT_UNLOCK,
            axum::routing::get(passkey::account_unlock_status)
                .post(passkey::account_unlock_enroll)
                .delete(passkey::account_unlock_remove),
        )
        .route(
            paths::ACCOUNT_UNLOCK_OPEN,
            post(passkey::account_unlock_open),
        )
        .route(
            "/v1/account/device-unlocks/{id}/open",
            post(passkey::unlock_open),
        )
        .route(
            "/v1/account/device-unlocks/{id}",
            axum::routing::delete(passkey::unlock_remove),
        )
        .route(
            paths::ACCOUNT_RECOVERY,
            axum::routing::put(recovery::enroll),
        )
        .route(paths::RECOVERY_START, post(recovery::start))
        .route(paths::RECOVERY_RESET, post(recovery::reset))
        .route(paths::RECOVERY_REQUEST, post(admin_recovery::request))
        .route(
            paths::ACCOUNT_ADMIN_RECOVERY,
            get(admin_recovery::account_status).put(admin_recovery::enroll),
        )
        .route(paths::ADMIN_RECOVERY, get(admin_recovery::status))
        .route(
            paths::ADMIN_RECOVERY_IDENTITY,
            put(admin_recovery::identity),
        )
        .route(paths::ADMIN_RECOVERY_ENABLE, post(admin_recovery::enable))
        .route(paths::ADMIN_RECOVERY_DISABLE, post(admin_recovery::disable))
        .route(paths::ADMIN_RECOVERY_GRANT, post(admin_recovery::grant))
        .route(
            "/v1/admin/recovery/requests/{id}/approve",
            post(admin_recovery::approve),
        )
        .route(
            "/v1/admin/recovery/requests/{id}/deny",
            post(admin_recovery::deny),
        )
        .route(
            paths::ACCOUNT_PREFERENCES,
            get(account::preferences).put(account::set_preferences),
        )
        .route(paths::TOTP_SETUP, post(totp::setup))
        .route(paths::TOTP_CONFIRM, post(totp::confirm))
        .route(paths::TOTP_DISABLE, post(totp::disable))
        .route(
            paths::ADMIN_SETTINGS,
            get(admin::get_settings).put(admin::put_settings),
        )
        .route(paths::ADMIN_INVITES, post(admin::create_invite))
        .route(paths::ADMIN_USERS, get(admin::list_users))
        .route("/v1/admin/users/{id}/disable", post(admin::set_disabled))
        .route(
            "/v1/admin/users/{id}/reset-2fa",
            post(admin::reset_two_factor),
        )
        .route(paths::ADMIN_UPDATE, get(update::status))
        .route(paths::ADMIN_UPDATE_RUN, post(update::run))
        .route(paths::ADMIN_UPDATE_ROLLBACK, post(update::rollback))
        .route(
            paths::ADMIN_BACKUP,
            get(backup::status).put(backup::set_settings),
        )
        .route(paths::ADMIN_BACKUP_RUN, post(backup::run))
        .route(paths::ADMIN_BACKUP_KEY, post(backup::new_key))
        .route(paths::ADMIN_BACKUP_PROBE, post(backup::probe))
        .route(paths::ADMIN_RELAY_LOG, get(admin::relay_log))
        .route(paths::RELAY_TICKET, post(relay::ticket))
        .route(paths::RELAY, get(relay::connect))
        .route(paths::WORKSPACES, get(hub::api::list))
        .route(
            "/v1/workspaces/{id}",
            put(hub::api::register).delete(hub::api::delete),
        )
        .route("/v1/workspaces/{id}/done", post(hub::api::done))
        .route(paths::SHARED, get(shared::members::list))
        .route(
            "/v1/workspaces/{id}/items",
            get(shared::items::pull)
                .post(shared::items::push)
                .layer(DefaultBodyLimit::max(sync_limits::PUSH_BODY_LIMIT)),
        )
        .route("/v1/workspaces/{id}/members", get(shared::members::members))
        .route(
            "/v1/workspaces/{id}/members/{user}",
            put(shared::members::set_role).delete(shared::members::remove),
        )
        .route(
            "/v1/workspaces/{id}/notices",
            put(shared::members::set_notices),
        )
        .route("/v1/workspaces/{id}/invites", post(shared::members::invite))
        .route(
            "/v1/workspaces/{id}/invites/{invite}",
            delete(shared::members::uninvite),
        )
        .route("/v1/workspaces/{id}/key", get(shared::members::key))
        .route("/v1/workspaces/{id}/log", get(shared::members::read_log))
        .route("/v1/invitations/{id}/accept", post(shared::members::accept))
        .route(
            "/v1/invitations/{id}/decline",
            post(shared::members::decline),
        )
        .route(
            "/v1/hosts/{id}/shares",
            get(shared::guests::list).post(shared::guests::share),
        )
        .route("/v1/host-shares/{id}", delete(shared::guests::end))
        .route(paths::ADMIN_ORPHANS, get(shared::members::orphans))
        .route("/v1/admin/orphans/{id}", post(shared::members::name_owner))
        .route(paths::SERVER_SESSIONS, get(sessions::status))
        .route(paths::SERVER_SESSIONS_START, post(sessions::live::start))
        .route(
            paths::SERVER_SESSIONS_SCRIPT,
            // Twice its size, for what JSON escapes.
            post(sessions::scripts::run).layer(DefaultBodyLimit::max(
                2 * (ss::SCRIPT_MAX + ss::SCRIPT_VALUES_MAX),
            )),
        )
        .route(paths::SERVER_SESSIONS_RUNNING, get(sessions::live::list))
        .route(
            "/v1/server-sessions/running/{id}",
            axum::routing::delete(sessions::live::end),
        )
        .route(
            "/v1/server-sessions/running/{id}/ticket",
            post(sessions::attach::ticket),
        )
        .route(
            "/v1/server-sessions/running/{id}/exec",
            post(sessions::attach::exec),
        )
        .route(
            paths::SERVER_SESSIONS_ATTACH,
            get(sessions::attach::connect),
        )
        .route(paths::ADMIN_SERVER_SESSIONS_LOG, get(sessions::read_log))
        // What the server runs by itself: tunnels, schedules, monitoring.
        .route(paths::SERVER_SESSIONS_TUNNELS, get(sessions::tunnels::list))
        .route(
            "/v1/server-sessions/tunnels/{host}",
            axum::routing::put(sessions::tunnels::put),
        )
        .route(paths::ADMIN_TUNNELS, get(sessions::tunnels::admin_list))
        .route(
            "/v1/admin/tunnels/{id}/publish",
            axum::routing::put(sessions::tunnels::admin_publish),
        )
        .route(
            paths::SERVER_SESSIONS_SCHEDULES,
            get(sessions::schedules::list).post(sessions::schedules::create),
        )
        .route(
            paths::SERVER_SESSIONS_RUNS,
            get(sessions::schedules::all_runs),
        )
        .route(
            "/v1/server-sessions/schedules/{id}",
            axum::routing::put(sessions::schedules::update).delete(sessions::schedules::delete),
        )
        .route(
            "/v1/server-sessions/schedules/{id}/run",
            post(sessions::schedules::run_now),
        )
        .route(
            "/v1/server-sessions/schedules/{id}/runs",
            get(sessions::schedules::runs),
        )
        .route(paths::METRICS, get(sessions::monitor::latest))
        .route("/v1/metrics/{host}", get(sessions::monitor::history))
        // Network discovery.
        .route(paths::DISCOVERY, get(discovery::status))
        .route(
            paths::DISCOVERY_SCANS,
            get(discovery::scan::list).post(discovery::scan::create),
        )
        .route(
            "/v1/discovery/scans/{id}",
            get(discovery::scan::events).delete(discovery::scan::stop),
        )
        .route(
            "/v1/discovery/scans/{id}/snmp",
            axum::routing::post(discovery::scan::ask_router),
        )
        .route(paths::DISCOVERY_NETWORKS, get(discovery::store::list))
        .route(
            "/v1/discovery/networks/{id}",
            get(discovery::store::get)
                .put(discovery::store::rename)
                .delete(discovery::store::forget),
        )
        .route(
            "/v1/discovery/networks/{id}/devices/{key}",
            put(discovery::store::edit_device).delete(discovery::store::forget_device),
        )
        .route(
            "/v1/discovery/networks/{id}/devices/{key}/wake",
            post(discovery::store::wake_device),
        )
        .route(
            paths::DISCOVERY_SCHEDULES,
            get(discovery::schedules::list).post(discovery::schedules::create),
        )
        .route(
            "/v1/discovery/schedules/{id}",
            put(discovery::schedules::update).delete(discovery::schedules::delete),
        )
        .route(
            paths::DISCOVERY_SWITCHES,
            get(discovery::switches::list).post(discovery::switches::create),
        )
        .route(
            "/v1/discovery/switches/{id}",
            put(discovery::switches::update).delete(discovery::switches::remove),
        )
        .route(
            "/v1/discovery/switches/{id}/poll",
            post(discovery::switches::poll_now),
        )
        .route(
            paths::DISCOVERY_TOPOLOGY,
            get(discovery::switches::topology),
        )
        .route(paths::ADMIN_DISCOVERY_LOG, get(discovery::read_log))
        .route(
            paths::SYNC_ITEMS,
            get(sync::pull)
                .post(sync::push)
                .layer(DefaultBodyLimit::max(sync_limits::PUSH_BODY_LIMIT)),
        )
        .route(paths::NOTICES, get(crate::notify::list))
        .route(
            paths::NOTIFY_SETTINGS,
            get(crate::notify::get_settings).put(crate::notify::put_settings),
        )
        .route(paths::NOTIFY_TEST, post(crate::notify::test))
        .route(
            paths::ADMIN_PUSH,
            get(crate::notify::get_push).put(crate::notify::put_push),
        )
        .route(
            paths::IDENTITY,
            get(crate::approvals::get_identity).put(crate::approvals::put_identity),
        )
        .route(paths::APPROVAL_RULES, get(crate::approvals::list_rules))
        .route(
            paths::APPROVAL_RULES_ORDER,
            put(crate::approvals::order_rules),
        )
        .route(
            "/v1/approvals/rules/{id}",
            put(crate::approvals::put_rule).delete(crate::approvals::delete_rule),
        )
        .route(
            "/v1/approvals/rules/{id}/approvers",
            get(crate::approvals::approvers),
        )
        .route(paths::APPROVAL_PEOPLE, get(crate::approvals::people))
        .route(
            paths::APPROVAL_REQUESTS,
            get(crate::approvals::list)
                .post(crate::approvals::ask)
                .layer(DefaultBodyLimit::max(
                    opnterm_proto::approvals::MAX_SEALED * 2 + 64 * 1024,
                )),
        )
        .route(
            "/v1/approvals/requests/{id}/vote",
            post(crate::approvals::vote),
        )
        .route(
            "/v1/approvals/requests/{id}/cancel",
            post(crate::approvals::cancel),
        )
        .route(
            "/v1/approvals/requests/{id}/done",
            post(crate::approvals::done),
        )
        .route("/v1/approvals/held/{host}", put(crate::approvals::put_held))
        .route(paths::ADMIN_APPROVALS_LOG, get(crate::approvals::read_log))
        .route(paths::HISTORY, get(history::list).delete(history::clear))
        .route(
            "/v1/history/{id}",
            put(history::put)
                .delete(history::delete)
                .layer(DefaultBodyLimit::max(
                    opnterm_proto::history::PUT_BODY_LIMIT,
                )),
        )
        .route(paths::HEALTHZ, get(|| async { "ok" }))
        .route(
            "/.well-known/assetlinks.json",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    crate::webauthn::assetlinks_json(),
                )
            }),
        )
        .route("/setup/{token}", get(pages::setup))
        .route("/invite/{token}", get(pages::invite))
        .route("/", get(web::root))
        .route("/app", get(web::redirect))
        .route("/app/", get(web::index))
        .route("/app/{*path}", get(web::file))
        .fallback(|| async { AppError::code(ErrorCode::NotFound) })
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn(require_api_version))
        .layer(middleware::from_fn(log_request))
        .with_state(state)
}

/// Every `/v1/*` request except `GET /v1/info` must send `OpnTerm-Api: 3`.
async fn require_api_version(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    // The WebSockets can't carry the header (browsers set no headers on a
    // WebSocket); their tickets were asked for with it.
    if path.starts_with("/v1/")
        && path != paths::INFO
        && path != paths::RELAY
        && path != paths::SERVER_SESSIONS_ATTACH
    {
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
    // Container health checks hit /healthz every few seconds; log only failures.
    if route == paths::HEALTHZ && res.status().is_success() {
        return res;
    }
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

/// `ApiJson` for the large sync bodies: a body over the route's limit is
/// `payload_too_large` (413), so the app knows to send smaller requests.
pub(crate) struct SyncJson<T>(pub T);

impl<T, S> FromRequest<S> for SyncJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(SyncJson(v)),
            Err(r) if r.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                Err(AppError::code(ErrorCode::PayloadTooLarge))
            }
            Err(_) => Err(AppError::bad_request("invalid request body")),
        }
    }
}

/// Pass `r` through; if it is an error without a verdict on the attempt
/// (`limit::is_no_verdict`), first give the `reserved` attempts back.
pub(crate) async fn settle<T>(
    state: &State,
    reserved: &[i64],
    r: Result<T, AppError>,
) -> Result<T, AppError> {
    if let Err(e) = &r
        && limit::is_no_verdict(e)
    {
        let ids = reserved.to_vec();
        if let Err(re) = state.db.call(move |c| limit::release(c, &ids)).await {
            tracing::warn!("could not release reserved attempts: {re}");
        }
    }
    r
}

/// The client's address (see `limit::client_ip`).
pub(crate) struct ClientIp(pub IpAddr);

impl FromRequestParts<State> for ClientIp {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &State) -> Result<Self, AppError> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip())
            .ok_or_else(|| AppError::internal("no peer address"))?;
        Ok(ClientIp(limit::client_ip(
            peer,
            &parts.headers,
            &state.trusted_proxies,
        )))
    }
}

/// A valid access token for a live session of an enabled user.
pub(crate) struct AuthUser {
    pub uid: String,
    pub sid: String,
    pub email: String,
    pub is_admin: bool,
}

/// The bearer token's user. A disabled user's token gives `account_disabled`.
pub(crate) async fn bearer_user(state: &State, headers: &HeaderMap) -> Result<AuthUser, AppError> {
    let token = headers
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
    let row: Option<(bool, String, bool)> = state
        .db
        .call(move |c| {
            use rusqlite::OptionalExtension;
            Ok(c.query_row(
                "SELECT u.disabled, u.email, u.is_admin FROM sessions s JOIN users u ON u.id = s.user_id
                 WHERE s.id = ?1 AND s.user_id = ?2",
                [&sid, &uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
        })
        .await?;
    match row {
        None => Err(AppError::unauthorized()),
        Some((true, _, _)) => Err(AppError::code(ErrorCode::AccountDisabled)),
        Some((false, email, is_admin)) => Ok(AuthUser {
            uid: claims.uid,
            sid: claims.sid,
            email,
            is_admin,
        }),
    }
}

impl FromRequestParts<State> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &State) -> Result<Self, AppError> {
        bearer_user(state, &parts.headers).await
    }
}

/// An `AuthUser` who is an admin; others get `forbidden`.
pub(crate) struct AdminUser(pub AuthUser);

impl FromRequestParts<State> for AdminUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &State) -> Result<Self, AppError> {
        let user = bearer_user(state, &parts.headers).await?;
        if !user.is_admin {
            return Err(AppError::code(ErrorCode::Forbidden));
        }
        Ok(AdminUser(user))
    }
}
