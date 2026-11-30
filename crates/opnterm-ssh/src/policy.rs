// SPDX-License-Identifier: GPL-3.0-or-later
//! Maps the user's [`AlgorithmPolicy`] to russh's algorithm preferences.

use opnterm_core::algorithms::{AlgKind, AlgorithmPolicy, SshAlgorithm};
use russh::keys::{Algorithm, HashAlg};
use russh::{Preferred, cipher, kex, mac};
use std::borrow::Cow;

/// Shown in the UI next to greyed-out algorithms that russh cannot negotiate.
pub const UNSUPPORTED_NOTE: &str = "Not supported yet";

/// Whether russh (with the `des` and `dsa` features) can negotiate `alg`.
/// Kept in step with the results in `docs/legacy-ssh-support.md`.
pub fn is_supported(alg: SshAlgorithm) -> bool {
    match alg {
        SshAlgorithm::Curve25519Sha256
        | SshAlgorithm::EcdhNistp256
        | SshAlgorithm::DhGroup14Sha1
        | SshAlgorithm::DhGroup1Sha1
        | SshAlgorithm::Ed25519
        | SshAlgorithm::RsaSha2_256
        | SshAlgorithm::SshRsaSha1
        | SshAlgorithm::SshDss
        | SshAlgorithm::Chacha20Poly1305
        | SshAlgorithm::Aes256Gcm
        | SshAlgorithm::Aes128Ctr
        | SshAlgorithm::Aes128Cbc
        | SshAlgorithm::Aes256Cbc
        | SshAlgorithm::TripleDesCbc
        | SshAlgorithm::HmacSha2_256Etm
        | SshAlgorithm::HmacSha2_256
        | SshAlgorithm::HmacSha1 => true,
    }
}

fn kex_name(alg: SshAlgorithm) -> Option<kex::Name> {
    Some(match alg {
        SshAlgorithm::Curve25519Sha256 => kex::CURVE25519,
        SshAlgorithm::EcdhNistp256 => kex::ECDH_SHA2_NISTP256,
        SshAlgorithm::DhGroup14Sha1 => kex::DH_G14_SHA1,
        SshAlgorithm::DhGroup1Sha1 => kex::DH_G1_SHA1,
        _ => return None,
    })
}

fn key_algorithm(alg: SshAlgorithm) -> Option<Algorithm> {
    Some(match alg {
        SshAlgorithm::Ed25519 => Algorithm::Ed25519,
        SshAlgorithm::RsaSha2_256 => Algorithm::Rsa {
            hash: Some(HashAlg::Sha256),
        },
        SshAlgorithm::SshRsaSha1 => Algorithm::Rsa { hash: None },
        SshAlgorithm::SshDss => Algorithm::Dsa,
        _ => return None,
    })
}

fn cipher_name(alg: SshAlgorithm) -> Option<cipher::Name> {
    Some(match alg {
        SshAlgorithm::Chacha20Poly1305 => cipher::CHACHA20_POLY1305,
        SshAlgorithm::Aes256Gcm => cipher::AES_256_GCM,
        SshAlgorithm::Aes128Ctr => cipher::AES_128_CTR,
        SshAlgorithm::Aes128Cbc => cipher::AES_128_CBC,
        SshAlgorithm::Aes256Cbc => cipher::AES_256_CBC,
        SshAlgorithm::TripleDesCbc => cipher::TRIPLE_DES_CBC,
        _ => return None,
    })
}

fn mac_name(alg: SshAlgorithm) -> Option<mac::Name> {
    Some(match alg {
        SshAlgorithm::HmacSha2_256Etm => mac::HMAC_SHA256_ETM,
        SshAlgorithm::HmacSha2_256 => mac::HMAC_SHA256,
        SshAlgorithm::HmacSha1 => mac::HMAC_SHA1,
        _ => return None,
    })
}

/// Build russh preferences from a policy. Modern algorithms come first, then
/// any enabled legacy ones, each group in `SshAlgorithm::ALL` order.
pub fn to_preferred(policy: &AlgorithmPolicy) -> Preferred {
    let mut effective: Vec<SshAlgorithm> = policy
        .effective()
        .into_iter()
        .filter(|a| is_supported(*a))
        .collect();
    effective.sort_by_key(|a| a.is_legacy()); // stable: keeps ALL order inside groups

    let of_kind = |k: AlgKind| effective.iter().copied().filter(move |a| a.kind() == k);

    let mut kexes: Vec<kex::Name> = of_kind(AlgKind::Kex).filter_map(kex_name).collect();
    kexes.extend([
        kex::EXTENSION_SUPPORT_AS_CLIENT,
        kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
    ]);
    let keys: Vec<Algorithm> = of_kind(AlgKind::HostKey)
        .filter_map(key_algorithm)
        .collect();
    let ciphers: Vec<cipher::Name> = of_kind(AlgKind::Cipher).filter_map(cipher_name).collect();
    let macs: Vec<mac::Name> = of_kind(AlgKind::Mac).filter_map(mac_name).collect();

    Preferred {
        kex: Cow::Owned(kexes),
        key: Cow::Owned(keys),
        cipher: Cow::Owned(ciphers),
        mac: Cow::Owned(macs),
        ..Preferred::DEFAULT
    }
}

/// The key type an algorithm signs with, as a trusted host key records it
/// (`rsa-sha2-256` and `ssh-rsa` are both `ssh-rsa` keys).
fn key_type(alg: &Algorithm) -> String {
    match alg {
        Algorithm::Rsa { .. } => Algorithm::Rsa { hash: None }.to_string(),
        other => other.to_string(),
    }
}

/// Moves the host key algorithms whose key type is already trusted for this
/// host to the front, keeping the order otherwise (as OpenSSH does). A
/// server that has the trusted key then always shows that one, so a key of
/// another type only appears when something is wrong.
pub fn prefer_trusted_key_types(preferred: &mut Preferred, trusted: &[String]) {
    if trusted.is_empty() {
        return;
    }
    let mut keys = preferred.key.to_vec();
    keys.sort_by_key(|a| !trusted.contains(&key_type(a)));
    preferred.key = Cow::Owned(keys);
}
