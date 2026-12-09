// SPDX-License-Identifier: GPL-3.0-or-later
//! Signed-in account actions (Settings → Workspaces) against the recording
//! fake server: change the master password, two-factor on and off, sign
//! out, admin calls, and the shared session's single refresh.

mod common;

use std::sync::Arc;

use common::*;
use opnterm_proto::{AdminSettings, ErrorCode, paths};
use opnterm_sync::*;
use opnterm_vault::test_util::{account_key_bytes, recovery_key_bytes};
use opnterm_vault::{VaultHeader, derive_auth_key, derive_key, derive_server_keys};

const EMAIL: &str = "me@example.com";
const NEW_PW: &str = "a brand new master password, long";

type Fake = ServerClient<FakeServer>;

fn client() -> Fake {
    ServerClient::new(FakeServer::new()).with_kdf_floor(kdf())
}

async fn admin(c: &Fake) -> (SignedIn, opnterm_vault::RecoveryKey) {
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

/// Every secret of an account, in the forms the leak check needs.
fn secrets_of(
    who: &str,
    password: &str,
    header: &VaultHeader,
    s: &SignedIn,
    rk: &opnterm_vault::RecoveryKey,
) -> Vec<(String, Vec<u8>)> {
    vec![
        (format!("{who} password"), password.as_bytes().to_vec()),
        (
            format!("{who} master key"),
            derive_key(password.as_bytes(), &header.salt, &header.kdf)
                .unwrap()
                .as_bytes()
                .to_vec(),
        ),
        (
            format!("{who} vault key"),
            derive_server_keys(password, &header.salt, &header.kdf)
                .unwrap()
                .vault
                .as_bytes()
                .to_vec(),
        ),
        (
            format!("{who} account key"),
            account_key_bytes(&s.vault).to_vec(),
        ),
        (
            format!("{who} recovery key"),
            recovery_key_bytes(rk).to_vec(),
        ),
        (
            format!("{who} recovery key text"),
            rk.to_display().into_bytes(),
        ),
        (
            format!("{who} recovery key text (no dashes)"),
            rk.to_display().replace('-', "").into_bytes(),
        ),
    ]
}

fn check(reqs: &[Recorded], secrets: &[(String, Vec<u8>)]) {
    let s: Vec<(&str, Vec<u8>)> = secrets
        .iter()
        .map(|(n, b)| (n.as_str(), b.clone()))
        .collect();
    assert_nothing_secret(reqs, &s);
}

#[tokio::test]
async fn change_password_then_old_fails_and_new_works_elsewhere() {
    let c = client();
    let (me, rk) = admin(&c).await;
    let old_header = me.header.clone();
    // A second device is signed in too.
    let other = signed_in(sign_in(&c, EMAIL, PASSWORD, "Laptop").await.unwrap());
    let shared = SharedSession::new(me.session.clone());

    let new_header = change_password(&c, &shared, &old_header, PASSWORD, NEW_PW)
        .await
        .unwrap();
    assert!(new_header.is_server());
    assert_ne!(new_header.salt, old_header.salt);
    assert_eq!(new_header.by_recovery, old_header.by_recovery);
    assert_eq!(new_header.kdf, kdf(), "the client's current params");
    // The vault (account key) is the same: the new header unlocks it.
    assert_eq!(
        account_key_bytes(&new_header.unlock(NEW_PW).unwrap()),
        account_key_bytes(&me.vault)
    );
    // This device stays signed in; the other one is signed out.
    assert!(!shared.is_signed_out());
    assert_eq!(
        resume_session(&c, &other.session.refresh_token)
            .await
            .unwrap()
            .map(|_| ()),
        None
    );
    // The old password no longer signs in; the new one does, and gets the
    // new header.
    let e = sign_in(&c, EMAIL, PASSWORD, "Laptop").await.unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::InvalidCredentials));
    let again = signed_in(sign_in(&c, EMAIL, NEW_PW, "Laptop").await.unwrap());
    assert_eq!(again.header, new_header);

    // Nothing secret (old or new password and keys) left the client.
    let mut secrets = secrets_of("old", PASSWORD, &old_header, &me, &rk);
    secrets.extend(secrets_of("new", NEW_PW, &new_header, &again, &rk));
    let reqs = c.transport().requests();
    let change = reqs
        .iter()
        .find(|r| r.path == paths::ACCOUNT_PASSWORD)
        .expect("password change sent");
    let body = change.body.as_ref().unwrap();
    let b64 = |k: &opnterm_vault::AuthKey| text_forms(k.as_bytes())[5].clone();
    assert_eq!(
        body["current_auth_key"],
        b64(&derive_auth_key(PASSWORD, &old_header.salt, &old_header.kdf).unwrap())
    );
    assert_eq!(
        body["new_auth_key"],
        b64(&derive_auth_key(NEW_PW, &new_header.salt, &new_header.kdf).unwrap())
    );
    check(&reqs, &secrets);
}

