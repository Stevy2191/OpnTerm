// SPDX-License-Identifier: GPL-3.0-or-later
//! Client errors and the text the app shows for them.

use opnterm_proto::hub::UPDATE_TO_SYNC;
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
    /// Neither an acceptable email address nor an acceptable user name.
    BadLoginName,
    /// Not an acceptable user name.
    BadUsername,
    /// The temporary password of an account the installer made, in a
    /// client that cannot choose the master password itself.
    AccountSetupOnWeb,
    /// The server (or the account's vault header) asked for weaker
    /// password hashing than this client allows. Nothing was derived or sent.
    WeakKdf,
    /// The current master password (checked on this device against the
    /// cached vault header, or refused by the server) is not right.
    WrongPassword,
    /// The session is over (the refresh token was refused): sign in again.
    SignedOut,
    /// Two-factor cannot be turned off: the server requires it.
    TwoFactorLocked,
    /// Two-factor was already off (turned off on another computer).
    TwoFactorAlreadyOff,
    /// The account's password was changed on another computer: the header
    /// cached here is out of date. Sign in again with the new password.
    PasswordChangedElsewhere,
    /// Not a recovery key (a typo: its checksum does not match).
    RecoveryKeyInvalid,
    /// The recovery key does not open the account of that address.
    RecoveryKeyWrong,
    /// Two-factor is on: the reset needs a code from the app or a
    /// recovery code too.
    TwoFactorCodeNeeded,
    /// The server's answer did not make sense.
    Protocol(String),
    /// The server was put back to older data than this device has (its
    /// update was undone, or a backup restored). Nothing was changed: the
    /// person decides whether this device follows. `at`: when, in Unix
    /// seconds, if the server tells.
    ServerWentBack {
        at: Option<i64>,
    },
    /// A rule holds the action, but nobody who may approve it has set up
    /// approvals yet (#110): nothing was sent.
    NobodyCanApprove,
    /// The server shows another key for an approver than the one this
    /// device pinned (#110): nothing was sealed or sent.
    ApproverKeyChanged {
        email: String,
        pinned: String,
        served: String,
    },
    /// A request's details do not open on this device (not sealed to this
    /// account, or damaged).
    ApprovalUnreadable,
    /// A synced item was written by a newer OpnTerm (a format this app
    /// does not know). It is left alone; this device keeps its own copy.
    NewerFormat {
        found: u16,
    },
    Vault(VaultError),
    /// Nothing was handed to the server: its sessions key is not the one
    /// this device pinned (or there is none to use).
    SessionsKey(crate::pin::KeyProblem),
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
        Some(v) if v > API_VERSION => UPDATE_TO_SYNC.into(),
        Some(_) => "This server speaks an older version of OpnTerm\u{2019}s protocol. Update \
             the server."
            .into(),
        None => UPDATE_TO_SYNC.into(),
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
        matches!(self, Self::SignedOut)
            || matches!(
                self.code(),
                Some(ErrorCode::Unauthorized | ErrorCode::AccountDisabled)
            )
    }

    /// What the app shows. Never includes keys, tokens or the password.
    pub fn user_message(&self) -> String {
        match self {
            Self::ServerWentBack { .. } => "This server was put back to how it was before an \
                 update, so it holds older data than this device. Sync waits until you choose."
                .into(),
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
            Self::BadLoginName => "Enter your email address or user name.".into(),
            Self::BadUsername => format!(
                "A user name is 1 to {} letters, digits, dots, dashes or underscores, starting \
                 with a letter or a digit.",
                opnterm_proto::USERNAME_MAX
            ),
            Self::AccountSetupOnWeb => "This is the temporary password from the installer. Open \
                 the server\u{2019}s address in a browser and sign in there once to choose your \
                 master password, then sign in here with it."
                .into(),
            Self::WeakKdf => "This server asked for weaker password protection than OpnTerm \
                 allows, so nothing was sent. Ask the server\u{2019}s admin, or update OpnTerm."
                .into(),
            Self::WrongPassword => "That is not the current master password.".into(),
            Self::SignedOut => "You are signed out. Sign in again.".into(),
            Self::SessionsKey(p) => p.user_message(),
            Self::TwoFactorAlreadyOff => "Two-factor is already off.".into(),
            Self::PasswordChangedElsewhere => "This account\u{2019}s password changed since \
                 this computer last saw it \u{2014} sign in again with the current master \
                 password."
                .into(),
            Self::TwoFactorLocked => {
                "This server requires two-factor sign-in, so it cannot be turned off.".into()
            }
            Self::RecoveryKeyInvalid => "That is not a recovery key. Check it for typos: it \
                 has 53 letters and digits in groups of 4."
                .into(),
            Self::RecoveryKeyWrong => "That recovery key does not open the account with this \
                 email address. Check both. (An account that has not signed in since its \
                 server was updated to OpnTerm 0.4.0 cannot use its recovery key yet; ask the \
                 server\u{2019}s admin.)"
                .into(),
            Self::TwoFactorCodeNeeded => "Two-factor sign-in is on for this account: enter a \
                 code from your authenticator app, or one of your recovery codes."
                .into(),
            Self::ApproverKeyChanged {
                email,
                pinned,
                served,
            } => format!(
                "The server shows another approval key for {email}, so nothing was sent. It \
                 was {pinned} and is now {served}. If {email} did not set up approvals again, \
                 the server may be compromised. Compare with {email}, then trust the new key \
                 under Approvals \u{203a} Keys."
            ),
            Self::NobodyCanApprove => "A rule holds this for approval, but nobody who may \
                 approve it has set up approvals yet: they need to sign in to this server with \
                 an up-to-date OpnTerm first. Nothing was run."
                .into(),
            Self::ApprovalUnreadable => "This request\u{2019}s details do not open on this \
                 device, so it cannot be shown or approved here."
                .into(),
            Self::Protocol(_) => {
                "The server sent an answer OpnTerm does not understand. Is this an OpnTerm \
                 server?"
                    .into()
            }
            Self::NewerFormat { .. } => "Some items were saved by a newer OpnTerm on another \
                 device. Update OpnTerm to sync them."
                .into(),
            Self::Vault(VaultError::WrongPassword | VaultError::Tampered) => {
                "The account\u{2019}s vault could not be unlocked with this master password.".into()
            }
            Self::Vault(_) => "The account\u{2019}s vault data is damaged.".into(),
            Self::Api(e) => api_text(e),
        }
    }
}

