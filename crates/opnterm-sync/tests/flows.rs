// SPDX-License-Identifier: GPL-3.0-or-later
//! Account flows against a recording fake server.

mod common;

use common::*;
use opnterm_proto::{ApiError, ErrorCode, paths};
use opnterm_sync::*;
use opnterm_vault::test_util::{account_key_bytes, recovery_key_bytes};
use opnterm_vault::{derive_auth_key, derive_key, derive_server_keys};
use serde_json::json;
use uuid::Uuid;

const EMAIL: &str = "Me@Example.com";

fn client() -> ServerClient<FakeServer> {
    ServerClient::new(FakeServer::new()).with_kdf_floor(kdf())
}

async fn admin(c: &ServerClient<FakeServer>) -> (SignedIn, opnterm_vault::RecoveryKey) {
    let out = create_account_with(
        c,
        EMAIL,
        PASSWORD,
        "Test Mac",
        Some(JoinToken::Setup(SETUP_TOKEN.into())),
        kdf(),
    )
    .await
    .unwrap();
    match out.next {
        SignInOutcome::SignedIn(s) => (s, out.recovery),
        other => panic!("{other:?}"),
    }
}

fn signed_in(o: SignInOutcome) -> SignedIn {
    match o {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("expected signed in, got {other:?}"),
    }
}

#[tokio::test]
async fn nothing_secret_leaves_the_client() {
    let c = client();
    let (created, recovery) = admin(&c).await;
    let header = created.header.clone();
    // A second device signs in with email and password only, then refreshes
    // and signs out.
    let mut s = signed_in(sign_in(&c, EMAIL, PASSWORD, "Laptop").await.unwrap());
    s.session.access_expires_at = 0;
    refresh_if_needed(&c, &mut s.session, unix_now())
        .await
        .unwrap();
    logout(&c, &s.session).await.unwrap();
    // Two-factor setup while signed in sends the auth key, not the password.
    let s2 = signed_in(sign_in(&c, EMAIL, PASSWORD, "Laptop").await.unwrap());
    start_totp_setup_signed_in(&c, &s2.session, PASSWORD, &s2.header)
        .await
        .unwrap();
    confirm_totp_setup_signed_in(&c, &s2.session, TOTP_CODE)
        .await
        .unwrap();
    // Sign-in with a code.
    let pending = match sign_in(&c, EMAIL, PASSWORD, "Laptop").await.unwrap() {
        SignInOutcome::TotpRequired(p) => p,
        other => panic!("{other:?}"),
    };
    complete_totp(&c, pending, TOTP_CODE).await.unwrap();
    // A second account on a server that requires two-factor: setup through
    // the sign-up challenge.
    c.transport().set_require_2fa(true);
    c.transport().add_invite(INVITE_TOKEN);
    let out = create_account_with(
        &c,
        "two@example.com",
        PASSWORD,
        "M",
        Some(JoinToken::Invite(INVITE_TOKEN.into())),
        kdf(),
    )
    .await
    .unwrap();
    let recovery2 = out.recovery;
    let pending = match out.next {
        SignInOutcome::TotpSetupRequired(p) => p,
        other => panic!("{other:?}"),
    };
    start_totp_setup(&c, &pending).await.unwrap();
    let (two, _codes) = confirm_totp_setup(&c, pending, TOTP_CODE).await.unwrap();

    let master = derive_key(PASSWORD.as_bytes(), &header.salt, &header.kdf).unwrap();
    let keys = derive_server_keys(PASSWORD, &header.salt, &header.kdf).unwrap();
    let account = account_key_bytes(&created.vault);
    assert_eq!(account, account_key_bytes(&s.vault), "same account key");
    let display = recovery.to_display();
    let secrets = vec![
        ("password", PASSWORD.as_bytes().to_vec()),
        ("master key", master.as_bytes().to_vec()),
        ("vault key", keys.vault.as_bytes().to_vec()),
        ("account key", account.to_vec()),
        ("recovery key", recovery_key_bytes(&recovery).to_vec()),
        ("recovery key text", display.as_bytes().to_vec()),
        (
            "recovery key text (no dashes)",
            display.replace('-', "").into_bytes(),
        ),
        ("second account key", account_key_bytes(&two.vault).to_vec()),
        (
            "second vault key",
            derive_server_keys(PASSWORD, &two.header.salt, &two.header.kdf)
                .unwrap()
                .vault
                .as_bytes()
                .to_vec(),
        ),
        (
            "second recovery key",
            recovery_key_bytes(&recovery2).to_vec(),
        ),
    ];
    let reqs = c.transport().requests();
    for path in [
        opnterm_proto::paths::LOGIN_TOTP,
        opnterm_proto::paths::TOTP_SETUP,
        opnterm_proto::paths::TOTP_CONFIRM,
    ] {
        assert!(reqs.iter().any(|r| r.path == path), "{path} covered");
    }
    assert_nothing_secret(&reqs, &secrets);

    // What is sent instead: the auth key, derived from the password.
    let auth = |h: &opnterm_vault::VaultHeader| {
        let k = derive_auth_key(PASSWORD, &h.salt, &h.kdf).unwrap();
        text_forms(k.as_bytes())[5].clone() // URL-safe, no padding
    };
    let expected = [auth(&header), auth(&two.header)];
    let mut auth_fields = 0;
    for r in &reqs {
        if let Some(b) = &r.body
            && let Some(k) = b
                .get("auth_key")
                .or_else(|| b.get("current_auth_key"))
                .and_then(|v| v.as_str())
        {
            assert!(expected.iter().any(|e| e == k), "{}", r.path);
            auth_fields += 1;
        }
    }
    assert_eq!(
        auth_fields, 6,
        "2 registers, 3 logins, signed-in totp setup"
    );
}

