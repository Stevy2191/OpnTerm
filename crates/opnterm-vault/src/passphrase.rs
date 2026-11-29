// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    VaultError,
    aead::{open, seal},
    kdf::{KdfParams, derive_key},
};
use chacha20poly1305::aead::Generate;

const SALT_LEN: usize = 16;
const HEADER_LEN: usize = SALT_LEN + 12;

/// Layout: `salt(16) || m_kib,t,p (3 x u32 BE) || seal(...)`. The header
/// (salt and params) is bound as AAD so it cannot be altered.
/// No length policy is enforced here; callers own that.
pub fn seal_with_passphrase(passphrase: &str, plaintext: &[u8]) -> Vec<u8> {
    let params = KdfParams::default();
    let salt: [u8; SALT_LEN] = <[u8; SALT_LEN]>::generate();
    let key =
        derive_key(passphrase.as_bytes(), &salt, &params).expect("default KDF params are valid");
    let mut out = Vec::with_capacity(HEADER_LEN + plaintext.len() + 40);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&params.m_kib.to_be_bytes());
    out.extend_from_slice(&params.t.to_be_bytes());
    out.extend_from_slice(&params.p.to_be_bytes());
    let sealed = seal(&key, &out[..HEADER_LEN], plaintext);
    out.extend_from_slice(&sealed);
    out
}

pub fn open_with_passphrase(passphrase: &str, data: &[u8]) -> Result<Vec<u8>, VaultError> {
    if data.len() < HEADER_LEN {
        return Err(VaultError::Malformed);
    }
    let salt: [u8; SALT_LEN] = data[..SALT_LEN].try_into().expect("length checked");
    let word = |i: usize| {
        u32::from_be_bytes(
            data[SALT_LEN + i * 4..SALT_LEN + i * 4 + 4]
                .try_into()
                .expect("length checked"),
        )
    };
    let params = KdfParams {
        m_kib: word(0),
        t: word(1),
        p: word(2),
    };
    if !params.is_sane() {
        return Err(VaultError::Malformed);
    }
    let key = derive_key(passphrase.as_bytes(), &salt, &params)?;
    open(&key, &data[..HEADER_LEN], &data[HEADER_LEN..])
}
