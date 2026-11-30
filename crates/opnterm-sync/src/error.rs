// SPDX-License-Identifier: GPL-3.0-or-later
//! Client errors and the text the app shows for them.

use opnterm_proto::{API_VERSION, ApiError, ErrorCode};
use opnterm_vault::VaultError;

#[derive(Debug, Clone, PartialEq)]
pub enum SyncError {
    /// The server could not be reached (DNS, TLS, timeout, gateway error).
    Network(String),
    /// The server answered with an API error.
    Api(ApiError),
    /// The server speaks another API version.
    UnsupportedServer {
        server_api: u32,
    },
    /// Not a usable server address.
    BadUrl,
    /// Not a setup or invite link or token.
    BadToken,
    /// Not an acceptable email address.
    BadEmail,
    /// The server's answer did not make sense.
    Protocol(String),
    Vault(VaultError),
}

impl From<VaultError> for SyncError {
    fn from(e: VaultError) -> Self {
        Self::Vault(e)
    }
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.user_message())
    }
}

impl std::error::Error for SyncError {}

fn wait_text(secs: u64) -> String {
    if secs >= 120 {
        format!("{} minutes", secs.div_ceil(60))
    } else if secs == 1 {
        "1 second".into()
    } else {
        format!("{secs} seconds")
    }
}

fn version_text(server_api: Option<u32>) -> String {
    match server_api {
        Some(v) if v > API_VERSION => "This server speaks a newer version of OpnTerm\u{2019}s \
             protocol. Update the app."
            .into(),
        Some(_) => "This server speaks an older version of OpnTerm\u{2019}s protocol. Update \
             the server."
            .into(),
        None => "This server speaks another version of OpnTerm\u{2019}s protocol. Update the \
             app or the server."
            .into(),
    }
}

impl SyncError {
    /// The API error code, if the server sent one.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Api(e) => Some(e.code),
            _ => None,
        }
    }

    /// The session is gone: the refresh token or access token was refused.
    pub fn is_signed_out(&self) -> bool {
        matches!(
            self.code(),
            Some(ErrorCode::Unauthorized | ErrorCode::AccountDisabled)
        )
    }

    /// What the app shows. Never includes keys, tokens or the password.
    pub fn user_message(&self) -> String {
        match self {
            Self::Network(detail) => {
                format!(
                    "Could not reach the server. Check the address and your connection. ({detail})"
                )
            }
            Self::UnsupportedServer { server_api } => version_text(Some(*server_api)),
            Self::BadUrl => "That is not a valid server address.".into(),
            Self::BadToken => {
                "That is not a valid setup or invite link. Paste the whole link.".into()
            }
            Self::BadEmail => "Enter a valid email address.".into(),
            Self::Protocol(_) => {
                "The server sent an answer OpnTerm does not understand. Is this an OpnTerm \
                 server?"
                    .into()
            }
            Self::Vault(VaultError::WrongPassword | VaultError::Tampered) => {
                "The account\u{2019}s vault could not be unlocked with this master password.".into()
            }
            Self::Vault(_) => "The account\u{2019}s vault data is damaged.".into(),
            Self::Api(e) => api_text(e),
        }
    }
}

fn api_text(e: &ApiError) -> String {
    match e.code {
        ErrorCode::InvalidCredentials => "Wrong email or master password.".into(),
        ErrorCode::TotpInvalid => "That code is not valid. Check your authenticator app and \
             try again."
            .into(),
        ErrorCode::RateLimited => match e.retry_after {
            Some(s) => format!("Too many attempts. Try again in {}.", wait_text(s.max(1))),
            None => "Too many attempts. Try again later.".into(),
        },
        ErrorCode::RegistrationClosed => "This server does not take new accounts. Ask its \
             admin for an invite link."
            .into(),
        ErrorCode::InviteInvalid => {
            "This invite link is not valid, was already used, or has expired.".into()
        }
        ErrorCode::SetupTokenInvalid => "This setup link is not valid or was already used.".into(),
        ErrorCode::EmailTaken => {
            "An account with this email already exists. Sign in instead.".into()
        }
        ErrorCode::AccountDisabled => {
            "This account is disabled. Ask the server\u{2019}s admin.".into()
        }
        ErrorCode::UnsupportedApiVersion => version_text(None),
        ErrorCode::TwoFactorRequired => "This server requires two-factor sign-in.".into(),
        ErrorCode::Unauthorized => "You are signed out. Sign in again.".into(),
        ErrorCode::Forbidden => "Your account is not allowed to do that.".into(),
        ErrorCode::NotFound => "The server does not offer this. Is it an OpnTerm server?".into(),
        ErrorCode::BadRequest => format!("The server refused the request: {}", e.message),
        ErrorCode::Internal => "The server had an internal error. Try again later.".into(),
        ErrorCode::Unknown => format!(
            "The server refused the request ({}). Updating OpnTerm may help.",
            e.message
        ),
    }
}