#[tokio::test]
async fn register_sends_normalized_email_and_the_header() {
    let c = client();
    let (s, _) = admin(&c).await;
    let reqs = c.transport().requests();
    let reg = reqs.iter().find(|r| r.path == paths::REGISTER).unwrap();
    let body = reg.body.as_ref().unwrap();
    assert_eq!(body["email"], "me@example.com");
    assert_eq!(body["setup_token"], SETUP_TOKEN);
    assert_eq!(body["invite_token"], json!(null));
    assert_eq!(body["device_name"], "Test Mac");
    assert_eq!(body["kdf"], json!({"m_kib": 64, "t": 1, "p": 1}));
    assert_eq!(s.session.user.email, "me@example.com");
    assert!(s.header.is_server());
}

#[tokio::test]
async fn second_device_unlocks_the_fetched_header() {
    let c = client();
    let (first, _) = admin(&c).await;
    let id = Uuid::new_v4();
    let sealed = first.vault.encrypt_item(id, 1, b"hello");
    let second = signed_in(
        sign_in(&c, "me@example.com", PASSWORD, "Laptop")
            .await
            .unwrap(),
    );
    assert_eq!(second.vault.decrypt_item(id, 1, &sealed).unwrap(), b"hello");
    assert_eq!(second.header, first.header);
}

#[tokio::test]
async fn wrong_password_is_refused_by_the_server() {
    let c = client();
    admin(&c).await;
    let e = sign_in(&c, EMAIL, "not the password", "Laptop")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::InvalidCredentials));
    assert_eq!(
        e.user_message(),
        "Wrong email, user name or master password."
    );
}

#[tokio::test]
async fn bad_email_never_reaches_the_server() {
    let c = client();
    // Neither an email nor a user name.
    for name in ["not an email", "bad@", "-dash-first"] {
        let e = sign_in(&c, name, PASSWORD, "Laptop").await.unwrap_err();
        assert_eq!(e, SyncError::BadLoginName, "{name}");
    }
    assert!(c.transport().requests().is_empty());
}

#[tokio::test]
async fn unsupported_api_version() {
    let c = client();
    c.transport()
        .set_api_version(opnterm_proto::API_VERSION + 1);
    let e = check_server(&c).await.unwrap_err();
    assert_eq!(
        e,
        SyncError::UnsupportedServer {
            server_api: opnterm_proto::API_VERSION + 1
        }
    );
    assert_eq!(e.user_message(), opnterm_proto::hub::UPDATE_TO_SYNC);
    c.transport().set_api_version(0);
    let e = check_server(&c).await.unwrap_err();
    assert!(e.user_message().contains("Update the server"));
    c.transport().set_api_version(opnterm_proto::API_VERSION);
    let info = check_server(&c).await.unwrap();
    assert!(info.setup_needed);
}

