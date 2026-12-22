// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

mod account_recovery;
pub mod admin_recovery;
mod aead;
pub mod approvals;
mod autolock;
pub mod biometric;
mod header;
mod kdf;
pub mod login_unlock;
mod passphrase;
mod recovery;
mod server;
#[cfg(feature = "test-util")]
pub mod test_util;
mod workspace_key;

pub use account_recovery::{RecoveryAuth, Reset, SEALED_ACCOUNT_KEY_LEN, open_with_recovery};
pub use aead::{item_aad, open, seal};
pub use autolock::{AutoLock, SleepDetector};
pub use header::{PasswordUnlocker, UnlockedVault, Unlocker, VaultHeader, create_vault};
pub use kdf::{KdfParams, Key32, derive_key};
pub use passphrase::{
    open_with_passphrase, open_with_passphrase_aad, seal_with_passphrase, seal_with_passphrase_aad,
};
pub use recovery::RecoveryKey;
pub use server::{
    AuthKey, ServerKeys, auth_key_for, create_server_vault, derive_auth_key, derive_server_keys,
    open_server_keys, seal_server_keys,
};
pub use workspace_key::{WorkspaceKey, workspace_item_aad};

/// Header format of a local (password-only) vault.
pub const LOCAL_FORMAT: u16 = 1;
/// Header format of a server-account vault (vault key and auth key via HKDF).
pub const SERVER_FORMAT: u16 = 2;

/// Errors from vault primitives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    WrongPassword,
    /// Wrong key or modified ciphertext (indistinguishable by design).
    Tampered,
    Malformed,
    Kdf(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPassword => write!(f, "wrong password"),
            Self::Tampered => write!(f, "data is corrupted or the key is wrong"),
            Self::Malformed => write!(f, "malformed vault data"),
            Self::Kdf(e) => write!(f, "key derivation failed: {e}"),
        }
    }
}

impl std::error::Error for VaultError {}
