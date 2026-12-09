// SPDX-License-Identifier: AGPL-3.0-or-later
//! The app's client (`opnterm-sync`) against the real server binary: the
//! first admin from the setup link, a second device, an invite, and
//! two-factor; and nothing secret in any request.
mod common;

use common::*;
use opnterm_proto::ErrorCode;
use opnterm_sync::testing::{Recording, assert_nothing_secret};
use opnterm_sync::*;
use opnterm_vault::test_util::{account_key_bytes, recovery_key_bytes};
use opnterm_vault::{derive_key, derive_server_keys};
use uuid::Uuid;

type Client = ServerClient<Recording<HttpTransport>>;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

const PW: &str = "a long master password for the e2e test";

fn connect(s: &Server) -> Client {
    let addr = ServerAddress::parse(&s.base).unwrap();
    assert_eq!(addr.security(), UrlSecurity::LocalHttp);
    ServerClient::new(Recording::new(HttpTransport::new(&addr, false).unwrap()))
        .with_kdf_floor(client_kdf())
}

fn signed_in(o: SignInOutcome) -> SignedIn {
    match o {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("expected a session, got {other:?}"),
    }
}

async fn create(
    c: &Client,
    email: &str,
    token: Option<JoinToken>,
) -> Result<CreateOutcome, SyncError> {
    create_account_with(c, email, PW, "Test Mac", token, client_kdf()).await
}

#[test]
fn admin_from_setup_link_then_second_device_and_invite() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    // The server handle (a blocking reqwest client) lives outside the runtime.
    runtime().block_on(admin_from_setup_link_then_second_device_and_invite_with(&s));
}

async fn admin_from_setup_link_then_second_device_and_invite_with(s: &Server) {
    // The user pastes the printed setup link into the token field.
    let link = format!("http://localhost/setup/{}", s.setup_token.clone().unwrap());
    let token = parse_join_token(&link, false).unwrap();
    assert!(matches!(token, Some(JoinToken::Setup(_))));

    let c = connect(s);
    let info = check_server(&c).await.unwrap();
    assert!(info.setup_needed);
    let out = create(&c, "Admin@Example.com", token).await.unwrap();
    let recovery = out.recovery;
    let admin = signed_in(out.next);
    assert!(admin.session.user.is_admin);
    let id = Uuid::new_v4();
    let sealed = admin.vault.encrypt_item(id, 1, b"made on the first Mac");

    // A second computer: a fresh client with only email and password.
    let c2 = connect(s);
    check_server(&c2).await.unwrap();
    let second = signed_in(
        sign_in(&c2, "admin@example.com", PW, "Laptop")
            .await
            .unwrap(),
    );
    assert_eq!(
        second.vault.decrypt_item(id, 1, &sealed).unwrap(),
        b"made on the first Mac"
    );
    assert_eq!(second.header, admin.header);

    // Wrong password: refused by the server.
    let e = sign_in(&c2, "admin@example.com", "wrong password!!", "Laptop")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::InvalidCredentials));

    // Refresh rotates; the old refresh token then signs the device out.
    let mut session = second.session.clone();
    session.access_expires_at = 0;
    assert!(matches!(
        refresh_if_needed(&c2, &mut session, unix_now())
            .await
            .unwrap(),
        RefreshOutcome::Refreshed
    ));
    assert_ne!(session.refresh_token, second.session.refresh_token);
    // Reusing the old token revokes that device's session (server rule).
    assert!(
        resume_session(&c2, &second.session.refresh_token)
            .await
            .unwrap()
            .is_none()
    );
    let mut stale = session.clone();
    stale.access_expires_at = 0;
    assert!(matches!(
        refresh_if_needed(&c2, &mut stale, unix_now())
            .await
            .unwrap(),
        RefreshOutcome::SignedOut
    ));

    // Registration is closed: an invite link lets the coworker in.
    let c3 = connect(s);
    let e = create(&c3, "coworker@example.com", None).await.unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::RegistrationClosed));
    let invite = c
        .admin_create_invite(admin.session.access_token.expose())
        .await
        .unwrap();
    let token = parse_join_token(&invite.url, false).unwrap();
    assert!(matches!(token, Some(JoinToken::Invite(_))));
    let worker = signed_in(
        create(&c3, "coworker@example.com", token)
            .await
            .unwrap()
            .next,
    );
    assert!(!worker.session.user.is_admin);
    logout(&c3, &worker.session).await.unwrap();
    assert!(
        resume_session(&c3, &worker.session.refresh_token)
            .await
            .unwrap()
            .is_none()
    );

    // Nothing secret in any request any of the clients sent.
    let h = &admin.header;
    let master = derive_key(PW.as_bytes(), &h.salt, &h.kdf).unwrap();
    let keys = derive_server_keys(PW, &h.salt, &h.kdf).unwrap();
    let display = recovery.to_display();
    let secrets = vec![
        ("password", PW.as_bytes().to_vec()),
        ("master key", master.as_bytes().to_vec()),
        ("vault key", keys.vault.as_bytes().to_vec()),
        ("account key", account_key_bytes(&admin.vault).to_vec()),
        ("recovery key", recovery_key_bytes(&recovery).to_vec()),
        ("recovery key text", display.as_bytes().to_vec()),
        (
            "recovery key text (no dashes)",
            display.replace('-', "").into_bytes(),
        ),
        (
            "coworker account key",
            account_key_bytes(&worker.vault).to_vec(),
        ),
    ];
    let mut all = c.transport().requests();
    all.extend(c2.transport().requests());
    all.extend(c3.transport().requests());
    assert_nothing_secret(&all, &secrets);
}

