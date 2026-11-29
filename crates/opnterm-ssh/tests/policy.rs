// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::algorithms::{AlgKind, AlgorithmPolicy, SshAlgorithm};
use opnterm_ssh::policy::{is_supported, to_preferred};
use russh::client;
use std::sync::Arc;
use std::time::Duration;

fn names(p: &russh::Preferred) -> Vec<String> {
    let mut v: Vec<String> = p.kex.iter().map(|n| n.as_ref().to_string()).collect();
    v.extend(p.key.iter().map(|a| a.to_string()));
    v.extend(p.cipher.iter().map(|n| n.as_ref().to_string()));
    v.extend(p.mac.iter().map(|n| n.as_ref().to_string()));
    v
}

#[test]
fn modern_policy_has_no_legacy() {
    let all = names(&to_preferred(&AlgorithmPolicy::modern()));
    for a in SshAlgorithm::ALL.into_iter().filter(|a| a.is_legacy()) {
        assert!(!all.iter().any(|n| n == a.name()), "{} leaked", a.name());
    }
    assert!(all.iter().any(|n| n == "curve25519-sha256"));
}

#[test]
fn legacy_toggle_adds_only_checked() {
    let mut p = AlgorithmPolicy::modern();
    p.legacy_enabled = true;
    p.enabled.insert(SshAlgorithm::Aes128Cbc);
    let all = names(&to_preferred(&p));
    assert!(all.iter().any(|n| n == "aes128-cbc"));
    assert!(!all.iter().any(|n| n == "3des-cbc"));
    assert!(!all.iter().any(|n| n == "ssh-dss"));
    // checked but legacy toggle off: still absent
    p.legacy_enabled = false;
    assert!(!names(&to_preferred(&p)).iter().any(|n| n == "aes128-cbc"));
}

#[test]
fn preferred_order_starts_with_modern() {
    let p = to_preferred(&AlgorithmPolicy::with_legacy());
    assert_eq!(p.kex[0].as_ref(), "curve25519-sha256");
    assert_eq!(p.key[0].to_string(), "ssh-ed25519");
    assert_eq!(p.cipher[0].as_ref(), "chacha20-poly1305@openssh.com");
    assert_eq!(p.mac[0].as_ref(), "hmac-sha2-256-etm@openssh.com");
    let last_kex = p
        .kex
        .iter()
        .rposition(|n| n.as_ref() == "diffie-hellman-group1-sha1");
    let first_legacy = p
        .kex
        .iter()
        .position(|n| n.as_ref() == "diffie-hellman-group14-sha1");
    assert!(last_kex.is_some() && first_legacy.is_some());
    assert!(
        p.kex
            .iter()
            .position(|n| n.as_ref() == "ecdh-sha2-nistp256")
            < first_legacy
    );
}

struct Handler;
impl client::Handler for Handler {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        _: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

async fn negotiate_with(alg: SshAlgorithm) -> Result<(), String> {
    let mut policy = AlgorithmPolicy::modern();
    policy.legacy_enabled = true;
    // "Negotiated" is inferred from a successful auth with a single offered
    // algorithm of that kind.
    policy.enabled.retain(|a| a.kind() != alg.kind());
    policy.enabled.insert(alg);
    if alg.kind() == AlgKind::Mac {
        // AEAD ciphers ignore the MAC; pin a non-AEAD cipher so the MAC is used.
        policy.enabled.retain(|a| a.kind() != AlgKind::Cipher);
        policy.enabled.insert(SshAlgorithm::Aes128Ctr);
    }
    let config = client::Config {
        preferred: to_preferred(&policy),
        inactivity_timeout: Some(Duration::from_secs(10)),
        ..Default::default()
    };
    let fut = async {
        let mut session = client::connect(Arc::new(config), ("127.0.0.1", 2223), Handler)
            .await
            .map_err(|e| format!("connect: {e}"))?;
        let r = session
            .authenticate_password("opnterm", "opnterm")
            .await
            .map_err(|e| format!("auth: {e}"))?;
        if r.success() {
            Ok(())
        } else {
            Err("auth rejected".to_string())
        }
    };
    tokio::time::timeout(Duration::from_secs(15), fut)
        .await
        .map_err(|_| "timeout".to_string())?
}

#[tokio::test]
#[ignore = "needs docker"]
async fn each_legacy_alg_negotiates() {
    let mut failures = Vec::new();
    for alg in SshAlgorithm::ALL.into_iter().filter(|a| a.is_legacy()) {
        if !is_supported(alg) {
            eprintln!("SKIP {:?} ({:?}): unsupported", alg, alg.kind());
            continue;
        }
        match negotiate_with(alg).await {
            Ok(()) => eprintln!("OK   {} ({:?})", alg.name(), alg.kind()),
            Err(e) => {
                eprintln!("FAIL {} ({:?}): {e}", alg.name(), alg.kind());
                failures.push(alg.name());
            }
        }
    }
    assert!(failures.is_empty(), "failed to negotiate: {failures:?}");
}
