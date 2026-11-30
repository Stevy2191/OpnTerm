// SPDX-License-Identifier: GPL-3.0-or-later
use crate::VaultError;
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroizing;

/// Argon2id cost parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KdfParams {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            m_kib: 65536,
            t: 3,
            p: 1,
        }
    }
}

impl KdfParams {
    /// Upper bounds accepted when reading params from untrusted data.
    pub(crate) const MAX_M_KIB: u32 = 1024 * 1024; // 1 GiB
    pub(crate) const MAX_T: u32 = 20;
    pub(crate) const MAX_P: u32 = 16;

    /// At least as strong as `floor` in every parameter (memory, passes,
    /// lanes). Lanes only add parallelism, so `p` just has to be >= 1.
    pub fn at_least(&self, floor: &KdfParams) -> bool {
        self.m_kib >= floor.m_kib && self.t >= floor.t && self.p >= 1
    }

    /// At least as strong as this client's default: a server (or a
    /// tampered header) must not talk the client into weaker password
    /// hashing, which would make the auth key and the sealed vault key
    /// cheaper to brute-force.
    pub fn meets_client_minimum(&self) -> bool {
        self.at_least(&KdfParams::default())
    }

    /// True when the values are sane enough to run on untrusted input.
    pub(crate) fn is_sane(&self) -> bool {
        (1..=Self::MAX_P).contains(&self.p)
            && self.m_kib >= 8 * self.p // Argon2 requires m >= 8 * p
            && self.m_kib <= Self::MAX_M_KIB
            && (1..=Self::MAX_T).contains(&self.t)
    }
}

/// A 32-byte symmetric key, zeroized on drop.
pub struct Key32(pub(crate) Zeroizing<[u8; 32]>);

impl Key32 {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for Key32 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key32(<redacted>)")
    }
}

/// Derive a 32-byte key from a password with Argon2id (v0x13).
pub fn derive_key(
    password: &[u8],
    salt: &[u8; 16],
    params: &KdfParams,
) -> Result<Key32, VaultError> {
    #[cfg(feature = "test-util")]
    crate::test_util::count_derivation();
    let p = Params::new(params.m_kib, params.t, params.p, Some(32))
        .map_err(|e| VaultError::Kdf(e.to_string()))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, p);
    let mut out = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(password, salt, out.as_mut())
        .map_err(|e| VaultError::Kdf(e.to_string()))?;
    Ok(Key32(out))
}
