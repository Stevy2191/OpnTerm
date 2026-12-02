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
mod client;
pub mod engine;
pub mod envelope;
mod error;
mod flows;
pub mod merge;
#[cfg(feature = "test-util")]
pub mod testing;
mod transport;

pub use account::{
    Busy, SharedSession, admin_backup_probe, admin_backup_run, admin_backup_status,
    admin_create_invite, admin_new_backup_key, admin_set_backup, admin_set_disabled,
    admin_set_settings, admin_settings, admin_users, change_password, confirm_two_factor,
    disable_two_factor, fresh_access, pull_items, push_items, sign_out, start_two_factor,
};
pub use address::{JoinToken, ServerAddress, UrlSecurity, parse_join_token, url_security};
pub use client::ServerClient;
pub use engine::{
    AccountStore, NetRequest, NetResponse, Round, RoundReport, SessionNet, SyncNet, SyncStore,
    run_round, sync_round,
};
pub use envelope::Envelope;
pub use error::{SyncError, server_text};
pub use flows::{
    CreateOutcome, PendingSignIn, RefreshOutcome, Session, SignInOutcome, SignedIn, check_server,
    complete_totp, confirm_totp_setup, confirm_totp_setup_signed_in, create_account,
    create_account_with, logout, refresh_if_needed, resume_session, sign_in, start_totp_setup,
    start_totp_setup_signed_in,
};
pub use merge::{Merged, merge};
pub use transport::{HttpTransport, Method, Transport};

/// Sent as `User-Agent`.
pub const USER_AGENT: &str = concat!("OpnTerm/", env!("CARGO_PKG_VERSION"));

/// Unix time in seconds.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
