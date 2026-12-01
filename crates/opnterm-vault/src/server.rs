// SPDX-License-Identifier: GPL-3.0-or-later
//! Server-account key derivation (header format 2).
//!
//! `master = Argon2id(password, salt, params)` (never leaves this module);
//! `vault = HKDF-SHA256(master, info = "opnterm vault")` unwraps the account key;
//! `auth  = HKDF-SHA256(master, info = "opnterm auth")` is sent to the server.
use crate::{
    SERVER_FORMAT, UnlockedVault, VaultError, VaultHeader,
    aead::seal,
    header::{ACCOUNT_KEY_AAD, account_key_from},
    kdf::{KdfParams, Key32, derive_key},
    recovery::RecoveryKey,
};
use chacha20poly1305::aead::Generate;
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

const VAULT_INFO: &[u8] = b"opnterm vault";
const AUTH_INFO: &[u8] = b"opnterm auth";

/// The authentication key sent to the server. The only key material allowed to
/// leave the device. Not `Clone`; redacted `Debug`.
pub struct AuthKey(Zeroizing<[u8; 32]>);

impl AuthKey {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for AuthKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthKey(<redacted>)")
    }
}

/// Both keys derived from one Argon2id run.
pub struct ServerKeys {
    pub vault: Key32,
    pub auth: AuthKey,
}

impl std::fmt::Debug for ServerKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServerKeys(<redacted>)")
    }
}

fn expand(master: &Key32, info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, master.as_bytes())
        .expand(info, out.as_mut())
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    out
}

/// Derive the vault key and the auth key from a password with one Argon2id run.
pub fn derive_server_keys(
    password: &str,
    salt: &[u8; 16],
    kdf: &KdfParams,
) -> Result<ServerKeys, VaultError> {
    if !kdf.is_sane() {
        return Err(VaultError::Malformed);
    }
    let master = derive_key(password.as_bytes(), salt, kdf)?;
    let vault = Key32(expand(&master, VAULT_INFO));
    let auth = AuthKey(expand(&master, AUTH_INFO));
    Ok(ServerKeys { vault, auth })
}

/// Auth key only, for sign-in when just the prelogin salt and params are known.
pub fn derive_auth_key(
    password: &str,
    salt: &[u8; 16],
    kdf: &KdfParams,
) -> Result<AuthKey, VaultError> {
    Ok(derive_server_keys(password, salt, kdf)?.auth)
}

/// Auth key using the salt and params of a header.
pub fn auth_key_for(password: &str, header: &VaultHeader) -> Result<AuthKey, VaultError> {
    derive_auth_key(password, &header.salt, &header.kdf)
}

/// Create a new server-account vault (format 2).
pub fn create_server_vault(
    password: &str,
    kdf: KdfParams,
) -> Result<(UnlockedVault, VaultHeader, RecoveryKey, AuthKey), VaultError> {
    if !kdf.is_sane() {
        return Err(VaultError::Malformed);
    }
    let account_key = Key32::from_bytes(<[u8; 32]>::generate());
    let salt = <[u8; 16]>::generate();
    let keys = derive_server_keys(password, &salt, &kdf)?;
    let recovery = RecoveryKey::generate();
    let header = VaultHeader {
        format: SERVER_FORMAT,
        kdf,
        salt,
        by_password: seal(&keys.vault, ACCOUNT_KEY_AAD, account_key.as_bytes()),
        by_recovery: seal(recovery.key(), ACCOUNT_KEY_AAD, account_key.as_bytes()),
    };
    Ok((UnlockedVault { account_key }, header, recovery, keys.auth))
}

impl VaultHeader {
    pub fn is_server(&self) -> bool {
        self.format == SERVER_FORMAT
    }

    /// Unlock a format-2 vault and return the auth key from the same Argon2 run.
    pub fn unlock_server(&self, password: &str) -> Result<(UnlockedVault, AuthKey), VaultError> {
        if self.format != SERVER_FORMAT {
            return Err(VaultError::Malformed);
        }
        let keys = derive_server_keys(password, &self.salt, &self.kdf)?;
        let vault = account_key_from(&keys.vault, &self.by_password)?;
        Ok((vault, keys.auth))
    }

    /// Unlock a format-2 vault with keys already derived (from the salt and
    /// params the server returned at prelogin), without a second Argon2 run.
    /// The caller must have derived `keys` with this header's salt and params.
    pub fn unlock_with_server_keys(&self, keys: &ServerKeys) -> Result<UnlockedVault, VaultError> {
        if self.format != SERVER_FORMAT || !self.kdf.is_sane() {
            return Err(VaultError::Malformed);
        }
        account_key_from(&keys.vault, &self.by_password)
    }
}

impl UnlockedVault {
    /// Re-seal the account key under a new password (format 2, fresh salt).
    /// Keeps `by_recovery`; returns the new auth key to send to the server.
    pub fn change_server_password(
        &self,
        header: &VaultHeader,
        new_password: &str,
    ) -> Result<(VaultHeader, AuthKey), VaultError> {
        let kdf = if header.kdf.is_sane() {
            header.kdf
        } else {
            KdfParams::default()
        };
        self.change_server_password_with(header, new_password, kdf)
    }

    /// [`Self::change_server_password`] with new KDF parameters (the
    /// client's current default when the password changes).
    pub fn change_server_password_with(
        &self,
        header: &VaultHeader,
        new_password: &str,
        kdf: KdfParams,
    ) -> Result<(VaultHeader, AuthKey), VaultError> {
        if header.format != SERVER_FORMAT || !kdf.is_sane() {
            return Err(VaultError::Malformed);
        }
        let salt = <[u8; 16]>::generate();
        let keys = derive_server_keys(new_password, &salt, &kdf)?;
        let new = VaultHeader {
            format: SERVER_FORMAT,
            kdf,
            salt,
            by_password: seal(&keys.vault, ACCOUNT_KEY_AAD, self.account_key.as_bytes()),
            by_recovery: header.by_recovery.clone(),
        };
        Ok((new, keys.auth))
    }
}
