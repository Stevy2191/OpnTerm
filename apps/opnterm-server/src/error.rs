// SPDX-License-Identifier: AGPL-3.0-or-later
//! API errors. Messages are fixed strings, or (`Told`) built only from what
//! the user sent: never secrets, hashes or SQL text.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use opnterm_proto::{ApiError, ErrorCode};

#[derive(Debug)]
pub enum AppError {
    Api(ErrorCode, &'static str),
    /// A message that names what the user asked for (a relay target).
    Told(ErrorCode, String),
    /// Another device registered another key for the workspace first; the
    /// kept key's fingerprint.
    Taken(String),
    /// Too busy; retry after this many seconds.
    RateLimited(u64),
    /// Too many failed attempts (rate limit or lockout); retry after this many seconds.
    TooManyAttempts(u64),
    /// Logged server-side only; the client sees a generic message.
    Internal(String),
}

impl AppError {
    pub fn bad_request(msg: &'static str) -> Self {
        Self::Api(ErrorCode::BadRequest, msg)
    }

    pub fn unauthorized() -> Self {
        Self::Api(ErrorCode::Unauthorized, "sign in again")
    }

    pub fn internal(e: impl std::fmt::Display) -> Self {
        Self::Internal(e.to_string())
    }

    pub fn code(code: ErrorCode) -> Self {
        let msg = match code {
            ErrorCode::InvalidCredentials => "wrong email, user name or password",
            ErrorCode::AccountDisabled => "this account is disabled",
            ErrorCode::RegistrationClosed => "registration is closed; ask an admin for an invite",
            ErrorCode::InviteInvalid => "the invite is not valid or has expired",
            ErrorCode::SetupTokenInvalid => "the setup link is not valid",
            ErrorCode::EmailTaken => "an account with this email already exists",
            ErrorCode::UsernameTaken => "another account has this user name",
            ErrorCode::UnsupportedApiVersion => opnterm_proto::hub::UPDATE_TO_SYNC,
            ErrorCode::NotFound => "not found",
            ErrorCode::Unauthorized => "sign in again",
            ErrorCode::Forbidden => "this needs an admin account",
            ErrorCode::TotpInvalid => "the code is not valid",
            ErrorCode::TwoFactorRequired => "two-factor authentication is required on this server",
            ErrorCode::QuotaExceeded => "the account is over its storage quota",
            ErrorCode::PayloadTooLarge => "request body too large",
            _ => "request failed",
        };
        Self::Api(code, msg)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Api(code, msg) => write!(f, "{code:?}: {msg}"),
            Self::Told(code, msg) => write!(f, "{code:?}: {msg}"),
            Self::Taken(fp) => write!(f, "workspace taken by key {fp}"),
            Self::RateLimited(s) => write!(f, "rate limited ({s} s)"),
            Self::TooManyAttempts(s) => write!(f, "too many attempts ({s} s)"),
            Self::Internal(e) => write!(f, "{e}"),
        }
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        Self::internal(e)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let key_fp = match &self {
            Self::Taken(fp) => Some(fp.clone()),
            _ => None,
        };
        let (code, message, retry_after): (_, std::borrow::Cow<'static, str>, _) = match self {
            Self::Api(code, msg) => (code, msg.into(), None),
            Self::Told(code, msg) => (code, msg.into(), None),
            Self::Taken(_) => (
                ErrorCode::WorkspaceTaken,
                "another device handed over this workspace's key first".into(),
                None,
            ),
            Self::RateLimited(secs) => (
                ErrorCode::RateLimited,
                "the server is busy; try again shortly".into(),
                Some(secs),
            ),
            Self::TooManyAttempts(secs) => (
                ErrorCode::RateLimited,
                "too many attempts; try again later".into(),
                Some(secs),
            ),
            Self::Internal(e) => {
                tracing::error!("internal error: {e}");
                (ErrorCode::Internal, "internal server error".into(), None)
            }
        };
        let status =
            StatusCode::from_u16(code.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = ApiError {
            code,
            message: message.into_owned(),
            retry_after,
            key_fp,
        };
        let mut res = (status, Json(body)).into_response();
        if let Some(secs) = retry_after {
            res.headers_mut()
                .insert(axum::http::header::RETRY_AFTER, secs.into());
        }
        res
    }
}
