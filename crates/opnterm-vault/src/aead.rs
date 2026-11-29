// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{VaultError, kdf::Key32};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Generate, Payload},
};
use uuid::Uuid;

const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

/// Associated data for a vault item: `item_id (16) || version (u64 BE)`.
pub fn item_aad(id: Uuid, version: u64) -> [u8; 24] {
    let mut aad = [0u8; 24];
    aad[..16].copy_from_slice(id.as_bytes());
    aad[16..].copy_from_slice(&version.to_be_bytes());
    aad
}

/// Encrypt; returns `nonce(24) || ciphertext+tag`. Nonce is random per call.
pub fn seal(key: &Key32, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    let nonce = XNonce::generate();
    let ct = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .expect("XChaCha20Poly1305 encryption cannot fail for in-memory input");
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

/// Decrypt data produced by [`seal`]. Wrong key, wrong AAD and tampering all
/// yield `Tampered`.
pub fn open(key: &Key32, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, VaultError> {
    if sealed.len() < NONCE_LEN + TAG_LEN {
        return Err(VaultError::Malformed);
    }
    let (nonce, ct) = sealed.split_at(NONCE_LEN);
    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    cipher
        .decrypt(
            &XNonce::try_from(nonce).map_err(|_| VaultError::Malformed)?,
            Payload { msg: ct, aad },
        )
        .map_err(|_| VaultError::Tampered)
}