#[tokio::test]
async fn wrong_current_password_sends_nothing() {
    let c = client();
    let (me, _) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    c.transport().clear_requests();
    let e = change_password(&c, &shared, &me.header, "not it", NEW_PW)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WrongPassword);
    assert_eq!(e.user_message(), "That is not the current master password.");
    assert!(c.transport().requests().is_empty(), "nothing sent");
    // The server refusing the current key (a header changed elsewhere) gives
    // the same message.
    c.transport().can(
        paths::ACCOUNT_PASSWORD,
        401,
        serde_json::json!({"code": "invalid_credentials", "message": "x"}),
    );
    let e = change_password(&c, &shared, &me.header, PASSWORD, NEW_PW)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WrongPassword);
    assert!(!shared.is_signed_out());
}

#[tokio::test]
async fn change_password_refuses_a_weak_cached_header() {
    let c = ServerClient::new(FakeServer::new()).with_kdf_floor(kdf());
    let (me, _) = admin(&c).await;
    let strict = ServerClient::new(FakeServer::new());
    let shared = SharedSession::new(me.session.clone());
    let e = change_password(&strict, &shared, &me.header, PASSWORD, NEW_PW)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WeakKdf);
    assert!(strict.transport().requests().is_empty());
}

#[tokio::test]
async fn two_factor_on_and_off() {
    let c = client();
    let (me, rk) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    assert!(!shared.user().totp_enabled);

    // A wrong password is caught on this device.
    c.transport().clear_requests();
    let e = start_two_factor(&c, &shared, &me.header, "nope")
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WrongPassword);
    assert!(c.transport().requests().is_empty());

    let setup = start_two_factor(&c, &shared, &me.header, PASSWORD)
        .await
        .unwrap();
    assert!(setup.otpauth_url.starts_with("otpauth://"));
    let e = confirm_two_factor(&c, &shared, "000000").await.unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    assert!(!shared.user().totp_enabled);
    let codes = confirm_two_factor(&c, &shared, TOTP_CODE).await.unwrap();
    assert_eq!(codes.len(), 10);
    assert!(shared.user().totp_enabled);

    // Turning it off needs the password and a code (or a recovery code).
    let e = disable_two_factor(&c, &shared, &me.header, PASSWORD, "000000")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    assert!(shared.user().totp_enabled);
    disable_two_factor(&c, &shared, &me.header, PASSWORD, &codes[0])
        .await
        .unwrap();
    assert!(!shared.user().totp_enabled);

    // Refused while the server requires two-factor, with a clear message.
    start_two_factor(&c, &shared, &me.header, PASSWORD)
        .await
        .unwrap();
    confirm_two_factor(&c, &shared, TOTP_CODE).await.unwrap();
    c.transport().set_require_2fa(true);
    let e = disable_two_factor(&c, &shared, &me.header, PASSWORD, TOTP_CODE)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::TwoFactorLocked);
    assert_eq!(
        e.user_message(),
        "This server requires two-factor sign-in, so it cannot be turned off."
    );
    assert!(shared.user().totp_enabled);

    let reqs = c.transport().requests();
    for p in [paths::TOTP_SETUP, paths::TOTP_CONFIRM, paths::TOTP_DISABLE] {
        assert!(reqs.iter().any(|r| r.path == p), "{p} covered");
    }
    // Every key sent is the auth key of the account, never the password.
    let expected = text_forms(
        derive_auth_key(PASSWORD, &me.header.salt, &me.header.kdf)
            .unwrap()
            .as_bytes(),
    )[5]
    .clone();
    for r in &reqs {
        if let Some(k) = r
            .body
            .as_ref()
            .and_then(|b| b.get("current_auth_key"))
            .and_then(|v| v.as_str())
        {
            assert_eq!(k, expected, "{}", r.path);
        }
    }
    check(&reqs, &secrets_of("me", PASSWORD, &me.header, &me, &rk));
}

#[tokio::test]
async fn sign_out_ends_the_session() {
    let c = client();
    let (me, rk) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    sign_out(&c, &shared).await.unwrap();
    assert!(shared.is_signed_out());
    let reqs = c.transport().requests();
    let out = reqs.iter().find(|r| r.path == paths::LOGOUT).unwrap();
    assert_eq!(
        out.body.as_ref().unwrap()["refresh_token"],
        me.session.refresh_token.expose()
    );
    assert_eq!(
        resume_session(&c, &me.session.refresh_token)
            .await
            .unwrap()
            .map(|_| ()),
        None
    );
    check(&reqs, &secrets_of("me", PASSWORD, &me.header, &me, &rk));
}

