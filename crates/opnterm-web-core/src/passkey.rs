// SPDX-License-Identifier: GPL-3.0-or-later
//! Unlocking with a passkey instead of the master password, in this
//! browser only (phase W7).
//!
//! Turning it on takes the master password once: it gives the two keys the
//! password stands for (the vault key and the server sign-in key, from one
//! Argon2 run). A new passkey's WebAuthn PRF output, which only that
//! passkey can produce and only after the person is verified (fingerprint,
//! face, PIN), seals them (`opnterm_vault::seal_server_keys`). The sealed
//! keys stay in this browser's storage; the server learns nothing new.
//!
//! Later the passkey unlocks the vault, and after a reload signs in with the
//! kept sign-in key (two-factor still applies), without the password and
//! without the slow Argon2 run. A password changed on another device makes
//! the kept keys useless (found at sign-in, before anything is sent).
//! Signing out or turning it off deletes them.

use opnterm_proto::B64;
use opnterm_sync::SyncError;
use opnterm_vault::{KdfParams, ServerKeys, VaultError, VaultHeader, derive_server_keys};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Where the record is kept (IndexedDB, this page's origin).
pub const STORE_KEY: &str = "opnterm.passkey";
/// Bumped when the record's shape changes; an older one is dropped.
pub const FORMAT: u32 = 1;
/// The PRF input's length (any length works; 32 random bytes).
pub const PRF_SALT_LEN: usize = 32;

/// A passkey set up in this browser, for one account of this server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PasskeyRecord {
    pub format: u32,
    pub user: Uuid,
    pub email: String,
    /// The WebAuthn credential id (the passkey to ask for).
    pub credential: B64,
    /// The PRF input.
    pub prf_salt: B64,
    /// The salt and hashing settings the keys were derived with: if the
    /// account's differ, the password was changed.
    pub kdf_salt: B64,
    pub kdf: KdfParams,
    /// Both keys, sealed under the PRF output and bound to `user`.
    pub sealed: B64,
    /// When it was set up (ms since 1970).
    pub created_ms: i64,
}

/// The keys the master password stands for, checked against the account's
/// vault header (so a typo is "wrong password", not a useless passkey).
/// One Argon2 run.
pub fn keys_for(password: &str, header: &VaultHeader) -> Result<ServerKeys, SyncError> {
    let keys = derive_server_keys(password, &header.salt, &header.kdf)?;
    header
        .unlock_with_server_keys(&keys)
        .map_err(|_| SyncError::WrongPassword)?;
    Ok(keys)
}

impl PasskeyRecord {
    /// Seals `keys` (from [`keys_for`]) under the new passkey's PRF output.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        user: Uuid,
        email: &str,
        credential: Vec<u8>,
        prf_salt: Vec<u8>,
        prf: &[u8],
        header: &VaultHeader,
        keys: &ServerKeys,
        now_ms: i64,
    ) -> Result<PasskeyRecord, SyncError> {
        let sealed = opnterm_vault::seal_server_keys(prf, user.as_bytes(), keys)?;
        Ok(PasskeyRecord {
            format: FORMAT,
            user,
            email: email.to_string(),
            credential: B64(credential),
            prf_salt: B64(prf_salt),
            kdf_salt: B64(header.salt.to_vec()),
            kdf: header.kdf,
            sealed: B64(sealed),
            created_ms: now_ms,
        })
    }

    /// The keys, with the passkey's PRF output. Another passkey's output (or
    /// a changed record) is `PasskeyError::Refused`.
    pub fn keys(&self, prf: &[u8]) -> Result<ServerKeys, PasskeyError> {
        opnterm_vault::open_server_keys(prf, self.user.as_bytes(), self.sealed.as_bytes()).map_err(
            |e| match e {
                VaultError::Tampered => PasskeyError::Refused,
                _ => PasskeyError::Unreadable,
            },
        )
    }

    /// The salt the keys were derived with.
    pub fn salt(&self) -> Option<[u8; 16]> {
        self.kdf_salt.as_bytes().try_into().ok()
    }

    /// Whether the account's header is still the one the keys open.
    pub fn matches(&self, header: &VaultHeader) -> bool {
        self.salt() == Some(header.salt) && self.kdf == header.kdf
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A stored record, if it is in this format.
    pub fn from_json(json: &str) -> Option<PasskeyRecord> {
        serde_json::from_str::<PasskeyRecord>(json)
            .ok()
            .filter(|r| r.format == FORMAT && r.salt().is_some())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasskeyError {
    /// The PRF output does not open the keys: another passkey answered.
    Refused,
    /// The record is damaged.
    Unreadable,
}

impl PasskeyError {
    pub fn user_message(&self) -> &'static str {
        match self {
            PasskeyError::Refused => {
                "That passkey does not unlock this account here. Use the master password."
            }
            PasskeyError::Unreadable => {
                "The passkey setup in this browser is damaged. Use the master password, then set it up again."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_vault::create_server_vault;

    const PW: &str = "a long master password for the test";
    const KDF: KdfParams = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };

    #[test]
    fn set_up_kept_and_opened() {
        let (vault, header, _, _) = create_server_vault(PW, KDF).unwrap();
        assert!(matches!(
            keys_for("not it at all", &header),
            Err(SyncError::WrongPassword)
        ));
        let keys = keys_for(PW, &header).unwrap();
        let user = Uuid::from_u128(9);
        let prf = [5u8; 32];
        let rec = PasskeyRecord::new(
            user,
            "me@example.com",
            vec![1, 2, 3],
            vec![4; PRF_SALT_LEN],
            &prf,
            &header,
            &keys,
            1000,
        )
        .unwrap();
        // Kept as JSON, read back the same.
        let back = PasskeyRecord::from_json(&rec.to_json()).unwrap();
        assert_eq!(back, rec);
        assert!(back.matches(&header));
        // Nothing in it opens the vault without the passkey.
        assert!(!rec.to_json().contains("master"));

        let opened = back.keys(&prf).unwrap();
        let v = header.unlock_with_server_keys(&opened).unwrap();
        let id = Uuid::new_v4();
        let item = vault.encrypt_item(id, 1, b"x");
        assert_eq!(v.decrypt_item(id, 1, &item).unwrap(), b"x");
        assert_eq!(back.keys(&[6u8; 32]).err(), Some(PasskeyError::Refused));

        // Another account's record cannot be passed off as this one's.
        let mut other = back.clone();
        other.user = Uuid::from_u128(10);
        assert_eq!(other.keys(&prf).err(), Some(PasskeyError::Refused));

        // A new password elsewhere: the header no longer matches.
        let (_, newer, _, _) = create_server_vault("another password entirely", KDF).unwrap();
        assert!(!back.matches(&newer));

        // Older or damaged records are dropped.
        let mut old = rec.clone();
        old.format = 0;
        assert!(PasskeyRecord::from_json(&old.to_json()).is_none());
        assert!(PasskeyRecord::from_json("{}").is_none());
    }
}
