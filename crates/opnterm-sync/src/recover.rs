// SPDX-License-Identifier: GPL-3.0-or-later
//! "Forgot master password": a new one set with the personal recovery key,
//! before sign-in.
//!
//! The server hands out the account key sealed by the recovery key (or a
//! decoy); it is opened here, and the proof derived from the account key
//! shows the server the recovery key was right. The new password's header
//! is made here with a new recovery key. Neither key, nor either password,
//! leaves this device.

use crate::account::definite;
use crate::blocking;
use crate::client::ServerClient;
use crate::error::SyncError;
use crate::transport::Transport;
use opnterm_proto::{B64, ErrorCode, KdfParamsWire, RecoveryResetRequest, normalize_email};
use opnterm_vault::{RecoveryKey, VaultError, open_with_recovery};
use zeroize::Zeroizing;

/// Sets `new_password` with the recovery key typed as `recovery_key`. With
/// two-factor on, `code` is a code from the app or a recovery code (else
/// `TwoFactorCodeNeeded`). Returns the new recovery key: show it once (the
/// old one no longer works). Every session of the account ends; sign in
/// again with the new password.
pub async fn reset_with_recovery_key<T: Transport>(
    client: &ServerClient<T>,
    email: &str,
    recovery_key: &str,
    new_password: &str,
    code: Option<&str>,
) -> Result<RecoveryKey, SyncError> {
    let email = normalize_email(email).ok_or(SyncError::BadEmail)?;
    let key = RecoveryKey::parse(recovery_key).map_err(|_| SyncError::RecoveryKeyInvalid)?;
    let start = client.recovery_start(&email).await?;
    // A wrong key, or a decoy for an address without an account (or one
    // that was never enrolled), does not open it. The key typed is the
    // personal recovery key, or a one-time code from an admin (admin
    // recovery), which opens `handoff` instead.
    let vault = match open_with_recovery(start.sealed.as_bytes(), &key) {
        Ok(v) => Ok(v),
        Err(e) => match &start.handoff {
            Some(h) => open_with_recovery(h.as_bytes(), &key).map_err(|_| e),
            None => Err(e),
        },
    }
    .map_err(|e| match e {
        VaultError::WrongPassword | VaultError::Tampered | VaultError::Malformed => {
            SyncError::RecoveryKeyWrong
        }
        e => SyncError::Vault(e),
    })?;
    drop(key);
    let kdf = client.new_kdf();
    client.check_kdf(&kdf)?;
    let pw = Zeroizing::new(new_password.to_string());
    let proof = B64(vault.recovery_auth().as_bytes().to_vec());
    let reset = blocking(move || vault.reset_server_password(&pw, kdf)).await??;
    let header_bytes =
        serde_json::to_vec(&reset.header).map_err(|e| SyncError::Protocol(e.to_string()))?;
    let req = RecoveryResetRequest {
        email: email.clone(),
        recovery_auth: proof,
        new_auth_key: B64(reset.auth.as_bytes().to_vec()),
        new_salt: B64(reset.header.salt.to_vec()),
        new_kdf: KdfParamsWire {
            m_kib: kdf.m_kib,
            t: kdf.t,
            p: kdf.p,
        },
        new_vault_header: B64(header_bytes),
        new_sealed: B64(reset.header.by_recovery.clone()),
        totp_code: code
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_string),
    };
    match client.recovery_reset(&req).await {
        Ok(()) => Ok(reset.recovery),
        Err(e) => match e.code() {
            Some(ErrorCode::InvalidCredentials) => Err(SyncError::RecoveryKeyWrong),
            Some(ErrorCode::TwoFactorRequired) => Err(SyncError::TwoFactorCodeNeeded),
            _ if definite(&e) => Err(e),
            // No clear answer: the reset may have been applied. The salt
            // the server now gives for the address says (it is the new
            // header's, chosen at random here).
            _ => match client.prelogin(&email).await {
                Ok(p) if p.salt.as_bytes() == reset.header.salt => Ok(reset.recovery),
                _ => Err(e),
            },
        },
    }
}