#[tokio::test]
async fn fresh_access_refreshes_once_and_rotates() {
    let c = Arc::new(client());
    let (me, _) = admin(&c).await;
    let mut s = me.session.clone();
    s.access_expires_at = 0;
    let shared = SharedSession::new(s);
    assert_eq!(shared.rotation(), 0);
    c.transport().clear_requests();
    // Many callers at once: one refresh, all get the same new token.
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let (c, shared) = (c.clone(), shared.clone());
        tasks.push(tokio::spawn(async move { fresh_access(&c, &shared).await }));
    }
    let mut tokens = Vec::new();
    for t in tasks {
        tokens.push(t.await.unwrap().unwrap().expose().to_string());
    }
    let refreshes = c
        .transport()
        .requests()
        .iter()
        .filter(|r| r.path == paths::TOKEN_REFRESH)
        .count();
    assert_eq!(refreshes, 1, "one refresh for all callers");
    assert!(tokens.windows(2).all(|w| w[0] == w[1]));
    assert_ne!(tokens[0], me.session.access_token.expose());
    assert_eq!(shared.rotation(), 1, "the rotated token must be saved");
    assert_ne!(shared.refresh_token(), me.session.refresh_token);
    // Still fresh: no second refresh.
    fresh_access(&c, &shared).await.unwrap();
    assert_eq!(shared.rotation(), 1);
}

#[tokio::test]
async fn refused_refresh_marks_signed_out() {
    let c = client();
    let (me, _) = admin(&c).await;
    let mut s = me.session.clone();
    s.access_expires_at = 0;
    let shared = SharedSession::new(s);
    c.transport().revoke_all();
    let e = admin_users(&c, &shared).await.unwrap_err();
    assert!(e.is_signed_out());
    assert!(shared.is_signed_out());
    assert_eq!(e.user_message(), "You are signed out. Sign in again.");
    // A network error is not a sign-out.
    let c2 = client();
    let (me2, _) = admin(&c2).await;
    let shared2 = SharedSession::new(me2.session.clone());
    c2.transport().can(
        paths::ADMIN_USERS,
        502,
        serde_json::Value::String("bad gateway".into()),
    );
    let e = admin_users(&c2, &shared2).await.unwrap_err();
    assert!(matches!(e, SyncError::Network(_)));
    assert!(!shared2.is_signed_out());
}

#[tokio::test]
async fn admin_calls() {
    let c = client();
    let (me, rk) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    assert!(shared.user().is_admin);
    let s = admin_settings(&c, &shared).await.unwrap();
    assert_eq!(
        s,
        AdminSettings {
            account_unlock: None,
            history_days: None,
            registration_open: false,
            require_2fa: false,
            web_client: None,
            server_sessions: None,
            signin_animation: None,
            update_check: None,
            server_sessions_new_accounts: None,
            discovery: None,
            remember_days: None,
            monitoring: None,
            device_unlock: None,
            session_limits: None,
        }
    );
    let s = admin_set_settings(
        &c,
        &shared,
        &AdminSettings {
            account_unlock: None,
            history_days: None,
            registration_open: false,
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
            session_limits: None,
        },
    )
    .await
    .unwrap();
    assert!(s.require_2fa);
    let invite = admin_create_invite(&c, &shared).await.unwrap();
    let token = parse_join_token(&invite.url, false).unwrap();
    // A second user registers with the invite.
    c.transport().set_require_2fa(false);
    let out = create_account_with(&c, "two@example.com", PASSWORD, "M", token, kdf())
        .await
        .unwrap();
    let two_rk = out.recovery;
    let two = match out.next {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("{other:?}"),
    };
    let users = admin_users(&c, &shared).await.unwrap().users;
    assert_eq!(users.len(), 2);
    let them = users.iter().find(|u| u.email == "two@example.com").unwrap();
    admin_set_disabled(&c, &shared, them.id, true)
        .await
        .unwrap();
    // Their refresh now fails: signed out.
    let theirs = SharedSession::new(Session {
        access_expires_at: 0,
        ..two.session.clone()
    });
    let e = fresh_access(&c, &theirs).await.unwrap_err();
    assert!(e.is_signed_out());
    assert!(theirs.is_signed_out());
    // Enabled again, they sign in; a non-admin is forbidden, and that is
    // not a sign-out.
    admin_set_disabled(&c, &shared, them.id, false)
        .await
        .unwrap();
    let worker = signed_in(sign_in(&c, "two@example.com", PASSWORD, "M").await.unwrap());
    let ws = SharedSession::new(worker.session.clone());
    let e = admin_users(&c, &ws).await.unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::Forbidden));
    assert!(!ws.is_signed_out());

    let reqs = c.transport().requests();
    for p in [
        paths::ADMIN_SETTINGS,
        paths::ADMIN_INVITES,
        paths::ADMIN_USERS,
    ] {
        assert!(reqs.iter().any(|r| r.path == p), "{p} covered");
    }
    assert!(reqs.iter().any(|r| r.path.ends_with("/disable")));
    let mut secrets = secrets_of("me", PASSWORD, &me.header, &me, &rk);
    secrets.extend(secrets_of("two", PASSWORD, &two.header, &two, &two_rk));
    check(&reqs, &secrets);
}