#[tokio::test]
async fn totp_required_flow() {
    let c = client();
    admin(&c).await;
    c.transport().enable_totp("me@example.com");
    let pending = match sign_in(&c, EMAIL, PASSWORD, "Laptop").await.unwrap() {
        SignInOutcome::TotpRequired(p) => p,
        other => panic!("{other:?}"),
    };
    // A wrong code gives the pending sign-in back for another try.
    let (e, pending) = complete_totp(&c, pending, "000000").await.unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    let pending = pending.expect("can retry");
    let s = complete_totp(&c, pending, " 123456 ").await.unwrap();
    assert!(s.header.is_server());
    let reqs = c.transport().requests();
    let last_totp = reqs.iter().rfind(|r| r.path == paths::LOGIN_TOTP).unwrap();
    assert_eq!(last_totp.body.as_ref().unwrap()["code"], "123456");
}

#[tokio::test]
async fn totp_setup_required_flow_sends_no_key() {
    let c = client();
    c.transport().set_require_2fa(true);
    let out = create_account_with(
        &c,
        EMAIL,
        PASSWORD,
        "Test Mac",
        Some(JoinToken::Setup(SETUP_TOKEN.into())),
        kdf(),
    )
    .await
    .unwrap();
    let pending = match out.next {
        SignInOutcome::TotpSetupRequired(p) => p,
        other => panic!("{other:?}"),
    };
    let setup = start_totp_setup(&c, &pending).await.unwrap();
    assert!(setup.otpauth_url.starts_with("otpauth://"));
    let (e, pending) = confirm_totp_setup(&c, pending, "999999").await.unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    let (s, codes) = confirm_totp_setup(&c, pending.unwrap(), TOTP_CODE)
        .await
        .unwrap();
    assert_eq!(codes.len(), 10);
    assert!(s.header.is_server());
    // The challenge path never sends a key.
    for r in c.transport().requests() {
        if r.path == paths::TOTP_SETUP {
            let b = r.body.unwrap();
            assert!(b["challenge"].is_string());
            assert_eq!(b["current_auth_key"], json!(null));
            assert_eq!(r.bearer, None);
        }
    }
}

#[tokio::test]
async fn totp_setup_signed_in_sends_bearer_and_current_auth_key() {
    let c = client();
    let (s, _) = admin(&c).await;
    start_totp_setup_signed_in(&c, &s.session, PASSWORD, &s.header)
        .await
        .unwrap();
    let codes = confirm_totp_setup_signed_in(&c, &s.session, TOTP_CODE)
        .await
        .unwrap();
    assert_eq!(codes.len(), 10);
    let reqs = c.transport().requests();
    let r = reqs.iter().find(|r| r.path == paths::TOTP_SETUP).unwrap();
    assert_eq!(r.bearer.as_deref(), Some(s.session.access_token.expose()));
    let b = r.body.as_ref().unwrap();
    assert_eq!(b["challenge"], json!(null));
    let want = derive_auth_key(PASSWORD, &s.header.salt, &s.header.kdf).unwrap();
    assert_eq!(b["current_auth_key"], text_forms(want.as_bytes())[5]);
}

#[tokio::test]
async fn refresh_rotation() {
    let c = client();
    let (mut s, _) = admin(&c).await;
    let now = unix_now();
    // Plenty of time left: nothing is sent.
    c.transport().clear_requests();
    assert!(matches!(
        refresh_if_needed(&c, &mut s.session, now).await.unwrap(),
        RefreshOutcome::Fresh
    ));
    assert!(c.transport().requests().is_empty());
    // Less than a minute left: refresh, and the refresh token rotates.
    let old = s.session.refresh_token.clone();
    let soon = s.session.access_expires_at - 30;
    assert!(matches!(
        refresh_if_needed(&c, &mut s.session, soon).await.unwrap(),
        RefreshOutcome::Refreshed
    ));
    assert_ne!(s.session.refresh_token, old);
    assert_eq!(s.session.access_expires_at, soon + 900);
    // The old refresh token is used up.
    assert!(resume_session(&c, &old).await.unwrap().is_none());
    // The new one starts a session after an unlock.
    let resumed = resume_session(&c, &s.session.refresh_token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.user.email, "me@example.com");
}

