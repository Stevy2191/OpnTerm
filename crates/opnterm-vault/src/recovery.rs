// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{VaultError, kdf::Key32};
use chacha20poly1305::aead::Generate;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Recovery key: 32 random bytes shown to the user once.
pub struct RecoveryKey(pub(crate) Key32);

impl std::fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryKey(<redacted>)")
    }
}

fn checksum(key: &[u8; 32]) -> u8 {
    Sha256::digest(key)[0]
}

/// Crockford base32, big-endian bit order, final group zero-padded.
fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in data {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
        }
        acc &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(ALPHABET[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn decode_char(c: char) -> Option<u8> {
    let c = match c.to_ascii_uppercase() {
        'I' | 'L' => '1',
        'O' => '0',
        c => c,
    };
    ALPHABET
        .iter()
        .position(|&a| a as char == c)
        .map(|i| i as u8)
}

impl RecoveryKey {
    pub fn generate() -> Self {
        Self(Key32::from_bytes(<[u8; 32]>::generate()))
    }

    pub(crate) fn key(&self) -> &Key32 {
        &self.0
    }

    /// 33 bytes (key + checksum) -> 53 Crockford chars, groups of 4 with `-`.
    pub fn to_display(&self) -> String {
        let mut raw = Zeroizing::new([0u8; 33]);
        raw[..32].copy_from_slice(self.0.as_bytes());
        raw[32] = checksum(self.0.as_bytes());
        let s = encode(raw.as_ref());
        let mut out = String::with_capacity(s.len() + s.len() / 4);
        for (i, c) in s.chars().enumerate() {
            if i > 0 && i % 4 == 0 {
                out.push('-');
            }
            out.push(c);
        }
        out
    }

    pub fn parse(s: &str) -> Result<Self, VaultError> {
        let mut vals = Vec::with_capacity(53);
        for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            vals.push(decode_char(c).ok_or(VaultError::Malformed)?);
        }
        if vals.len() != 53 {
            return Err(VaultError::Malformed);
        }
        let mut raw = Zeroizing::new(Vec::with_capacity(34));
        let (mut acc, mut bits) = (0u32, 0u32);
        for v in vals {
            acc = (acc << 5) | v as u32;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                raw.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        // 53*5 = 265 bits = 33 bytes + 1 pad bit, which must be zero.
        if raw.len() != 33 || acc != 0 {
            return Err(VaultError::Malformed);
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&raw[..32]);
        let key = Key32::from_bytes(key);
        if checksum(key.as_bytes()) != raw[32] {
            return Err(VaultError::Malformed);
        }
        Ok(Self(key))
    }
}