#[tokio::test]
async fn lost_answer_to_an_applied_password_change_is_recovered() {
    let c = client();
    let (me, rk) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    // The server applies the change, but its answer never arrives.
    c.transport().drop_response(paths::ACCOUNT_PASSWORD);
    let new_header = change_password(&c, &shared, &me.header, PASSWORD, NEW_PW)
        .await
        .expect("the server's header shows the change was applied");
    // What the app caches unlocks with the new password, and it is the
    // header the server holds.
    assert_eq!(
        account_key_bytes(&new_header.unlock(NEW_PW).unwrap()),
        account_key_bytes(&me.vault)
    );
    let again = signed_in(sign_in(&c, EMAIL, NEW_PW, "Laptop").await.unwrap());
    assert_eq!(again.header, new_header);
    let reqs = c.transport().requests();
    assert!(reqs.iter().any(|r| r.path == paths::ACCOUNT_VAULT));
    let mut secrets = secrets_of("old", PASSWORD, &me.header, &me, &rk);
    secrets.extend(secrets_of("new", NEW_PW, &new_header, &again, &rk));
    check(&reqs, &secrets);
}

#[tokio::test]
async fn gateway_error_without_a_change_stays_an_error() {
    let c = client();
    let (me, _) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    c.transport().can(
        paths::ACCOUNT_PASSWORD,
        502,
        serde_json::Value::String("bad gateway".into()),
    );
    let e = change_password(&c, &shared, &me.header, PASSWORD, NEW_PW)
        .await
        .unwrap_err();
    assert!(matches!(e, SyncError::Network(_)), "{e:?}");
    // The old password still works: nothing changed.
    signed_in(sign_in(&c, EMAIL, PASSWORD, "Laptop").await.unwrap());
}

#[tokio::test]
async fn stale_cached_header_means_changed_elsewhere() {
    let c = client();
    let (me, _) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    // The password changes (as if on another computer; this session stays).
    change_password(&c, &shared, &me.header, PASSWORD, NEW_PW)
        .await
        .unwrap();
    // This computer still has the old header: the old password passes the
    // local check, the server refuses its key, and its header differs.
    let e = change_password(&c, &shared, &me.header, PASSWORD, "yet another password!")
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::PasswordChangedElsewhere);
    assert_eq!(
        e.user_message(),
        "This account\u{2019}s password changed since this computer last saw it \u{2014} \
         sign in again with the current master password."
    );
}

#[tokio::test]
async fn turning_off_when_already_off() {
    let c = client();
    let (me, _) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    start_two_factor(&c, &shared, &me.header, PASSWORD)
        .await
        .unwrap();
    confirm_two_factor(&c, &shared, TOTP_CODE).await.unwrap();
    // Turned off (here, as if on another computer).
    disable_two_factor(&c, &shared, &me.header, PASSWORD, TOTP_CODE)
        .await
        .unwrap();
    // Pretend this computer still thinks it is on.
    let stale = SharedSession::new(Session {
        user: opnterm_proto::UserInfo {
            totp_enabled: true,
            ..me.session.user.clone()
        },
        ..me.session.clone()
    });
    let e = disable_two_factor(&c, &stale, &me.header, PASSWORD, TOTP_CODE)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::TwoFactorAlreadyOff);
    assert_eq!(e.user_message(), "Two-factor is already off.");
    assert!(!stale.user().totp_enabled, "the account info follows");
}

#[tokio::test]
async fn busy_while_a_call_runs_and_until_released() {
    let c = client();
    let (me, _) = admin(&c).await;
    let shared = SharedSession::new(me.session.clone());
    assert!(!shared.is_busy());
    let busy = shared.begin();
    let busy2 = shared.clone().begin();
    assert!(shared.is_busy());
    drop(busy);
    assert!(shared.is_busy(), "one call still runs");
    drop(busy2);
    assert!(!shared.is_busy());
}
