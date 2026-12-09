// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    LOCAL_FORMAT, SERVER_FORMAT, VaultError,
    aead::{item_aad, open, seal},
    kdf::{KdfParams, Key32, derive_key},
    recovery::RecoveryKey,
};
use chacha20poly1305::aead::Generate;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) const ACCOUNT_KEY_AAD: &[u8] = b"opnterm-account-key-v1";

/// Persisted vault header. Holds the account key sealed twice: under the
/// password-derived key and under the recovery key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultHeader {
    pub format: u16,
    pub kdf: KdfParams,
    pub salt: [u8; 16],
    pub by_password: Vec<u8>,
    pub by_recovery: Vec<u8>,
}

/// An unlocked vault. Holds the account key; not `Clone`, redacted `Debug`.
pub struct UnlockedVault {
    pub(crate) account_key: Key32,
}

impl UnlockedVault {
    /// A second handle to the same key. Workspaces restored from a backup
    /// share one master password (and recovery key): each keeps its own
    /// handle, as every workspace does.
    pub fn duplicate(&self) -> UnlockedVault {
        UnlockedVault {
            account_key: Key32::from_bytes(*self.account_key.as_bytes()),
        }
    }
}

impl std::fmt::Debug for UnlockedVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnlockedVault(<redacted>)")
    }
}

pub(crate) fn account_key_from(
    sealed_key: &Key32,
    sealed: &[u8],
) -> Result<UnlockedVault, VaultError> {
    let plain = Zeroizing::new(match open(sealed_key, ACCOUNT_KEY_AAD, sealed) {
        Ok(p) => p,
        Err(VaultError::Tampered) => return Err(VaultError::WrongPassword),
        Err(e) => return Err(e),
    });
    let bytes: [u8; 32] = plain
        .as_slice()
        .try_into()
        .map_err(|_| VaultError::Malformed)?;
    Ok(UnlockedVault {
        account_key: Key32::from_bytes(bytes),
    })
}

/// Create a new vault: returns the unlocked vault, its header, and the
/// recovery key (to be shown to the user once).
pub fn create_vault(
    password: &str,
    kdf: KdfParams,
) -> Result<(UnlockedVault, VaultHeader, RecoveryKey), VaultError> {
    if !kdf.is_sane() {
        return Err(VaultError::Malformed);
    }
    let account_key = Key32::from_bytes(<[u8; 32]>::generate());
    let salt = <[u8; 16]>::generate();
    let pw_key = derive_key(password.as_bytes(), &salt, &kdf)?;
    let recovery = RecoveryKey::generate();
    let header = VaultHeader {
        format: LOCAL_FORMAT,
        kdf,
        salt,
        by_password: seal(&pw_key, ACCOUNT_KEY_AAD, account_key.as_bytes()),
        by_recovery: seal(recovery.key(), ACCOUNT_KEY_AAD, account_key.as_bytes()),
    };
    Ok((UnlockedVault { account_key }, header, recovery))
}

impl VaultHeader {
    fn check(&self) -> Result<(), VaultError> {
        if !matches!(self.format, LOCAL_FORMAT | SERVER_FORMAT) || !self.kdf.is_sane() {
            return Err(VaultError::Malformed);
        }
        Ok(())
    }

    pub fn unlock(&self, password: &str) -> Result<UnlockedVault, VaultError> {
        self.check()?;
        if self.format == SERVER_FORMAT {
            let keys = crate::server::derive_server_keys(password, &self.salt, &self.kdf)?;
            return account_key_from(&keys.vault, &self.by_password);
        }
        let key = derive_key(password.as_bytes(), &self.salt, &self.kdf)?;
        account_key_from(&key, &self.by_password)
    }

    pub fn unlock_with_recovery(&self, key: &RecoveryKey) -> Result<UnlockedVault, VaultError> {
        self.check()?;
        account_key_from(key.key(), &self.by_recovery)
    }
}

impl UnlockedVault {
    /// Re-seal the account key under a new password (fresh salt). Keeps
    /// `by_recovery`. If `header.kdf` is not sane, default params are used.
    ///
    /// Local (format 1) vaults only: a server vault's password changes with
    /// [`UnlockedVault::change_server_password`], so the server gets the new
    /// auth key; a server header here is refused with `Malformed`.
    pub fn change_password(
        &self,
        header: &VaultHeader,
        new_password: &str,
    ) -> Result<VaultHeader, VaultError> {
        if header.format == SERVER_FORMAT {
            return Err(VaultError::Malformed);
        }
        let kdf = if header.kdf.is_sane() {
            header.kdf
        } else {
            KdfParams::default()
        };
        let salt = <[u8; 16]>::generate();
        let (kdf, key) = match derive_key(new_password.as_bytes(), &salt, &kdf) {
            Ok(k) => (kdf, k),
            Err(_) => {
                let d = KdfParams::default();
                let k = derive_key(new_password.as_bytes(), &salt, &d)
                    .expect("default KDF params are valid");
                (d, k)
            }
        };
        Ok(VaultHeader {
            format: LOCAL_FORMAT,
            kdf,
            salt,
            by_password: seal(&key, ACCOUNT_KEY_AAD, self.account_key.as_bytes()),
            by_recovery: header.by_recovery.clone(),
        })
    }

    pub fn encrypt_item(&self, id: Uuid, version: u64, plaintext: &[u8]) -> Vec<u8> {
        seal(&self.account_key, &item_aad(id, version), plaintext)
    }

    pub fn decrypt_item(
        &self,
        id: Uuid,
        version: u64,
        sealed: &[u8],
    ) -> Result<Vec<u8>, VaultError> {
        open(&self.account_key, &item_aad(id, version), sealed)
    }

    /// Seals a run history entry (#108) with a key of its own, derived
    /// from the account key, bound to the entry's id: an entry can't pass
    /// for a synced item, or for another entry.
    pub fn encrypt_history(&self, id: Uuid, plaintext: &[u8]) -> Vec<u8> {
        seal(&self.history_key(), &history_aad(id), plaintext)
    }

    pub fn decrypt_history(&self, id: Uuid, sealed: &[u8]) -> Result<Vec<u8>, VaultError> {
        open(&self.history_key(), &history_aad(id), sealed)
    }

    fn history_key(&self) -> Key32 {
        let mut out = Zeroizing::new([0u8; 32]);
        hkdf::Hkdf::<sha2::Sha256>::new(None, self.account_key.as_bytes())
            .expand(HISTORY_INFO, out.as_mut())
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        Key32::from_bytes(*out)
    }
}

const HISTORY_INFO: &[u8] = b"opnterm run history";

fn history_aad(id: Uuid) -> Vec<u8> {
    let mut aad = b"opnterm run history v1".to_vec();
    aad.extend_from_slice(id.as_bytes());
    aad
}

/// Source of unlock credentials (password now; biometrics later).
pub trait Unlocker {
    fn unlock(&self, header: &VaultHeader) -> Result<UnlockedVault, VaultError>;
}

pub struct PasswordUnlocker(Zeroizing<String>);

impl PasswordUnlocker {
    pub fn new(password: String) -> Self {
        Self(Zeroizing::new(password))
    }
}

impl std::fmt::Debug for PasswordUnlocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PasswordUnlocker(<redacted>)")
    }
}

impl Unlocker for PasswordUnlocker {
    fn unlock(&self, header: &VaultHeader) -> Result<UnlockedVault, VaultError> {
        header.unlock(&self.0)
    }
}
