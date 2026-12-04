// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin account recovery, against the real server binary: off by default;
//! turning it on asks for the master password; an account is enrolled only
//! after its client was told (and only with its own recovery proof); a
//! request, an approval and the one-time code reset the password and keep
//! the vault; the code works once; another admin gets the key through a
//! grant; turning it off deletes every escrow; and nothing secret is sent.
mod common;

use common::*;
use opnterm_proto::{AdminRecoveryStatus, paths};
use opnterm_sync::testing::{Recording, assert_nothing_secret};
use opnterm_sync::*;
use opnterm_vault::admin_recovery::fingerprint;
use opnterm_vault::test_util::account_key_bytes;
use serde_json::json;

type Client = ServerClient<Recording<HttpTransport>>;

const PW: &str = "a long master password for the e2e test";
const USER_PW: &str = "the user's own long master password";
const NEW_PW: &str = "the password set with the admin's code";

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

async fn status(c: &Client, sh: &SharedSession) -> AdminRecoveryStatus {
    let a = fresh_access(c, sh).await.unwrap();
    c.admin_recovery_get(a.expose(), paths::ADMIN_RECOVERY)
        .await
        .unwrap()
}

/// A blocking call (the test server's helpers) inside the async test.
fn blocking<R>(f: impl FnOnce() -> R) -> R {
    tokio::task::block_in_place(f)
}

fn sql(dir: &std::path::Path, q: &str) {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(q).unwrap();
}

#[test]
fn an_admin_restores_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(restore(&s, dir.path()));
}