/// Longest server-written text shown.
const MAX_SERVER_TEXT: usize = 200;

/// Text written by the server, made safe to show: no control or
/// bidirectional-override characters, at most 200 characters.
pub fn server_text(s: &str) -> String {
    let bidi = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let clean: String = s
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !bidi(*c))
        .collect();
    let clean = clean.trim();
    if clean.chars().count() > MAX_SERVER_TEXT {
        let mut t: String = clean.chars().take(MAX_SERVER_TEXT).collect();
        t.push('\u{2026}');
        t
    } else {
        clean.to_string()
    }
}

fn api_text(e: &ApiError) -> String {
    match e.code {
        ErrorCode::InvalidCredentials => "Wrong email, user name or master password.".into(),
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
        ErrorCode::UsernameTaken => "Another account has this user name. Choose another.".into(),
        ErrorCode::ApprovalNeeded => "An approval rule holds this. Ask for approval first.".into(),
        ErrorCode::WorkspaceShared => {
            "This workspace is shared now. It goes on at the next sync.".into()
        }
        ErrorCode::WorkspaceMoved | ErrorCode::NotMoved => opnterm_proto::hub::NOT_MOVED.into(),
        ErrorCode::WorkspaceTaken => "Another device already switched this workspace over. It \
             goes on at the next sync."
            .into(),
        ErrorCode::AccountDisabled => {
            "This account is disabled. Ask the server\u{2019}s admin.".into()
        }
        ErrorCode::UnsupportedApiVersion => version_text(None),
        ErrorCode::TwoFactorRequired => "This server requires two-factor sign-in.".into(),
        ErrorCode::Unauthorized => "You are signed out. Sign in again.".into(),
        ErrorCode::Forbidden => "Your account is not allowed to do that.".into(),
        ErrorCode::NotFound => "The server does not offer this. Is it an OpnTerm server?".into(),
        ErrorCode::BadRequest => format!(
            "The server refused the request. The server said: \u{201c}{}\u{201d}",
            server_text(&e.message)
        ),
        ErrorCode::Internal => "The server had an internal error. Try again later.".into(),
        ErrorCode::QuotaExceeded => "Your account on this server is full. Delete items you no \
             longer need, or ask the server\u{2019}s admin."
            .into(),
        ErrorCode::PayloadTooLarge => "This is too large for the server to store.".into(),
        ErrorCode::RelayRefused => format!(
            "The server does not connect to this host. {}",
            server_text(&e.message)
        ),
        ErrorCode::RelayBusy => format!(
            "Too many connections are open. Close one and try again. {}",
            server_text(&e.message)
        ),
        ErrorCode::ServerSessionsOff => "This server is too old to open sessions for every \
             account. Update it."
            .into(),
        ErrorCode::SessionsKeyChanged => "The server\u{2019}s key changed. Check it in Settings, \
             Workspaces, before you connect."
            .into(),
        ErrorCode::ServerSessionsBusy => format!(
            "You have as many sessions running on the server as it allows. End one in \
             \u{201c}Running on the server\u{201d} first. {}",
            server_text(&e.message)
        ),
        ErrorCode::Unknown => format!(
            "The server refused the request. Updating OpnTerm may help. The server said: \
             \u{201c}{}\u{201d}",
            server_text(&e.message)
        ),
    }
}
