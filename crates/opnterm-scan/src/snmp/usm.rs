// SPDX-License-Identifier: GPL-3.0-or-later
//! SNMPv3's user-based security (RFC 3414): keys from passwords, localized
//! to the switch's engine ID; HMAC-SHA-1-96 (RFC 3414) or
//! HMAC-SHA-256-192 (RFC 7860) authentication; AES-128 privacy in CFB
//! mode (RFC 3826). MD5 and DES are not offered: both are broken, and
//! every switch that has SNMPv3 has SHA and AES.

use aes::Aes128;
use aes::cipher::{Array, BlockCipherEncrypt};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// How messages are signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthProto {
    /// usmHMACSHAAuthProtocol.
    Sha1,
    /// usmHMAC192SHA256AuthProtocol.
    Sha256,
}

impl AuthProto {
    /// The length of a message's authentication parameter.
    pub fn mac_len(self) -> usize {
        match self {
            AuthProto::Sha1 => 12,
            AuthProto::Sha256 => 24,
        }
    }

    /// The key in the form the API keeps: `sha` or `sha256`.
    pub fn key(self) -> &'static str {
        match self {
            AuthProto::Sha1 => "sha",
            AuthProto::Sha256 => "sha256",
        }
    }

    pub fn from_key(k: &str) -> Option<AuthProto> {
        match k {
            "sha" => Some(AuthProto::Sha1),
            "sha256" => Some(AuthProto::Sha256),
            _ => None,
        }
    }

    fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            AuthProto::Sha1 => Sha1::digest(data).to_vec(),
            AuthProto::Sha256 => Sha256::digest(data).to_vec(),
        }
    }
}

/// How messages are encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivProto {
    /// usmAesCfb128Protocol.
    Aes128,
}

impl PrivProto {
    pub fn key(self) -> &'static str {
        "aes"
    }

    pub fn from_key(k: &str) -> Option<PrivProto> {
        (k == "aes").then_some(PrivProto::Aes128)
    }
}

/// The shortest password RFC 3414 allows.
pub const MIN_PASSWORD: usize = 8;

/// A password made into a key for the engine `engine_id` (RFC 3414 A.2):
/// the hash of a megabyte of the password repeated, then the hash of that
/// key, the engine ID and the key again.
pub fn localize(proto: AuthProto, password: &[u8], engine_id: &[u8]) -> Zeroizing<Vec<u8>> {
    let ku = Zeroizing::new(match proto {
        AuthProto::Sha1 => stretch::<Sha1>(password),
        AuthProto::Sha256 => stretch::<Sha256>(password),
    });
    let mut buf = Zeroizing::new(Vec::with_capacity(ku.len() * 2 + engine_id.len()));
    buf.extend_from_slice(&ku);
    buf.extend_from_slice(engine_id);
    buf.extend_from_slice(&ku);
    Zeroizing::new(proto.digest(&buf))
}

fn stretch<D: Digest>(password: &[u8]) -> Vec<u8> {
    let mut h = D::new();
    if password.is_empty() {
        return h.finalize().to_vec();
    }
    let mut block = [0u8; 64];
    let mut i = 0usize;
    for _ in 0..(1_048_576 / 64) {
        for b in block.iter_mut() {
            *b = password[i % password.len()];
            i += 1;
        }
        h.update(block);
    }
    h.finalize().to_vec()
}

/// The authentication parameter of `message` (whose own parameter is
/// still zeros): HMAC with the localized key, cut to the protocol's length.
pub fn sign(proto: AuthProto, key: &[u8], message: &[u8]) -> Vec<u8> {
    let full = match proto {
        AuthProto::Sha1 => {
            let mut m = <Hmac<Sha1> as KeyInit>::new_from_slice(key).expect("HMAC takes any key");
            m.update(message);
            m.finalize().into_bytes().to_vec()
        }
        AuthProto::Sha256 => {
            let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes any key");
            m.update(message);
            m.finalize().into_bytes().to_vec()
        }
    };
    full[..proto.mac_len()].to_vec()
}

/// `mac` signs `message` (its own parameter zeroed), in constant time.
pub fn verify(proto: AuthProto, key: &[u8], message: &[u8], mac: &[u8]) -> bool {
    let want = sign(proto, key, message);
    want.len() == mac.len() && want.iter().zip(mac).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
}

