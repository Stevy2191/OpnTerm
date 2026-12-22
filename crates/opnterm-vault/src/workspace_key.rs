// SPDX-License-Identifier: GPL-3.0-or-later
//! The key of one server workspace. Its items are sealed with it instead of
//! the account key, so the server (and later the workspace's members) can be
//! given this workspace without the rest of the account.

use chacha20poly1305::aead::Generate;
use hkdf::Hkdf;
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    VaultError,
    aead::{item_aad, open, seal},
    kdf::Key32,
};

/// Domain separation of the fingerprint. Changing it makes every stored
/// fingerprint look like another key.
const FINGERPRINT_INFO: &[u8] = b"opnterm workspace key id";

/// A workspace's random 32-byte key, zeroized on drop.
pub struct WorkspaceKey(Key32);

impl WorkspaceKey {
    pub fn generate() -> WorkspaceKey {
        WorkspaceKey(Key32(Zeroizing::new(<[u8; 32]>::generate())))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> WorkspaceKey {
        WorkspaceKey(Key32::from_bytes(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    /// Another handle on the same key. Not `Clone`, so copies stand out.
    pub fn duplicate(&self) -> WorkspaceKey {
        WorkspaceKey::from_bytes(*self.as_bytes())
    }

    /// Tells the same key handed over again from another key. Derived one
    /// way, so it says nothing about the key itself.
    pub fn fingerprint(&self) -> String {
        let mut id = [0u8; 16];
        Hkdf::<Sha256>::new(None, self.as_bytes())
            .expand(FINGERPRINT_INFO, &mut id)
            .expect("16 bytes is a valid HKDF-SHA256 length");
        let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
        format!("wk:{hex}")
    }

    /// Seals an item of workspace `ws`: it opens only as that item, version
    /// and workspace.
    pub fn encrypt_item(&self, id: Uuid, version: u64, ws: Uuid, plain: &[u8]) -> Vec<u8> {
        seal(&self.0, &workspace_item_aad(id, version, ws), plain)
    }

    pub fn decrypt_item(
        &self,
        id: Uuid,
        version: u64,
        ws: Uuid,
        sealed: &[u8],
    ) -> Result<Vec<u8>, VaultError> {
        open(&self.0, &workspace_item_aad(id, version, ws), sealed)
    }
}

impl std::fmt::Debug for WorkspaceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkspaceKey(<redacted>)")
    }
}

/// Associated data of a workspace's item:
/// `item_id (16) || version (u64 BE) || workspace_id (16)`.
pub fn workspace_item_aad(id: Uuid, version: u64, ws: Uuid) -> [u8; 40] {
    let mut aad = [0u8; 40];
    aad[..24].copy_from_slice(&item_aad(id, version));
    aad[24..].copy_from_slice(ws.as_bytes());
    aad
}