#[test]
fn two_factor_setup_and_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    // The server handle (a blocking reqwest client) lives outside the runtime.
    runtime().block_on(two_factor_setup_and_sign_in_with(&s));
}

async fn two_factor_setup_and_sign_in_with(s: &Server) {
    let c = connect(s);
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    let admin = signed_in(
        create(&c, "admin@example.com", Some(tok))
            .await
            .unwrap()
            .next,
    );

    // Signed in: setup needs the current auth key (derived from the password).
    let e = c
        .totp_setup(
            Some(admin.session.access_token.expose()),
            &opnterm_proto::TotpSetupRequest {
                challenge: None,
                current_auth_key: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        e.code().is_some(),
        "bearer setup without the key is refused"
    );
    let setup = start_totp_setup_signed_in(&c, &admin.session, PW, &admin.header)
        .await
        .unwrap();
    let mut auth = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
    let codes = confirm_totp_setup_signed_in(&c, &admin.session, &auth.code())
        .await
        .unwrap();
    assert_eq!(codes.len(), 10);

    // Sign in again: a code is required.
    let pending = match sign_in(&c, "admin@example.com", PW, "Laptop")
        .await
        .unwrap()
    {
        SignInOutcome::TotpRequired(p) => p,
        other => panic!("{other:?}"),
    };
    let (e, pending) = complete_totp(&c, pending, &wrong_code(&auth))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    let s2 = complete_totp(&c, pending.unwrap(), &auth.code())
        .await
        .unwrap();
    assert_eq!(s2.header, admin.header);

    // A recovery code works once instead of a code.
    let pending = match sign_in(&c, "admin@example.com", PW, "Laptop")
        .await
        .unwrap()
    {
        SignInOutcome::TotpRequired(p) => p,
        other => panic!("{other:?}"),
    };
    complete_totp(&c, pending, &codes[0]).await.unwrap();

    // Require two-factor for everyone: a new account sets it up at sign-up,
    // through the challenge (no key, no bearer).
    c.admin_set_settings(
        admin.session.access_token.expose(),
        &opnterm_proto::AdminSettings {
            account_unlock: None,
            history_days: None,
            session_limits: None,
            registration_open: true,
            require_2fa: true,
            web_client: None,
            server_sessions: None,
            signin_animation: None,
            update_check: None,
            server_sessions_new_accounts: None,
            discovery: None,
            remember_days: None,
            monitoring: None,
            device_unlock: None,
        },
    )
    .await
    .unwrap();
    let c2 = connect(s);
    let out = create(&c2, "new@example.com", None).await.unwrap();
    let pending = match out.next {
        SignInOutcome::TotpSetupRequired(p) => p,
        other => panic!("{other:?}"),
    };
    let setup = start_totp_setup(&c2, &pending).await.unwrap();
    assert!(setup.otpauth_url.starts_with("otpauth://totp/"));
    let mut auth2 = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
    let (newbie, codes) = confirm_totp_setup(&c2, pending, &auth2.code())
        .await
        .unwrap();
    assert_eq!(codes.len(), 10);
    assert!(newbie.session.user.totp_enabled);
    for r in c2.transport().requests() {
        if r.path == opnterm_proto::paths::TOTP_SETUP {
            assert_eq!(r.bearer, None);
            assert_eq!(r.body.unwrap()["current_auth_key"], serde_json::Value::Null);
        }
    }
    // Nothing secret in any request of the two-factor flows either.
    let mut secrets = Vec::new();
    for (who, s) in [("admin", &admin), ("newbie", &newbie)] {
        let h = &s.header;
        secrets.push((
            format!("{who} master key"),
            derive_key(PW.as_bytes(), &h.salt, &h.kdf)
                .unwrap()
                .as_bytes()
                .to_vec(),
        ));
        secrets.push((
            format!("{who} vault key"),
            derive_server_keys(PW, &h.salt, &h.kdf)
                .unwrap()
                .vault
                .as_bytes()
                .to_vec(),
        ));
        secrets.push((
            format!("{who} account key"),
            account_key_bytes(&s.vault).to_vec(),
        ));
    }
    secrets.push(("password".into(), PW.as_bytes().to_vec()));
    let secrets: Vec<(&str, Vec<u8>)> = secrets
        .iter()
        .map(|(n, b)| (n.as_str(), b.clone()))
        .collect();
    let mut all = c.transport().requests();
    all.extend(c2.transport().requests());
    for path in [
        opnterm_proto::paths::LOGIN_TOTP,
        opnterm_proto::paths::TOTP_SETUP,
        opnterm_proto::paths::TOTP_CONFIRM,
    ] {
        assert!(all.iter().any(|r| r.path == path), "{path} covered");
    }
    assert_nothing_secret(&all, &secrets);
}

#[test]
fn rate_limit_message() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    // The server handle (a blocking reqwest client) lives outside the runtime.
    runtime().block_on(rate_limit_message_with(&s));
}

