// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Forgot master password" with the personal recovery key, against the real
//! server binary: enrolled at sign-up, or at the next sign-in for accounts
//! made before; a reset keeps the vault, ends every session and gives a new
//! recovery key; wrong keys and unknown addresses fail alike; two-factor
//! still applies; an access token alone cannot plant a recovery check; and
//! nothing secret is sent.
mod common;

use common::*;
use opnterm_proto::{B64, ErrorCode, paths};
use opnterm_sync::testing::{Recording, assert_nothing_secret};
use opnterm_sync::*;
use opnterm_vault::test_util::{account_key_bytes, recovery_key_bytes};
use opnterm_vault::{RecoveryKey, create_server_vault};
use serde_json::json;

type Client = ServerClient<Recording<HttpTransport>>;

const PW: &str = "a long master password for the e2e test";
const NEW_PW: &str = "the master password after the reset";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn connect(s: &Server) -> Client {
    let addr = ServerAddress::parse(&s.base).unwrap();
    ServerClient::new(Recording::new(HttpTransport::new(&addr, false).unwrap()))
        .with_kdf_floor(client_kdf())
}

fn signed_in(o: SignInOutcome) -> SignedIn {
    match o {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("expected a session, got {other:?}"),
    }
}

#[test]
fn the_server_and_the_vault_agree_on_the_sealed_length() {
    assert_eq!(opnterm_vault::SEALED_ACCOUNT_KEY_LEN, 72);
}

#[test]
fn a_recovery_key_resets_the_password() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(reset_with(&s));
}

async fn reset_with(s: &Server) {
    let c = connect(s);
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    let out = create_account_with(&c, "admin@example.com", PW, "Mac", Some(tok), client_kdf())
        .await
        .unwrap();
    let rk = out.recovery;
    let me = signed_in(out.next);
    // Enrolled at sign-up.
    assert_eq!(me.session.user.recovery_enrolled, Some(true));
    let account_key = account_key_bytes(&me.vault);
    let shared = SharedSession::new(me.session.clone());

    // A typo, a wrong key, an unknown address: refused, nothing changes.
    let typo = format!("{}X", rk.to_display());
    let e = reset_with_recovery_key(&c, "admin@example.com", &typo, NEW_PW, None)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::RecoveryKeyInvalid);
    let other = RecoveryKey::generate().to_display();
    for email in ["admin@example.com", "nobody@example.com"] {
        let e = reset_with_recovery_key(&c, email, &other, NEW_PW, None)
            .await
            .unwrap_err();
        assert_eq!(e, SyncError::RecoveryKeyWrong, "{email}");
    }
    // The decoy for an unknown address looks like the real thing, and is
    // the same each time.
    let decoy = c.recovery_start("nobody@example.com").await.unwrap().sealed;
    assert_eq!(decoy.len(), opnterm_vault::SEALED_ACCOUNT_KEY_LEN);
    assert_eq!(
        c.recovery_start("nobody@example.com").await.unwrap().sealed,
        decoy
    );
    signed_in(
        sign_in(&c, "admin@example.com", PW, "Laptop")
            .await
            .unwrap(),
    );

    // The reset: a new recovery key, and nothing secret sent.
    let before = c.transport().requests().len();
    let new_rk = reset_with_recovery_key(&c, "admin@example.com", &rk.to_display(), NEW_PW, None)
        .await
        .unwrap();
    let reqs = c.transport().requests()[before..].to_vec();
    let secrets: Vec<(&str, Vec<u8>)> = vec![
        ("old password", PW.as_bytes().to_vec()),
        ("new password", NEW_PW.as_bytes().to_vec()),
        ("recovery key", recovery_key_bytes(&rk).to_vec()),
        ("new recovery key", recovery_key_bytes(&new_rk).to_vec()),
        ("account key", account_key.to_vec()),
    ];
    assert_nothing_secret(&reqs, &secrets);

    // Every session ended; the old password is refused, the new one opens
    // the same vault.
    let e = fresh_access(
        &c,
        &SharedSession::new(Session {
            access_expires_at: 0,
            ..shared.session()
        }),
    )
    .await
    .unwrap_err();
    assert!(e.is_signed_out(), "{e:?}");
    let e = sign_in(&c, "admin@example.com", PW, "Laptop")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::InvalidCredentials));
    let again = signed_in(
        sign_in(&c, "admin@example.com", NEW_PW, "Laptop")
            .await
            .unwrap(),
    );
    assert_eq!(account_key_bytes(&again.vault), account_key);

    // The old recovery key no longer works; the new one does.
    let e = reset_with_recovery_key(&c, "admin@example.com", &rk.to_display(), PW, None)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::RecoveryKeyWrong);
    reset_with_recovery_key(&c, "admin@example.com", &new_rk.to_display(), PW, None)
        .await
        .unwrap();
    signed_in(
        sign_in(&c, "admin@example.com", PW, "Laptop")
            .await
            .unwrap(),
    );
}

#[test]
fn two_factor_still_applies() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(two_factor_with(&s));
}

