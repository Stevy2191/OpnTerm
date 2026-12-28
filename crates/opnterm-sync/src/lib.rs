// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Client for the OpnTerm sync server: the HTTP transport, one method per
//! API endpoint ([`ServerClient`]) and the account flows (create an
//! account, sign in, two-factor, token refresh).
//!
//! The master password never leaves this crate's flows: they derive the
//! vault key and the auth key on the device (`opnterm-vault`) and send only
//! the auth key and the sealed vault header.

mod account;
mod address;
mod admin_recovery;
pub mod approvals;
#[cfg(not(target_arch = "wasm32"))]
pub mod attach;
mod client;
pub mod discovery;
pub mod engine;
pub mod envelope;
mod error;
mod flows;
pub mod hand_over;
pub mod history;
pub mod host_shares;
pub mod hub_move;
pub mod hub_work;
pub mod members;
pub mod merge;
pub mod notify;
pub mod passkey;
pub mod pin;
mod recover;
pub mod server_page;
pub mod server_run;
pub mod server_tabs;
pub mod shared;
pub mod snapshot;
#[cfg(feature = "test-util")]
pub mod testing;
mod transport;
pub mod went_back;

pub use account::{
    Busy, SharedSession, account_preferences, admin_backup_probe, admin_backup_run,
    admin_backup_status, admin_create_invite, admin_new_backup_key, admin_relay_log,
    admin_reset_two_factor, admin_server_sessions_log, admin_set_backup, admin_set_disabled,
    admin_set_settings, admin_settings, admin_update_rollback, admin_update_run,
    admin_update_status, admin_users, change_password, confirm_two_factor, disable_two_factor,
    end_server_session, enroll_recovery_key, fresh_access, pull_items, push_items, relay_ticket,
    remember, running_server_sessions, server_session_exec, server_session_ticket, server_sessions,
    set_account_preferences, set_username, sign_out, start_server_session, start_two_factor,
};
pub use address::{JoinToken, ServerAddress, UrlSecurity, parse_join_token, url_security};
pub use admin_recovery::{
    AdminRecoveryNotice, admin_recovery_approve, admin_recovery_deny, admin_recovery_disable,
    admin_recovery_enable, admin_recovery_notice, admin_recovery_prepare, enroll_admin_recovery,
    request_admin_recovery,
};
pub use client::{ServerClient, error_of};
#[cfg(feature = "store")]
pub use engine::{AccountStore, SharedStore};
pub use engine::{
    NetRequest, NetResponse, Round, RoundReport, SessionNet, SyncNet, SyncStore, check_rollback,
    drive, follow_round, item_key, open_kept, run_round, sync_round,
};
pub use envelope::Envelope;
pub use error::{SyncError, server_text};
pub use flows::{
    CreateOutcome, PendingAccountSetup, PendingSignIn, RefreshOutcome, Session, SignInOutcome,
    SignedIn, check_server, complete_account_setup, complete_account_setup_with, complete_totp,
    confirm_totp_setup, confirm_totp_setup_signed_in, create_account, create_account_with, logout,
    refresh_if_needed, resume_from_cookie, resume_session, sign_in, sign_in_with_keys,
    start_totp_setup, start_totp_setup_signed_in,
};
pub use merge::{Merged, merge};
pub use recover::reset_with_recovery_key;
#[cfg(not(target_arch = "wasm32"))]
pub use transport::HttpTransport;
pub use transport::{MAX_RESPONSE, Method, Transport, needs_version_header, request_timeout_secs};

/// Sent as `User-Agent`.
pub const USER_AGENT: &str = concat!("OpnTerm/", env!("CARGO_PKG_VERSION"));

/// Unix time in seconds (std's clock panics in a browser; `web-time` is
/// std's on other targets).
pub fn unix_now() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Runs blocking key derivation off the async runtime.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn blocking<R: Send + 'static>(
    f: impl FnOnce() -> R + Send + 'static,
) -> Result<R, SyncError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| SyncError::Protocol("key derivation was interrupted".into()))
}

/// In a browser there is no thread pool to hand it to: it runs here (the
/// web client runs these flows in a Web Worker, off the page's thread).
#[cfg(target_arch = "wasm32")]
pub(crate) async fn blocking<R: Send + 'static>(
    f: impl FnOnce() -> R + Send + 'static,
) -> Result<R, SyncError> {
    Ok(f())
}
