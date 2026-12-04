// SPDX-License-Identifier: GPL-3.0-or-later
//! Resetting a forgotten master password of a server account with its
//! personal recovery key.
//!
//! The header's `by_recovery` is the account key sealed by the recovery key.
//! The server keeps a copy of it (`sealed`) to hand out before sign-in: it is
//! useless without the 256-bit recovery key. To prove the recovery key was
//! used, the client sends `recovery_auth = HKDF-SHA256(account key, info
//! "opnterm recovery auth")`, which the server stores only as a hash. Any
//! unlocked device of the account can compute it, so accounts made before
//! this existed are enrolled at their next sign-in or sync.
//!
//! A reset seals the account key under the new password (fresh salt) and a
//! new recovery key; items are not re-encrypted.
use crate::{
    SERVER_FORMAT, UnlockedVault, VaultError, VaultHeader,
    aead::seal,
    header::{ACCOUNT_KEY_AAD, account_key_from},
    kdf::KdfParams,
    recovery::RecoveryKey,
    server::{AuthKey, derive_server_keys},
};
use chacha20poly1305::aead::Generate;
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

const RECOVERY_AUTH_INFO: &[u8] = b"opnterm recovery auth";

/// Length of a sealed account key (nonce, key, tag), as in `by_recovery`.
pub const SEALED_ACCOUNT_KEY_LEN: usize = 24 + 32 + 16;

/// Proof that the account key is known, for the server's recovery check.
/// Not `Clone`; redacted `Debug`.
pub struct RecoveryAuth(Zeroizing<[u8; 32]>);

impl RecoveryAuth {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for RecoveryAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryAuth(<redacted>)")
    }
}

/// What a reset sends: the new header, the auth key of the new password,
/// and the new recovery key (show it once).
pub struct Reset {
    pub header: VaultHeader,
    pub auth: AuthKey,
    pub recovery: RecoveryKey,
}

impl std::fmt::Debug for Reset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reset(<redacted>)")
    }
}

/// Opens the account key the server handed out (`sealed`, the header's
/// `by_recovery`) with the recovery key. A wrong key, or a decoy for an
/// unknown address, gives `WrongPassword`.
pub fn open_with_recovery(sealed: &[u8], key: &RecoveryKey) -> Result<UnlockedVault, VaultError> {
    account_key_from(key.key(), sealed)
}

impl UnlockedVault {
    /// The recovery proof of this account (the same on every device).
    pub fn recovery_auth(&self) -> RecoveryAuth {
        let mut out = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, self.account_key.as_bytes())
            .expand(RECOVERY_AUTH_INFO, out.as_mut())
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        RecoveryAuth(out)
    }

    /// A new server header for `new_password` (fresh salt, `kdf`) and a new
    /// recovery key.
    pub fn reset_server_password(
        &self,
        new_password: &str,
        kdf: KdfParams,
    ) -> Result<Reset, VaultError> {
        if !kdf.is_sane() {
            return Err(VaultError::Malformed);
        }
        let salt = <[u8; 16]>::generate();
        let keys = derive_server_keys(new_password, &salt, &kdf)?;
        let recovery = RecoveryKey::generate();
        let header = VaultHeader {
            format: SERVER_FORMAT,
            kdf,
            salt,
            by_password: seal(&keys.vault, ACCOUNT_KEY_AAD, self.account_key.as_bytes()),
            by_recovery: seal(recovery.key(), ACCOUNT_KEY_AAD, self.account_key.as_bytes()),
        };
        Ok(Reset {
            header,
            auth: keys.auth,
            recovery,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create_server_vault;

    fn fast() -> KdfParams {
        KdfParams {
            m_kib: 8,
            t: 1,
            p: 1,
        }
    }

    #[test]
    fn the_recovery_key_resets_the_password_and_keeps_the_items() {
        let (vault, header, recovery, _) = create_server_vault("old password", fast()).unwrap();
        assert_eq!(header.by_recovery.len(), SEALED_ACCOUNT_KEY_LEN);
        let item = vault.encrypt_item(uuid::Uuid::nil(), 1, b"host");

        let opened = open_with_recovery(&header.by_recovery, &recovery).unwrap();
        assert_eq!(
            opened.recovery_auth().as_bytes(),
            vault.recovery_auth().as_bytes()
        );
        let reset = opened
            .reset_server_password("new password", fast())
            .unwrap();
        assert!(reset.header.is_server());
        let (again, auth) = reset.header.unlock_server("new password").unwrap();
        assert_eq!(auth.as_bytes(), reset.auth.as_bytes());
        assert_eq!(
            again.decrypt_item(uuid::Uuid::nil(), 1, &item).unwrap(),
            b"host"
        );
        assert!(reset.header.unlock_server("old password").is_err());
        // The new recovery key works, the old one no longer does.
        assert!(open_with_recovery(&reset.header.by_recovery, &reset.recovery).is_ok());
        assert!(matches!(
            open_with_recovery(&reset.header.by_recovery, &recovery),
            Err(VaultError::WrongPassword)
        ));
        // The proof stays the same: it comes from the account key.
        assert_eq!(
            again.recovery_auth().as_bytes(),
            vault.recovery_auth().as_bytes()
        );
    }

    #[test]
    fn a_decoy_or_wrong_key_does_not_open() {
        let recovery = RecoveryKey::generate();
        assert!(matches!(
            open_with_recovery(&[7u8; SEALED_ACCOUNT_KEY_LEN], &recovery),
            Err(VaultError::WrongPassword)
        ));
        assert!(open_with_recovery(&[], &recovery).is_err());
    }

    #[test]
    fn the_proof_differs_per_account_and_from_the_account_key() {
        let (a, ..) = create_server_vault("one password", fast()).unwrap();
        let (b, ..) = create_server_vault("one password", fast()).unwrap();
        assert_ne!(a.recovery_auth().as_bytes(), b.recovery_auth().as_bytes());
        assert_ne!(a.recovery_auth().as_bytes(), a.account_key.as_bytes());
    }
}
