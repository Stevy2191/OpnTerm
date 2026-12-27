// SPDX-License-Identifier: GPL-3.0-or-later
//! Sealing to the server's sessions key: only that key opens it, and nothing
//! in it or its header can be changed.
use opnterm_proto::B64;
use opnterm_proto::hub::{KEY_FORMAT, SealedWorkspaceKey, open_workspace_key, seal_workspace_key};
use opnterm_proto::server_sessions::*;
use uuid::Uuid;
use zeroize::Zeroizing;

#[test]
fn secrets_stay_out_of_debug_output() {
    let t = Target {
        protocol: Protocol::Ssh,
        address: "10.0.0.5".into(),
        port: 22,
        username: "ops".into(),
        secret: Secret::Password {
            password: Zeroizing::new("hunter2".into()),
        },
        known_hosts: vec![],
        jump: None,
        winrm_http: false,
        domain: None,
        algorithms: vec![],
    };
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
fn a_changed_workspace_key_does_not_open() {
    let secret = generate_secret();
    let public = public_key(&secret);
    let (user, ws) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let s = seal_workspace_key(&public, user, ws, &[9u8; 32]).unwrap();
    type Change = Box<dyn Fn(&mut SealedWorkspaceKey)>;
    let changes: Vec<Change> = vec![
        Box::new(|s| s.ephemeral = B64(public_key(&generate_secret()).to_vec())),
        Box::new(|s| {
            let n = s.sealed.0.len();
            s.sealed.0[n - 1] ^= 1;
        }),
        Box::new(|s| s.sealed.0.truncate(10)),
    ];
    for change in changes {
        let mut x = s.clone();
        change(&mut x);
        assert_eq!(open_workspace_key(&secret, &x), Err(SealError::Unreadable));
    }
    // Claiming another key's fingerprint does not help.
    let other = generate_secret();
    let forged = SealedWorkspaceKey {
        key: fingerprint(&public_key(&other)),
        ..s
    };
    assert_eq!(
        open_workspace_key(&other, &forged),
        Err(SealError::Unreadable)
    );
}

#[test]
fn a_low_order_key_is_refused() {
    assert_eq!(
        seal_workspace_key(&[0u8; 32], Uuid::nil(), Uuid::nil(), &[9u8; 32]).err(),
        Some(SealError::BadKey)
    );
}
