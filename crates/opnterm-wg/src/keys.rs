// SPDX-License-Identifier: GPL-3.0-or-later
//! WireGuard keys as `wg genkey` and `wg pubkey` write them: 32 bytes in
//! base64. Each device makes its own private key for a network; it never
//! leaves the device.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use opnterm_core::secret::Secret;
use zeroize::Zeroizing;

use crate::x25519::{PublicKey, StaticSecret};

/// A key that is not 32 bytes of base64.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadKey;

impl std::fmt::Display for BadKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a WireGuard key (44 characters of base64)")
    }
}

impl std::error::Error for BadKey {}

/// The 32 bytes of a base64 key.
pub fn decode(key: &str) -> Result<Zeroizing<[u8; 32]>, BadKey> {
    let bytes = Zeroizing::new(STANDARD.decode(key.trim()).map_err(|_| BadKey)?);
    let mut out = Zeroizing::new([0u8; 32]);
    if bytes.len() != out.len() {
        return Err(BadKey);
    }
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// A new private key, clamped like `wg genkey` does.
pub fn generate() -> Secret {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(bytes.as_mut()).expect("the system's random number generator");
    bytes[0] &= 248;
    bytes[31] &= 127;
    bytes[31] |= 64;
    Secret::from(STANDARD.encode(bytes.as_ref()))
}

/// The public key of a private key, as the router needs it.
pub fn public_key(private: &Secret) -> Result<String, BadKey> {
    let secret = StaticSecret::from(*decode(private.expose())?);
    Ok(STANDARD.encode(PublicKey::from(&secret).as_bytes()))
}