#[tokio::test]
async fn refresh_401_signs_out() {
    let c = client();
    let (mut s, _) = admin(&c).await;
    c.transport().revoke_all();
    let r = refresh_if_needed(&c, &mut s.session, u64::MAX)
        .await
        .unwrap();
    assert!(matches!(r, RefreshOutcome::SignedOut));
    // A network failure is not a sign-out.
    c.transport()
        .can(paths::TOKEN_REFRESH, 502, json!("Bad Gateway"));
    let e = refresh_if_needed(&c, &mut s.session, u64::MAX)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, SyncError::Network(_)), "{e:?}");
}

#[tokio::test]
async fn create_account_with_invite() {
    let c = client();
    admin(&c).await;
    // Registration is closed: no invite, a wrong invite, then a good one.
    let e = create_account_with(&c, "two@example.com", PASSWORD, "M", None, kdf())
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::RegistrationClosed));
    let e = create_account_with(
        &c,
        "two@example.com",
        PASSWORD,
        "M",
        Some(JoinToken::Invite("wrong-wrong-wrong-wrong".into())),
        kdf(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::InviteInvalid));
    c.transport().add_invite(INVITE_TOKEN);
    let out = create_account_with(
        &c,
        "two@example.com",
        PASSWORD,
        "M",
        Some(JoinToken::Invite(INVITE_TOKEN.into())),
        kdf(),
    )
    .await
    .unwrap();
    assert!(matches!(out.next, SignInOutcome::SignedIn(_)));
    let reqs = c.transport().requests();
    let last = reqs.iter().rfind(|r| r.path == paths::REGISTER).unwrap();
    let b = last.body.as_ref().unwrap();
    assert_eq!(b["invite_token"], INVITE_TOKEN);
    assert_eq!(b["setup_token"], json!(null));
}

fn api(code: ErrorCode, retry_after: Option<u64>) -> SyncError {
    SyncError::Api(ApiError {
        code,
        message: "msg".into(),
        retry_after,
        key_fp: None,
    })
}

#[test]
fn error_messages() {
    assert_eq!(
        api(ErrorCode::RateLimited, Some(30)).user_message(),
        "Too many attempts. Try again in 30 seconds."
    );
    assert_eq!(
        api(ErrorCode::RateLimited, Some(1)).user_message(),
        "Too many attempts. Try again in 1 second."
    );
    assert_eq!(
        api(ErrorCode::RateLimited, Some(119)).user_message(),
        "Too many attempts. Try again in 119 seconds."
    );
    assert_eq!(
        api(ErrorCode::RateLimited, Some(120)).user_message(),
        "Too many attempts. Try again in 2 minutes."
    );
    assert_eq!(
        api(ErrorCode::RateLimited, Some(3001)).user_message(),
        "Too many attempts. Try again in 51 minutes."
    );
    assert!(
        api(ErrorCode::Unknown, None)
            .user_message()
            .contains("refused")
    );
    assert!(
        api(ErrorCode::UnsupportedApiVersion, None)
            .user_message()
            .contains(opnterm_proto::hub::UPDATE_TO_SYNC)
    );
    assert!(api(ErrorCode::Unauthorized, None).is_signed_out());
    assert!(!api(ErrorCode::InvalidCredentials, None).is_signed_out());
    // Every code has its own text, and none is empty.
    for code in [
        ErrorCode::BadRequest,
        ErrorCode::Unauthorized,
        ErrorCode::InvalidCredentials,
        ErrorCode::TotpInvalid,
        ErrorCode::Forbidden,
        ErrorCode::NotFound,
        ErrorCode::RegistrationClosed,
        ErrorCode::InviteInvalid,
        ErrorCode::SetupTokenInvalid,
        ErrorCode::EmailTaken,
        ErrorCode::AccountDisabled,
        ErrorCode::TwoFactorRequired,
        ErrorCode::Internal,
    ] {
        assert!(!api(code, None).user_message().is_empty());
    }
    assert!(
        SyncError::Network("timeout".into())
            .user_message()
            .starts_with("Could not reach the server")
    );
}

