// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::repo::KnownHostEntry;
use opnterm_ssh::agent::detect_agent_sockets;
use opnterm_ssh::known_hosts::{HostKeyStatus, check, fingerprint_sha256, trusted_key_types};
use opnterm_ssh::policy::prefer_trusted_key_types;
use russh::Preferred;
use russh::keys::PublicKey;
use russh::keys::{Algorithm, HashAlg};

const PUB: &str = include_str!("../../../tests/fixtures/keys/id_ed25519.pub");
// Output of `ssh-keygen -lf id_ed25519.pub` (OpenSSH).
const OPENSSH_FP: &str = "SHA256:B4/p0iH/0TtGdnlwlGFhg9rV1SYrYbobsCkKDuAWTUY";

fn key() -> PublicKey {
    PublicKey::from_openssh(PUB.trim()).unwrap()
}

fn entry(host: &str, port: u16, alg: &str, fp: &str) -> KnownHostEntry {
    KnownHostEntry {
        host: host.into(),
        port,
        algorithm: alg.into(),
        fingerprint_sha256: fp.into(),
    }
}

#[test]
fn fingerprint_matches_openssh() {
    assert_eq!(fingerprint_sha256(&key()), OPENSSH_FP);
}

#[test]
fn trusted_unknown_mismatch() {
    let k = key();
    let alg = k.algorithm().to_string();
    let good = [entry("h.example", 22, &alg, OPENSSH_FP)];
    assert_eq!(check(&good, "h.example", 22, &k), HostKeyStatus::Trusted);

    assert_eq!(
        check(&[], "h.example", 22, &k),
        HostKeyStatus::Unknown {
            host: "h.example".into(),
            port: 22,
            algorithm: alg.clone(),
            fingerprint: OPENSSH_FP.into(),
            other_key_types: Vec::new(),
        }
    );
    // Different port or different algorithm only: Unknown, not Mismatch.
    assert!(matches!(
        check(&good, "h.example", 2222, &k),
        HostKeyStatus::Unknown { .. }
    ));
    let other_alg = [entry("h.example", 22, "ssh-rsa", "SHA256:zzz")];
    assert!(matches!(
        check(&other_alg, "h.example", 22, &k),
        HostKeyStatus::Unknown { .. }
    ));

    let bad = [entry("h.example", 22, &alg, "SHA256:other")];
    assert_eq!(
        check(&bad, "h.example", 22, &k),
        HostKeyStatus::Mismatch {
            expected: "SHA256:other".into(),
            got: OPENSSH_FP.into()
        }
    );
}

#[test]
fn host_case_insensitive() {
    let k = key();
    let alg = k.algorithm().to_string();
    let e = [entry("Host.Example", 22, &alg, OPENSSH_FP)];
    assert_eq!(check(&e, "HOST.example", 22, &k), HostKeyStatus::Trusted);
}

#[test]
fn detects_bitwarden_socket() {
    let home = tempfile::tempdir().unwrap();
    let dir = home
        .path()
        .join("Library/Containers/com.bitwarden.desktop/Data");
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join(".bitwarden-ssh-agent.sock");
    std::fs::write(&sock, b"").unwrap();
    let found = detect_agent_sockets(None, home.path());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].label, "Bitwarden (App Store)");
    assert_eq!(found[0].path, sock);
}

#[test]
fn env_socket_first_and_missing_skipped() {
    let home = tempfile::tempdir().unwrap();
    let env_sock = home.path().join("agent.sock");
    std::fs::write(&env_sock, b"").unwrap();
    let plain = home.path().join(".bitwarden-ssh-agent.sock");
    std::fs::write(&plain, b"").unwrap();
    let found = detect_agent_sockets(Some(env_sock.to_str().unwrap()), home.path());
    let labels: Vec<_> = found.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["System SSH agent", "Bitwarden"]);
    let empty = tempfile::tempdir().unwrap();
    assert!(detect_agent_sockets(Some("/nonexistent/x"), empty.path()).is_empty());
}

#[test]
fn new_key_type_for_known_host_reports_trusted_types() {
    let k = key();
    // An RSA key is trusted (twice, with different case); the server now
    // shows an ed25519 key. Other hosts and ports do not count.
    let entries = [
        entry("h.example", 22, "ssh-rsa", "SHA256:rsa"),
        entry("H.EXAMPLE", 22, "ssh-rsa", "SHA256:rsa"),
        entry("h.example", 2222, "ssh-dss", "SHA256:dss"),
        entry("other.example", 22, "ecdsa-sha2-nistp256", "SHA256:ec"),
    ];
    match check(&entries, "h.example", 22, &k) {
        HostKeyStatus::Unknown {
            other_key_types, ..
        } => assert_eq!(other_key_types, ["ssh-rsa"]),
        s => panic!("expected Unknown, got {s:?}"),
    }
    assert_eq!(trusted_key_types(&entries, "h.example", 2222), ["ssh-dss"]);
    assert!(trusted_key_types(&entries, "new.example", 22).is_empty());
}

#[test]
fn trusted_key_types_are_negotiated_first() {
    let rsa256 = Algorithm::Rsa {
        hash: Some(HashAlg::Sha256),
    };
    let rsa1 = Algorithm::Rsa { hash: None };
    let mut p = Preferred {
        key: vec![
            Algorithm::Ed25519,
            rsa256.clone(),
            rsa1.clone(),
            Algorithm::Dsa,
        ]
        .into(),
        ..Preferred::DEFAULT
    };
    // Nothing trusted: unchanged.
    prefer_trusted_key_types(&mut p, &[]);
    assert_eq!(
        p.key.to_vec(),
        [
            Algorithm::Ed25519,
            rsa256.clone(),
            rsa1.clone(),
            Algorithm::Dsa
        ]
    );
    // A trusted ssh-rsa key moves both RSA signature algorithms forward, in
    // their order; the rest keep theirs.
    prefer_trusted_key_types(&mut p, &["ssh-rsa".to_string()]);
    assert_eq!(
        p.key.to_vec(),
        [rsa256, rsa1, Algorithm::Ed25519, Algorithm::Dsa]
    );
}

#[test]
fn private_keys_are_told_apart() {
    use opnterm_ssh::keys::key_needs_passphrase;
    use russh::keys::ssh_key::LineEnding;
    // The fixture key has the passphrase `opnterm`.
    let locked = include_str!("../../../tests/fixtures/keys/id_ed25519");
    assert_eq!(key_needs_passphrase(locked), Some(true));
    // The same key without a passphrase, made in memory.
    let plain = russh::keys::decode_secret_key(locked, Some("opnterm"))
        .unwrap()
        .to_openssh(LineEnding::LF)
        .unwrap();
    assert_eq!(key_needs_passphrase(&plain), Some(false));
    // A public key, or anything else, is not a private key.
    assert_eq!(key_needs_passphrase(PUB), None);
    assert_eq!(key_needs_passphrase("Host example\n"), None);
}