/// AES-128 in CFB-128 mode (RFC 3826): the IV is the engine's boots and
/// time and the message's 8-byte salt; the key is the localized privacy
/// key's first 16 bytes. Encrypts when `encrypt`, else decrypts.
pub fn aes_cfb(key: &[u8], boots: u32, time: u32, salt: &[u8; 8], data: &mut [u8], encrypt: bool) {
    let mut k = [0u8; 16];
    k.copy_from_slice(&key[..16]);
    let cipher = Aes128::new(&Array::from(k));
    k.fill(0);
    let mut iv = [0u8; 16];
    iv[..4].copy_from_slice(&boots.to_be_bytes());
    iv[4..8].copy_from_slice(&time.to_be_bytes());
    iv[8..].copy_from_slice(salt);
    let mut feedback = Array::from(iv);
    for chunk in data.chunks_mut(16) {
        let mut stream = feedback;
        cipher.encrypt_block(&mut stream);
        let mut next = [0u8; 16];
        for (i, b) in chunk.iter_mut().enumerate() {
            let c = if encrypt {
                *b ^= stream[i];
                *b
            } else {
                let c = *b;
                *b ^= stream[i];
                c
            };
            next[i] = c;
        }
        feedback = Array::from(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// RFC 3414 A.3.2: "maplesyrup", engine ID 00..02.
    #[test]
    fn rfc_3414_sha_key_localization() {
        let engine = [0u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
        let k = localize(AuthProto::Sha1, b"maplesyrup", &engine);
        assert_eq!(hex(&k), "6695febc9288e36282235fc7151f128497b38f3f");
    }

    /// RFC 7860's algorithm with SHA-256 (the same steps); the value was
    /// worked out separately with Python's hashlib.
    #[test]
    fn sha256_key_localization() {
        let engine = [0u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
        let k = localize(AuthProto::Sha256, b"maplesyrup", &engine);
        assert_eq!(
            hex(&k),
            "8982e0e549e866db361a6b625d84cccc11162d453ee8ce3a6445c2d6776f0f8b"
        );
    }

    #[test]
    fn signatures_and_cfb_round_trip() {
        let key = localize(AuthProto::Sha1, b"authpassword", b"engine");
        let mac = sign(AuthProto::Sha1, &key, b"message");
        assert_eq!(mac.len(), 12);
        assert!(verify(AuthProto::Sha1, &key, b"message", &mac));
        assert!(!verify(AuthProto::Sha1, &key, b"messagf", &mac));
        let salt = [1, 2, 3, 4, 5, 6, 7, 8];
        let plain = b"a scoped PDU that is not a multiple of sixteen".to_vec();
        let mut data = plain.clone();
        aes_cfb(&key, 3, 1000, &salt, &mut data, true);
        assert_ne!(data, plain);
        aes_cfb(&key, 3, 1000, &salt, &mut data, false);
        assert_eq!(data, plain);
    }

    /// RFC 3686's AES-128 test key and block through CFB's first block:
    /// CFB's first output is AES(IV) XOR plain (NIST SP 800-38A F.3.13).
    #[test]
    fn cfb_matches_nist() {
        let key = [
            0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf,
            0x4f, 0x3c,
        ];
        // IV 000102030405060708090a0b0c0d0e0f = boots 0x00010203, time
        // 0x04050607, salt 08..0f.
        let salt = [0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f];
        let mut data = vec![
            0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96, 0xe9, 0x3d, 0x7e, 0x11, 0x73, 0x93,
            0x17, 0x2a, 0xae, 0x2d, 0x8a, 0x57, 0x1e, 0x03, 0xac, 0x9c, 0x9e, 0xb7, 0x6f, 0xac,
            0x45, 0xaf, 0x8e, 0x51,
        ];
        aes_cfb(&key, 0x0001_0203, 0x0405_0607, &salt, &mut data, true);
        assert_eq!(
            hex(&data),
            "3b3fd92eb72dad20333449f8e83cfb4ac8a64537a0b3a93fcde3cdad9f1ce58b"
        );
    }
}