async fn rate_limit_message_with(s: &Server) {
    let c = connect(s);
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    create(&c, "admin@example.com", Some(tok)).await.unwrap();
    let mut last = None;
    for _ in 0..30 {
        match sign_in(&c, "admin@example.com", "wrong wrong wrong", "x").await {
            Err(e) if e.code() == Some(ErrorCode::RateLimited) => {
                last = Some(e);
                break;
            }
            Err(e) => assert_eq!(e.code(), Some(ErrorCode::InvalidCredentials)),
            Ok(_) => panic!("signed in with a wrong password"),
        }
    }
    let e = last.expect("rate limited after repeated failures");
    assert!(
        e.user_message()
            .starts_with("Too many attempts. Try again in "),
        "{}",
        e.user_message()
    );
}

#[test]
fn sign_in_with_stored_keys() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(sign_in_with_stored_keys_with(&s));
}

/// The web client's passkey sign-in: keys derived from the password once,
/// kept, and used later without the password; refused once the password
/// changes.
async fn sign_in_with_stored_keys_with(s: &Server) {
    let c = connect(s);
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    let admin = signed_in(
        create(&c, "admin@example.com", Some(tok))
            .await
            .unwrap()
            .next,
    );
    let id = Uuid::new_v4();
    let sealed = admin.vault.encrypt_item(id, 1, b"secret host");
    let (salt, kdf) = (admin.header.salt, admin.header.kdf);
    let keys = || derive_server_keys(PW, &salt, &kdf).unwrap();

    let c2 = connect(s);
    let web = signed_in(
        sign_in_with_keys(&c2, "Admin@example.com", keys(), salt, kdf, "Web browser")
            .await
            .unwrap(),
    );
    assert_eq!(web.header, admin.header);
    assert_eq!(
        web.vault.decrypt_item(id, 1, &sealed).unwrap(),
        b"secret host"
    );
    // Neither the password nor the vault or account key went out.
    let secrets = vec![
        ("password", PW.as_bytes().to_vec()),
        ("vault key", keys().vault.as_bytes().to_vec()),
        ("account key", account_key_bytes(&web.vault).to_vec()),
    ];
    assert_nothing_secret(&c2.transport().requests(), &secrets);

    // Keys of another password: refused by the server.
    let wrong = derive_server_keys("not the password at all", &salt, &kdf).unwrap();
    let e = sign_in_with_keys(&c2, "admin@example.com", wrong, salt, kdf, "Web browser")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::InvalidCredentials));

    // The password changes on another device: the kept keys are out of
    // date, found before anything is sent.
    let shared = SharedSession::new(admin.session.clone());
    change_password(
        &c,
        &shared,
        &admin.header,
        PW,
        "a brand new master password!!",
    )
    .await
    .unwrap();
    let e = sign_in_with_keys(&c2, "admin@example.com", keys(), salt, kdf, "Web browser")
        .await
        .unwrap_err();
    assert!(matches!(e, SyncError::PasswordChangedElsewhere), "{e:?}");
}
