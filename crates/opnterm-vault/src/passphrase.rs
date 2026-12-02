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
    seal_with_passphrase_aad(passphrase, &[], plaintext)
}

/// [`seal_with_passphrase`], also binding `extra_aad` (for example an outer
/// file header) so changing it makes [`open_with_passphrase_aad`] fail. The
/// AAD is `extra_aad || salt || params`; with an empty `extra_aad` the
/// output is the same as [`seal_with_passphrase`].
pub fn seal_with_passphrase_aad(passphrase: &str, extra_aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let params = KdfParams::default();
    let salt: [u8; SALT_LEN] = <[u8; SALT_LEN]>::generate();
    let key =
        derive_key(passphrase.as_bytes(), &salt, &params).expect("default KDF params are valid");
    let mut out = Vec::with_capacity(HEADER_LEN + plaintext.len() + 40);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&params.m_kib.to_be_bytes());
    out.extend_from_slice(&params.t.to_be_bytes());
    out.extend_from_slice(&params.p.to_be_bytes());
    let mut aad = extra_aad.to_vec();
    aad.extend_from_slice(&out[..HEADER_LEN]);
    let sealed = seal(&key, &aad, plaintext);
    out.extend_from_slice(&sealed);
    out
}

pub fn open_with_passphrase(passphrase: &str, data: &[u8]) -> Result<Vec<u8>, VaultError> {
    open_with_passphrase_aad(passphrase, &[], data)
}

/// Opens what [`seal_with_passphrase_aad`] sealed with the same `extra_aad`.
pub fn open_with_passphrase_aad(
    passphrase: &str,
    extra_aad: &[u8],
    data: &[u8],
) -> Result<Vec<u8>, VaultError> {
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
    let mut aad = extra_aad.to_vec();
    aad.extend_from_slice(&data[..HEADER_LEN]);
    open(&key, &aad, &data[HEADER_LEN..])
}
