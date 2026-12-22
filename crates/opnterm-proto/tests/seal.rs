// SPDX-License-Identifier: GPL-3.0-or-later
//! Server-session bundles: only the server's key opens them, and nothing in
//! them or their header can be changed.
use opnterm_proto::B64;
use opnterm_proto::hub::{KEY_FORMAT, SealedWorkspaceKey, open_workspace_key, seal_workspace_key};
use opnterm_proto::server_sessions::*;
use uuid::Uuid;
use zeroize::Zeroizing;

fn target() -> Target {
    Target {
        protocol: Protocol::Ssh,
        address: "10.0.0.5".into(),
        port: 22,
        username: "ops.admin".into(),
        secret: Secret::Password {
            password: Zeroizing::new("hunter2".into()),
        },
        known_hosts: vec![KnownKey {
            host: "10.0.0.5".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:abc".into(),
        }],
        jump: None,
        algorithms: vec![],
    }
}

#[test]
fn only_the_servers_key_opens_a_bundle() {
    let sk = generate_secret();
    let pk = public_key(&sk);
    let (user, host) = (Uuid::new_v4(), Uuid::new_v4());
    let b = seal(&pk, user, host, Level::PerSession, 1_000, &target()).unwrap();
    assert_eq!(b.key, fingerprint(&pk));
    assert_eq!(
        (b.user, b.host, b.level, b.created),
        (user, host, Level::PerSession, 1_000)
    );
    assert_eq!(open(&sk, &b).unwrap(), target());
    // Nothing secret is in the clear.
    // (The username has a "." so random base64 ciphertext never matches it.)
    let json = serde_json::to_string(&b).unwrap();
    assert!(!json.contains("hunter2") && !json.contains("10.0.0.5") && !json.contains("ops.admin"));

    let other = generate_secret();
    assert_eq!(open(&other, &b), Err(SealError::Unreadable));
    // Claiming the other key's fingerprint does not help.
    let mut forged = b.clone();
    forged.key = fingerprint(&public_key(&other));
    assert_eq!(open(&other, &forged), Err(SealError::Unreadable));
}

#[test]
fn the_header_is_bound_to_the_contents() {
    let sk = generate_secret();
    let pk = public_key(&sk);
    let b = seal(
        &pk,
        Uuid::new_v4(),
        Uuid::new_v4(),
        Level::PerSession,
        1_000,
        &target(),
    )
    .unwrap();
    type Change = Box<dyn Fn(&mut SealedBundle)>;
    let changes: Vec<Change> = vec![
        Box::new(|b| b.user = Uuid::new_v4()),
        Box::new(|b| b.host = Uuid::new_v4()),
        Box::new(|b| b.level = Level::Stored),
        Box::new(|b| b.created += 1),
        Box::new(|b| b.ephemeral = B64(public_key(&generate_secret()).to_vec())),
        Box::new(|b| {
            let n = b.sealed.0.len();
            b.sealed.0[n - 1] ^= 1;
        }),
        Box::new(|b| b.sealed.0.truncate(10)),
    ];
    for change in changes {
        let mut x = b.clone();
        change(&mut x);
        assert_eq!(open(&sk, &x), Err(SealError::Unreadable));
    }
    let mut x = b.clone();
    x.format = 2;
    assert_eq!(open(&sk, &x), Err(SealError::Format));
}

#[test]
fn a_low_order_key_is_refused() {
    assert_eq!(
        seal(
            &[0u8; 32],
            Uuid::nil(),
            Uuid::nil(),
            Level::PerSession,
            0,
            &target()
        ),
        Err(SealError::BadKey)
    );
}

#[test]
fn secrets_stay_out_of_debug_output() {
    let t = target();
    assert!(!format!("{t:?}").contains("hunter2"));
    let k = Secret::Key {
        private_key: Zeroizing::new("-----BEGIN".into()),
        passphrase: Some(Zeroizing::new("pp".into())),
    };
    assert_eq!(format!("{k:?}"), "Secret::Key(<redacted>)");
}

#[test]
fn a_workspace_key_opens_only_for_its_account_and_workspace() {
    let secret = generate_secret();
    let public = public_key(&secret);
    let (user, ws, key) = (Uuid::from_u128(1), Uuid::from_u128(2), [9u8; 32]);
    let s = seal_workspace_key(&public, user, ws, &key).unwrap();
    assert_eq!(s.key, fingerprint(&public));
    assert_eq!(*open_workspace_key(&secret, &s).unwrap(), key);
    let other = Uuid::from_u128(3);
    for bad in [
        SealedWorkspaceKey {
            user: other,
            ..s.clone()
        },
        SealedWorkspaceKey {
            workspace: other,
            ..s.clone()
        },
    ] {
        assert_eq!(
            open_workspace_key(&secret, &bad),
            Err(SealError::Unreadable)
        );
    }
    assert_eq!(
        open_workspace_key(&generate_secret(), &s),
        Err(SealError::Unreadable)
    );
    let newer = SealedWorkspaceKey {
        format: KEY_FORMAT + 1,
        ..s
    };
    assert_eq!(open_workspace_key(&secret, &newer), Err(SealError::Format));
}

#[test]
fn a_bundle_is_not_a_workspace_key() {
    let secret = generate_secret();
    let public = public_key(&secret);
    let (user, host) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let b = seal(&public, user, host, Level::Stored, 1_700_000_000, &target()).unwrap();
    let s = SealedWorkspaceKey {
        format: KEY_FORMAT,
        key: b.key,
        user,
        workspace: host,
        ephemeral: b.ephemeral,
        sealed: b.sealed,
    };
    assert_eq!(open_workspace_key(&secret, &s), Err(SealError::Unreadable));
}
