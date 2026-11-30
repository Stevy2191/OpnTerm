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
        /// Key types already trusted for this host and port. Not empty means
        /// the server now presents a key of a type it never showed before,
        /// which is what an attacker without the real key would do: the UI
        /// must warn instead of treating it as a first connection.
        other_key_types: Vec<String>,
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
/// host and port with a different algorithm is not a mismatch (servers have
/// several host keys), but it is reported in `Unknown::other_key_types`.
pub fn check(entries: &[KnownHostEntry], host: &str, port: u16, key: &PublicKey) -> HostKeyStatus {
    let host = host.to_lowercase();
    let algorithm = key.algorithm().to_string();
    let fingerprint = fingerprint_sha256(key);
    let found = entries
        .iter()
        .find(|e| e.host.to_lowercase() == host && e.port == port && e.algorithm == algorithm);
    match found {
        None => {
            let other_key_types = trusted_key_types(entries, &host, port);
            HostKeyStatus::Unknown {
                host,
                port,
                algorithm,
                fingerprint,
                other_key_types,
            }
        }
        Some(e) if e.fingerprint_sha256 == fingerprint => HostKeyStatus::Trusted,
        Some(e) => HostKeyStatus::Mismatch {
            expected: e.fingerprint_sha256.clone(),
            got: fingerprint,
        },
    }
}

/// The key types (`ssh-ed25519`, `ssh-rsa`…) trusted for `host:port`, in
/// first-seen order without duplicates.
pub fn trusted_key_types(entries: &[KnownHostEntry], host: &str, port: u16) -> Vec<String> {
    let host = host.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for e in entries {
        if e.port == port && e.host.to_lowercase() == host && !out.contains(&e.algorithm) {
            out.push(e.algorithm.clone());
        }
    }
    out
}
