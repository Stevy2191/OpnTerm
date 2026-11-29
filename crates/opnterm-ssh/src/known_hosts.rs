// SPDX-License-Identifier: GPL-3.0-or-later
//! Trust-on-first-use host key checking against stored [`KnownHostEntry`]s.

use opnterm_core::repo::KnownHostEntry;
use russh::keys::{HashAlg, PublicKey};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostKeyStatus {
    Trusted,
    Unknown {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
    },
    Mismatch {
        expected: String,
        got: String,
    },
}

/// OpenSSH-style fingerprint: `SHA256:<base64 without padding>`.
pub fn fingerprint_sha256(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Matches on lower-cased host, port and algorithm. An entry for the same
/// host and port with a different algorithm does not count as a mismatch.
pub fn check(entries: &[KnownHostEntry], host: &str, port: u16, key: &PublicKey) -> HostKeyStatus {
    let host = host.to_lowercase();
    let algorithm = key.algorithm().to_string();
    let fingerprint = fingerprint_sha256(key);
    let found = entries
        .iter()
        .find(|e| e.host.to_lowercase() == host && e.port == port && e.algorithm == algorithm);
    match found {
        None => HostKeyStatus::Unknown {
            host,
            port,
            algorithm,
            fingerprint,
        },
        Some(e) if e.fingerprint_sha256 == fingerprint => HostKeyStatus::Trusted,
        Some(e) => HostKeyStatus::Mismatch {
            expected: e.fingerprint_sha256.clone(),
            got: fingerprint,
        },
    }
}