async fn restore(s: &Server, dir: &std::path::Path) {
    let c = connect(s);
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    let admin = signed_in(
        create_account_with(&c, "admin@example.com", PW, "Mac", Some(tok), client_kdf())
            .await
            .unwrap()
            .next,
    );
    let ash = SharedSession::new(admin.session.clone());
    set_setting(dir, "registration_open", "true");
    let user = signed_in(
        create_account_with(&c, "user@example.com", USER_PW, "Mac", None, client_kdf())
            .await
            .unwrap()
            .next,
    );
    let ush = SharedSession::new(user.session.clone());
    let user_key = account_key_bytes(&user.vault);

    // Off: nobody is told anything, admins only see it off.
    assert_eq!(admin_recovery_notice(&c, &ush).await.unwrap(), None);
    let st = status(&c, &ash).await;
    assert!(!st.on && st.public_key.is_none());
    let (code, _) =
        blocking(|| s.get_auth(paths::ADMIN_RECOVERY, ush.session().access_token.expose()));
    assert_eq!(code, 403);
    // A request while off records nothing.
    request_admin_recovery(&c, "user@example.com")
        .await
        .unwrap();
    assert!(status(&c, &ash).await.requests.is_empty());

    // Turning it on asks for the master password.
    let e = admin_recovery_enable(&c, &ash, &admin.header, "not the password")
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WrongPassword);
    let before = c.transport().requests().len();
    admin_recovery_enable(&c, &ash, &admin.header, PW)
        .await
        .unwrap();
    let st = status(&c, &ash).await;
    assert!(st.on && st.grant.is_some() && st.identity.is_some());
    // The admin who turned it on is enrolled; the user is not yet.
    assert_eq!((st.enrolled, st.accounts), (1, 2));
    assert_eq!(admin_recovery_notice(&c, &ash).await.unwrap(), None);
    let public: [u8; 32] = st
        .public_key
        .clone()
        .unwrap()
        .as_bytes()
        .try_into()
        .unwrap();

    // The user is told, with the key's fingerprint, before enrolling.
    let notice = admin_recovery_notice(&c, &ush).await.unwrap().unwrap();
    assert_eq!(notice.fingerprint, fingerprint(&public));
    // Not enrolled: a request records nothing.
    request_admin_recovery(&c, "user@example.com")
        .await
        .unwrap();
    assert!(status(&c, &ash).await.requests.is_empty());
    enroll_admin_recovery(&c, &ush, &user.vault, &notice)
        .await
        .unwrap();
    assert_eq!(admin_recovery_notice(&c, &ush).await.unwrap(), None);
    assert_eq!(status(&c, &ash).await.enrolled, 2);

    // An access token alone cannot plant an escrow: the proof must match.
    let (code, v) = blocking(|| {
        s.put_auth(
            paths::ACCOUNT_ADMIN_RECOVERY,
            ush.session().access_token.expose(),
            &json!({
                "public_key": b64(&public),
                "escrow": b64(&[3u8; 104]),
                "recovery_auth": b64(&[1u8; 32]),
            }),
        )
    });
    assert_eq!(
        (code, v["code"].as_str()),
        (401, Some("invalid_credentials")),
        "{v}"
    );

    // Forgot everything: the user asks; twice makes one request; an
    // unknown address looks the same.
    request_admin_recovery(&c, "user@example.com")
        .await
        .unwrap();
    request_admin_recovery(&c, "User@Example.com ")
        .await
        .unwrap();
    request_admin_recovery(&c, "nobody@example.com")
        .await
        .unwrap();
    let st = status(&c, &ash).await;
    assert_eq!(st.requests.len(), 1);
    let req = st.requests[0].clone();
    assert_eq!(
        (req.email.as_str(), req.state.as_str()),
        ("user@example.com", "pending")
    );
    assert!(req.escrow.is_some());

    // The admin approves: a one-time code, made on the admin's device.
    let code = admin_recovery_approve(&c, &ash, &admin.vault, &req)
        .await
        .unwrap();
    let st = status(&c, &ash).await;
    assert_eq!(st.requests[0].state, "approved");
    assert!(st.requests[0].expires_at.is_some());

    // The user resets with it, like with a recovery key.
    let new_rk = reset_with_recovery_key(&c, "user@example.com", &code.to_display(), NEW_PW, None)
        .await
        .unwrap();
    let reqs = c.transport().requests()[before..].to_vec();
    assert_nothing_secret(
        &reqs,
        &[
            ("admin password", PW.as_bytes().to_vec()),
            ("new password", NEW_PW.as_bytes().to_vec()),
            ("user's account key", user_key.to_vec()),
            (
                "admin's account key",
                account_key_bytes(&admin.vault).to_vec(),
            ),
            ("one-time code", code.to_display().into_bytes()),
            ("new recovery key", new_rk.to_display().into_bytes()),
        ],
    );
    let again = signed_in(
        sign_in(&c, "user@example.com", NEW_PW, "Mac")
            .await
            .unwrap(),
    );
    assert_eq!(account_key_bytes(&again.vault), user_key, "same vault");
    assert_eq!(status(&c, &ash).await.requests[0].state, "used");
    // The code is used up; the new personal recovery key works.
    let e = reset_with_recovery_key(&c, "user@example.com", &code.to_display(), USER_PW, None)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::RecoveryKeyWrong);

    // A request denied: no code.
    request_admin_recovery(&c, "user@example.com")
        .await
        .unwrap();
    let st = status(&c, &ash).await;
    let pending = st
        .requests
        .iter()
        .find(|r| r.state == "pending")
        .unwrap()
        .clone();
    // An approval whose proof is not the account's is refused.
    let (code, v) = blocking(|| {
        s.post_auth(
            &format!("/v1/admin/recovery/requests/{}/approve", pending.id),
            ash.session().access_token.expose(),
            &json!({"handoff": b64(&[1u8; 72]), "recovery_auth": b64(&[2u8; 32])}),
        )
    });
    assert_eq!(code, 400, "{v}");
    admin_recovery_deny(&c, &ash, pending.id).await.unwrap();
    let st = status(&c, &ash).await;
    assert!(st.requests.iter().any(|r| r.state == "denied"));

    // A second admin gets the key when the first opens the settings.
    sql(
        dir,
        "UPDATE users SET is_admin = 1 WHERE email = 'user@example.com'",
    );
    let ush = SharedSession::new(again.session.clone());
    let st = admin_recovery_prepare(&c, &ush, &again.vault)
        .await
        .unwrap();
    assert!(st.identity.is_some() && st.grant.is_none());
    let st = admin_recovery_prepare(&c, &ash, &admin.vault)
        .await
        .unwrap();
    assert!(st.without_key.is_empty());
    let st = status(&c, &ush).await;
    assert!(st.grant.is_some(), "granted");
    // Its copy works: it can approve.
    sql(
        dir,
        "UPDATE users SET is_admin = 0 WHERE email = 'user@example.com'",
    );
    request_admin_recovery(&c, "admin@example.com")
        .await
        .unwrap();
    sql(
        dir,
        "UPDATE users SET is_admin = 1 WHERE email = 'user@example.com'",
    );
    let st = status(&c, &ush).await;
    let r = st
        .requests
        .iter()
        .find(|r| r.state == "pending")
        .unwrap()
        .clone();
    admin_recovery_approve(&c, &ush, &again.vault, &r)
        .await
        .unwrap();

    // Off: every escrow and request goes; nobody is told anything.
    let e = admin_recovery_disable(&c, &ash, &admin.header, "wrong")
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WrongPassword);
    admin_recovery_disable(&c, &ash, &admin.header, PW)
        .await
        .unwrap();
    let st = status(&c, &ash).await;
    assert!(!st.on && st.requests.is_empty() && st.grant.is_none());
    assert_eq!(st.enrolled, 0);
    assert_eq!(admin_recovery_notice(&c, &ush).await.unwrap(), None);
    let out = s.output().join("\n");
    assert!(out.contains("account recovery approved"), "{out}");
    assert!(!out.contains("user@example.com"), "no addresses in the log");
}

#[test]
fn admins_only_and_on_once() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (st, v) = s.get_auth(paths::ADMIN_RECOVERY, &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["on"], json!(false));
    // Enabling needs an identity first, and the right lengths.
    let (st, _) = s.post_auth(
        paths::ADMIN_RECOVERY_ENABLE,
        &a,
        &json!({"current_auth_key": b64(&[0u8; 31]), "public_key": b64(&[1u8; 32]), "grant": b64(&[2u8; 104])}),
    );
    assert_eq!(st, 400);
    let (st, v) = s.post_auth(
        paths::ADMIN_RECOVERY_GRANT,
        &a,
        &json!({"user_id": uuid::Uuid::new_v4(), "grant": b64(&[2u8; 104])}),
    );
    assert_eq!(st, 400, "off: {v}");
    let (st, v) = s.post_auth(
        &format!("/v1/admin/recovery/requests/{}/deny", uuid::Uuid::new_v4()),
        &a,
        &json!({}),
    );
    assert_eq!((st, v["code"].as_str()), (404, Some("not_found")), "{v}");
}
