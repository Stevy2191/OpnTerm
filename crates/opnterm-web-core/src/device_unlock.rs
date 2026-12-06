// SPDX-License-Identifier: GPL-3.0-or-later
//! Passkey unlock on this device (#91), for sign-in passkeys from passkey
//! managers without PRF (Bitwarden): a passkey sign-in, or the passkey's
//! answer on the lock screen, opens the vault without the master password.
//!
//! Turning it on takes the master password once: it gives the two keys
//! the password stands for (as for the PRF unlock in [`crate::passkey`]).
//! They are sealed twice:
//!
//! 1. under a random 32-byte part the server keeps for this device, and
//!    hands out only with a valid answer from the passkey it was set up
//!    with (`opnterm_vault::seal_server_keys`, bound to the account);
//! 2. then, by the page, under a key this browser keeps and cannot export
//!    (WebCrypto, `static/passkey.js`).
//!
//! So the server's part alone opens nothing (it never sees the sealed
//! keys), and this browser's storage alone opens nothing (it never keeps
//! the server's part). Changing the master password, removing the
//! passkey, signing out, turning it off, or an admin turning it off for
//! the server removes the server's part.

use opnterm_proto::B64;
use opnterm_sync::SyncError;
use opnterm_vault::{KdfParams, ServerKeys, VaultError, VaultHeader};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::passkey::PasskeyError;

/// Where the record is kept (IndexedDB, this page's origin).
pub const STORE_KEY: &str = "opnterm.device-unlock";
/// Bumped when the record's shape changes; an older one is dropped.
pub const FORMAT: u32 = 1;

/// Binds the sealed keys to their account, apart from PRF unlock's.
fn context(user: &Uuid) -> Vec<u8> {
    [b"device-unlock\0".as_slice(), user.as_bytes()].concat()
}

/// Seals `keys` (from [`crate::passkey::keys_for`]) under the server's
/// part: what the page then seals again under this browser's own key.
pub fn seal(server_part: &[u8], user: &Uuid, keys: &ServerKeys) -> Result<Vec<u8>, SyncError> {
    Ok(opnterm_vault::seal_server_keys(
        server_part,
        &context(user),
        keys,
    )?)
}

/// This device's passkey unlock, for one account of this server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceUnlockRecord {
    pub format: u32,
    pub user: Uuid,
    pub email: String,
    /// The server's id for it (the part it keeps).
    pub id: Uuid,
    /// The salt and hashing settings the keys were derived with: if the
    /// account's differ, the password was changed.
    pub kdf_salt: B64,
    pub kdf: KdfParams,
    /// [`seal`]'s output, sealed again by this browser's own key.
    pub sealed: B64,
    /// When it was set up (ms since 1970).
    pub created_ms: i64,
}

impl DeviceUnlockRecord {
    pub fn new(
        user: Uuid,
        email: &str,
        id: Uuid,
        header: &VaultHeader,
        sealed: Vec<u8>,
        now_ms: i64,
    ) -> DeviceUnlockRecord {
        DeviceUnlockRecord {
            format: FORMAT,
            user,
            email: email.to_string(),
            id,
            kdf_salt: B64(header.salt.to_vec()),
            kdf: header.kdf,
            sealed: B64(sealed),
            created_ms: now_ms,
        }
    }

    /// The keys, from the server's part and what this browser's key
    /// opened of [`DeviceUnlockRecord::sealed`].
    pub fn keys(&self, server_part: &[u8], inner: &[u8]) -> Result<ServerKeys, PasskeyError> {
        opnterm_vault::open_server_keys(server_part, &context(&self.user), inner).map_err(|e| {
            match e {
                VaultError::Tampered => PasskeyError::Refused,
                _ => PasskeyError::Unreadable,
            }
        })
    }

    /// Whether the account's header is still the one the keys open.
    pub fn matches(&self, header: &VaultHeader) -> bool {
        self.kdf_salt.as_bytes() == header.salt.as_slice() && self.kdf == header.kdf
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A stored record, if it is in this format.
    pub fn from_json(json: &str) -> Option<DeviceUnlockRecord> {
        serde_json::from_str::<DeviceUnlockRecord>(json)
            .ok()
            .filter(|r| r.format == FORMAT && r.kdf_salt.as_bytes().len() == 16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passkey::keys_for;
    use opnterm_vault::create_server_vault;

    const PW: &str = "a long master password for the test";
    const KDF: KdfParams = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };

    #[test]
    fn sealed_under_both_parts() {
        let (vault, header, _, _) = create_server_vault(PW, KDF).unwrap();
        let keys = keys_for(PW, &header).unwrap();
        let user = Uuid::from_u128(7);
        let server = [3u8; 32];
        let inner = seal(&server, &user, &keys).unwrap();
        // The page seals `inner` again; here it is kept as it is.
        let rec = DeviceUnlockRecord::new(
            user,
            "me@example.com",
            Uuid::from_u128(8),
            &header,
            inner.clone(),
            5,
        );
        let back = DeviceUnlockRecord::from_json(&rec.to_json()).unwrap();
        assert_eq!(back, rec);
        assert!(back.matches(&header));

        let opened = back.keys(&server, &inner).unwrap();
        let v = header.unlock_with_server_keys(&opened).unwrap();
        let id = Uuid::new_v4();
        assert_eq!(
            v.decrypt_item(id, 1, &vault.encrypt_item(id, 1, b"x"))
                .unwrap(),
            b"x"
        );
        // Another server part, another account, or PRF unlock's sealing
        // of the same keys: refused.
        assert_eq!(
            back.keys(&[4u8; 32], &inner).err(),
            Some(PasskeyError::Refused)
        );
        let mut other = back.clone();
        other.user = Uuid::from_u128(9);
        assert_eq!(
            other.keys(&server, &inner).err(),
            Some(PasskeyError::Refused)
        );
        let prf_sealed = opnterm_vault::seal_server_keys(&server, user.as_bytes(), &keys).unwrap();
        assert_eq!(
            back.keys(&server, &prf_sealed).err(),
            Some(PasskeyError::Refused)
        );

        let (_, newer, _, _) = create_server_vault("another password entirely", KDF).unwrap();
        assert!(!back.matches(&newer));
        let mut old = rec;
        old.format = 0;
        assert!(DeviceUnlockRecord::from_json(&old.to_json()).is_none());
    }
}
