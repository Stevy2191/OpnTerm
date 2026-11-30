// SPDX-License-Identifier: GPL-3.0-or-later
//! Errors crossing into Kotlin. They become exceptions whose message is the
//! text below, ready to show to the user.

use opnterm_state::DataError;
use opnterm_vault::VaultError;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
#[uniffi(flat_error)]
pub enum MobileError {
    /// The master password or recovery key is wrong.
    WrongPassword,
    /// The vault is locked (or not set up yet).
    Locked,
    /// No host, workspace or session with that id.
    NotFound,
    /// Bad input from the caller (e.g. an empty address).
    Invalid(String),
    /// Reading or writing the database failed.
    Storage(String),
}

impl std::fmt::Display for MobileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPassword => f.write_str("Wrong password"),
            Self::Locked => f.write_str("The vault is locked"),
            Self::NotFound => f.write_str("Not found"),
            Self::Invalid(m) | Self::Storage(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for MobileError {}

impl From<DataError> for MobileError {
    fn from(e: DataError) -> Self {
        match e {
            DataError::Locked => Self::Locked,
            DataError::Vault(VaultError::WrongPassword) => Self::WrongPassword,
            other => Self::Storage(other.to_string()),
        }
    }
}

impl From<VaultError> for MobileError {
    fn from(e: VaultError) -> Self {
        match e {
            VaultError::WrongPassword => Self::WrongPassword,
            other => Self::Storage(other.to_string()),
        }
    }
}