#[tokio::test]
async fn non_json_errors() {
    let c = client();
    c.transport()
        .can(paths::INFO, 404, json!("<html>nginx</html>"));
    let e = check_server(&c).await.unwrap_err();
    assert!(matches!(e, SyncError::Protocol(_)), "{e:?}");
    c.transport()
        .can(paths::INFO, 200, json!({"hello": "world"}));
    let e = check_server(&c).await.unwrap_err();
    assert!(matches!(e, SyncError::Protocol(_)), "{e:?}");
    c.transport().can(
        paths::LOGIN,
        429,
        json!({"code": "rate_limited", "message": "slow down", "retry_after": 600}),
    );
    c.transport().can(
        paths::PRELOGIN,
        200,
        json!({"salt": "BwcHBwcHBwcHBwcHBwcHBw", "kdf": {"m_kib": 64, "t": 1, "p": 1}}),
    );
    let e = sign_in(&c, EMAIL, PASSWORD, "x").await.unwrap_err();
    assert_eq!(
        e.user_message(),
        "Too many attempts. Try again in 10 minutes."
    );
}

#[tokio::test]
async fn debug_output_has_no_tokens() {
    let c = client();
    let (s, _) = admin(&c).await;
    let d = format!("{s:?}");
    assert!(!d.contains(s.session.access_token.expose()), "{d}");
    assert!(!d.contains(s.session.refresh_token.expose()), "{d}");
}

// The leak check itself must catch each form.
fn leak(body: serde_json::Value) {
    let r = Recorded {
        method: Method::Post,
        path: "/v1/x".into(),
        body: Some(body),
        bearer: None,
    };
    assert_nothing_secret(&[r], &[("secret", (0u8..32).collect())]);
}

#[test]
#[should_panic(expected = "secret")]
fn leak_check_catches_hex() {
    leak(json!({"k": text_forms(&(0u8..32).collect::<Vec<_>>())[0]}));
}

#[test]
#[should_panic(expected = "secret")]
fn leak_check_catches_padded_base64() {
    leak(json!({"k": text_forms(&(0u8..32).collect::<Vec<_>>())[2]}));
}

#[test]
#[should_panic(expected = "secret")]
fn leak_check_catches_byte_arrays_inside_base64_json() {
    use base64::Engine;
    let inner = serde_json::to_vec(&json!({"key": (0u8..32).collect::<Vec<_>>()})).unwrap();
    let outer = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(inner);
    leak(json!({"vault_header": outer}));
}

#[test]
#[should_panic(expected = "secret")]
fn leak_check_catches_bearer() {
    let r = Recorded {
        method: Method::Get,
        path: "/v1/x".into(),
        body: None,
        bearer: Some(PASSWORD.into()),
    };
    assert_nothing_secret(&[r], &[("secret", PASSWORD.as_bytes().to_vec())]);
}

#[tokio::test]
async fn weak_kdf_at_prelogin_sends_no_key() {
    // Default floor (the app's): a server offering cheap hashing is refused
    // before any derivation, so no auth key goes out.
    let c = ServerClient::new(FakeServer::new());
    c.transport().can(
        paths::PRELOGIN,
        200,
        json!({"salt": "BwcHBwcHBwcHBwcHBwcHBw", "kdf": {"m_kib": 64, "t": 1, "p": 1}}),
    );
    let e = sign_in(&c, EMAIL, PASSWORD, "x").await.unwrap_err();
    assert_eq!(e, SyncError::WeakKdf);
    assert!(e.user_message().contains("weaker password protection"));
    let paths_sent: Vec<String> = c
        .transport()
        .requests()
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(paths_sent, [paths::PRELOGIN], "no login request");
    // Weaker on one parameter is enough to refuse.
    c.transport().can(
        paths::PRELOGIN,
        200,
        json!({"salt": "BwcHBwcHBwcHBwcHBwcHBw", "kdf": {"m_kib": 65536, "t": 2, "p": 1}}),
    );
    assert_eq!(
        sign_in(&c, EMAIL, PASSWORD, "x").await.unwrap_err(),
        SyncError::WeakKdf
    );
}