async fn two_factor_with(s: &Server) {
    let c = connect(s);
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    let out = create_account_with(&c, "admin@example.com", PW, "Mac", Some(tok), client_kdf())
        .await
        .unwrap();
    let rk = out.recovery.to_display();
    let me = signed_in(out.next);
    let shared = SharedSession::new(me.session.clone());
    let setup = start_two_factor(&c, &shared, &me.header, PW).await.unwrap();
    let mut auth = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
    let codes = confirm_two_factor(&c, &shared, &auth.code()).await.unwrap();

    let e = reset_with_recovery_key(&c, "admin@example.com", &rk, NEW_PW, None)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::TwoFactorCodeNeeded);
    let e = reset_with_recovery_key(
        &c,
        "admin@example.com",
        &rk,
        NEW_PW,
        Some(&wrong_code(&auth)),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    // A recovery code works, once.
    let new_rk = reset_with_recovery_key(&c, "admin@example.com", &rk, NEW_PW, Some(&codes[0]))
        .await
        .unwrap();
    let e = reset_with_recovery_key(
        &c,
        "admin@example.com",
        &new_rk.to_display(),
        PW,
        Some(&codes[0]),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    // Sign-in still asks for a code.
    assert!(matches!(
        sign_in(&c, "admin@example.com", NEW_PW, "Laptop")
            .await
            .unwrap(),
        SignInOutcome::TotpRequired(_)
    ));
}

#[test]
fn older_accounts_are_enrolled_at_their_next_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    // As an app before 0.4.0 made it: no recovery check.
    let (_vault, header, rk, auth) = create_server_vault(PW, client_kdf()).unwrap();
    let body = json!({
        "email": "old@example.com",
        "auth_key": b64(auth.as_bytes()),
        "salt": b64(&header.salt),
        "kdf": {"m_kib": header.kdf.m_kib, "t": header.kdf.t, "p": header.kdf.p},
        "vault_header": b64(&serde_json::to_vec(&header).unwrap()),
        "setup_token": s.setup_token.clone(),
        "invite_token": null,
        "device_name": "Old Mac",
    });
    let (st, v) = s.post(paths::REGISTER, &body);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["user"]["recovery_enrolled"], json!(false), "{v}");
    let old_access = access(&v);

    // An access token alone cannot plant a recovery check.
    let planted = json!({
        "current_auth_key": b64(&[7u8; 32]),
        "recovery_auth": b64(&[1u8; 32]),
        "sealed": b64(&[2u8; 72]),
    });
    let (st, v) = s.put_auth(paths::ACCOUNT_RECOVERY, &old_access, &planted);
    assert_eq!(
        (st, v["code"].as_str()),
        (401, Some("invalid_credentials")),
        "{v}"
    );

    runtime().block_on(async {
        let c = connect(&s);
        // Not enrolled yet: the key cannot be used.
        let e = reset_with_recovery_key(&c, "old@example.com", &rk.to_display(), NEW_PW, None)
            .await
            .unwrap_err();
        assert_eq!(e, SyncError::RecoveryKeyWrong);

        // The next sign-in enrolls it; then the key works.
        let me = signed_in(sign_in(&c, "old@example.com", PW, "Mac").await.unwrap());
        assert_eq!(me.session.user.recovery_enrolled, Some(true));
        reset_with_recovery_key(&c, "old@example.com", &rk.to_display(), NEW_PW, None)
            .await
            .unwrap();
        signed_in(sign_in(&c, "old@example.com", NEW_PW, "Mac").await.unwrap());
    });
}

#[test]
fn enrolling_checks_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let ok = |proof: usize, sealed: usize| {
        json!({
            "current_auth_key": b64(&admin.auth_key),
            "recovery_auth": b64(&vec![1u8; proof]),
            "sealed": b64(&vec![2u8; sealed]),
        })
    };
    for (proof, sealed) in [(31, 72), (32, 71), (32, 0)] {
        let (st, v) = s.put_auth(paths::ACCOUNT_RECOVERY, &a, &ok(proof, sealed));
        assert_eq!(st, 400, "{proof} {sealed}: {v}");
    }
    let (st, v) = s.put_auth(paths::ACCOUNT_RECOVERY, &a, &ok(32, 72));
    assert_eq!(st, 200, "{v}");
    // A reset needs the proof, not just the address.
    let (st, v) = s.post(
        paths::RECOVERY_RESET,
        &json!({
            "email": admin.email,
            "recovery_auth": B64(vec![9u8; 32]),
            "new_auth_key": B64(vec![3u8; 32]),
            "new_salt": B64(admin.header.salt.to_vec()),
            "new_kdf": {"m_kib": admin.header.kdf.m_kib, "t": admin.header.kdf.t, "p": admin.header.kdf.p},
            "new_vault_header": B64(serde_json::to_vec(&admin.header).unwrap()),
            "new_sealed": B64(vec![2u8; 72]),
        }),
    );
    assert_eq!(
        (st, v["code"].as_str()),
        (401, Some("invalid_credentials")),
        "{v}"
    );
}