#[tokio::test]
async fn weak_kdf_for_a_new_account_is_refused_locally() {
    let c = ServerClient::new(FakeServer::new());
    let e = create_account_with(&c, EMAIL, PASSWORD, "x", None, kdf())
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WeakKdf);
    assert!(c.transport().requests().is_empty());
}

#[tokio::test]
async fn weak_kdf_in_the_fetched_header_is_refused() {
    use base64::Engine;
    let c = ServerClient::new(FakeServer::new());
    let (_v, header, _r, _a) = opnterm_vault::create_server_vault(PASSWORD, kdf()).unwrap();
    let b64 = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    c.transport().can(
        paths::PRELOGIN,
        200,
        json!({"salt": b64(&header.salt), "kdf": {"m_kib": 65536, "t": 3, "p": 1}}),
    );
    c.transport().can(
        paths::LOGIN,
        200,
        json!({"status": "ok", "access_token": "a", "access_expires_in": 900,
               "refresh_token": "r", "user": {"id": Uuid::new_v4(), "email": "me@example.com",
               "is_admin": false, "totp_enabled": false}}),
    );
    c.transport().can(
        paths::ACCOUNT_VAULT,
        200,
        json!({"vault_header": b64(&serde_json::to_vec(&header).unwrap()),
               "salt": b64(&header.salt), "kdf": {"m_kib": 64, "t": 1, "p": 1}}),
    );
    let e = sign_in(&c, EMAIL, PASSWORD, "x").await.unwrap_err();
    assert_eq!(e, SyncError::WeakKdf);
    // The session that was started is ended again.
    let reqs = c.transport().requests();
    assert_eq!(reqs.last().unwrap().path, paths::LOGOUT);
}

#[tokio::test]
async fn expired_challenge_means_start_over() {
    let c = client();
    admin(&c).await;
    c.transport().enable_totp("me@example.com");
    let pending = match sign_in(&c, EMAIL, PASSWORD, "Laptop").await.unwrap() {
        SignInOutcome::TotpRequired(p) => p,
        other => panic!("{other:?}"),
    };
    c.transport().can(
        paths::LOGIN_TOTP,
        401,
        json!({"code": "unauthorized", "message": "challenge expired"}),
    );
    let (e, pending) = complete_totp(&c, pending, TOTP_CODE).await.unwrap_err();
    assert!(e.is_signed_out());
    assert!(pending.is_none(), "no retry with a dead challenge");

    // The same for two-factor setup at sign-up.
    let c = client();
    c.transport().set_require_2fa(true);
    let out = create_account_with(
        &c,
        EMAIL,
        PASSWORD,
        "M",
        Some(JoinToken::Setup(SETUP_TOKEN.into())),
        kdf(),
    )
    .await
    .unwrap();
    let pending = match out.next {
        SignInOutcome::TotpSetupRequired(p) => p,
        other => panic!("{other:?}"),
    };
    c.transport().can(
        paths::TOTP_CONFIRM,
        401,
        json!({"code": "unauthorized", "message": "challenge expired"}),
    );
    let (_, pending) = confirm_totp_setup(&c, pending, TOTP_CODE)
        .await
        .unwrap_err();
    assert!(pending.is_none());
}

#[test]
fn server_text_is_cleaned_and_quoted() {
    let msg = format!("bad\u{202e}evil\u{0007} input\n{}", "x".repeat(500));
    let shown = api(ErrorCode::BadRequest, None);
    let shown = match shown {
        SyncError::Api(mut e) => {
            e.message = msg;
            SyncError::Api(e).user_message()
        }
        _ => unreachable!(),
    };
    assert!(
        shown.contains("The server said: \u{201c}badevil input x"),
        "{shown}"
    );
    assert!(!shown.contains('\u{202e}') && !shown.contains('\u{7}') && !shown.contains('\n'));
    assert!(shown.chars().count() < 280, "{}", shown.chars().count());
    assert!(shown.ends_with("\u{2026}\u{201d}"));
    assert_eq!(server_text("  ok  "), "ok");
}
