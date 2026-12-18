// SPDX-License-Identifier: AGPL-3.0-or-later
//! Creating accounts on the server's web page (`opnterm_web_core::join`)
//! against the real server binary: the first admin with the setup token,
//! an invited account when the server requires two-factor (set up in the
//! page), and two-factor offered after set-up. Nothing secret in any
//! request.
mod common;

use common::*;
use opnterm_sync::testing::{Recording, assert_nothing_secret};
use opnterm_sync::*;
use opnterm_web_core::account::{SignInStep, WebAccount, start_sign_in};
use opnterm_web_core::core::ids::WorkspaceId;
use opnterm_web_core::edit::Change;
use opnterm_web_core::join::{
    Created, create_account, finish_required_two_factor, start_required_two_factor,
};
use serde_json::json;

type T = Recording<HttpTransport>;
type Client = ServerClient<T>;

const PW: &str = "a long master password for the set-up test";
const URL: &str = "http://localhost";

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

fn secrets() -> [(&'static str, Vec<u8>); 1] {
    [("master password", PW.as_bytes().to_vec())]
}

fn done(step: SignInStep<T>) -> Box<WebAccount<T>> {
    match step {
        SignInStep::Done(a) => a,
        _ => panic!("expected to be signed in"),
    }
}

async fn create(
    s: &Server,
    c: &Client,
    email: &str,
    token: Option<JoinToken>,
) -> Result<Created<T>, SyncError> {
    create_account(c, || connect(s), email, PW, token, URL).await
}

#[test]
fn web_page_creates_the_admin_account() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let tok = s.setup_token.clone().expect("setup link printed");
    // The link the server printed carries the token after `#`.
    assert_eq!(
        opnterm_web_core::join::token_in_link(&format!("{URL}/#setup={tok}")),
        Some(JoinToken::Setup(tok.clone()))
    );
    runtime().block_on(async {
        let c = connect(&s);
        // No token, or a wrong one: refused while the server has no admin.
        assert!(create(&s, &c, "admin@example.com", None).await.is_err());
        let wrong = JoinToken::Setup("A".repeat(43));
        assert!(
            create(&s, &c, "admin@example.com", Some(wrong))
                .await
                .is_err()
        );

        let made = create(
            &s,
            &c,
            "admin@example.com",
            Some(JoinToken::Setup(tok.clone())),
        )
        .await
        .unwrap();
        opnterm_vault::RecoveryKey::parse(&made.recovery).expect("a recovery key");
        let mut a = done(made.next);
        assert!(a.user().is_admin);
        assert!(!a.user().totp_enabled);

        // The page gives the new account its first workspace.
        assert!(a.view().workspaces.is_empty());
        a.change(Change::NewWorkspace(WorkspaceId::new(), a.user().email), 1)
            .unwrap();
        a.sync().await.unwrap();
        assert_eq!(a.unsynced(), 0);

        // The setup token is used up.
        assert!(
            create(&s, &c, "second@example.com", Some(JoinToken::Setup(tok)))
                .await
                .is_err()
        );

        // Signing in again (another browser) finds the workspace.
        let c2 = connect(&s);
        let mut b = done(
            start_sign_in(&c2, || connect(&s), "admin@example.com", PW, URL)
                .await
                .unwrap(),
        );
        b.sync().await.unwrap();
        let names: Vec<_> = b
            .view()
            .workspaces
            .iter()
            .map(|w| w.name().to_string())
            .collect();
        assert_eq!(names, ["admin@example.com"]);

        for rec in [&c, &c2, a.client(), b.client()] {
            assert_nothing_secret(&rec.transport().requests(), &secrets());
        }
    });
}

#[test]
fn invited_account_sets_up_required_two_factor_in_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": true}),
    );
    assert_eq!(st, 200, "{v}");
    let (st, inv) = s.post_auth("/v1/admin/invites", &a, &json!({}));
    assert_eq!(st, 200, "{inv}");
    let invite = inv["token"].as_str().unwrap().to_string();
    runtime().block_on(async {
        let c = connect(&s);
        let made = create(&s, &c, "new@example.com", Some(JoinToken::Invite(invite)))
            .await
            .unwrap();
        let SignInStep::NeedsTwoFactorSetup(pending) = made.next else {
            panic!("expected two-factor set-up first");
        };
        let setup = start_required_two_factor(&c, &pending).await.unwrap();
        let mut auth = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
        let (acct, codes) = finish_required_two_factor(connect(&s), pending, &auth.code(), URL)
            .await
            .map_err(|(e, _)| e)
            .unwrap();
        assert_eq!(codes.len(), 10);
        assert!(acct.user().totp_enabled);
        assert!(!acct.user().is_admin);

        // From now on signing in asks for a code.
        let again = start_sign_in(&connect(&s), || connect(&s), "new@example.com", PW, URL)
            .await
            .unwrap();
        assert!(matches!(again, SignInStep::NeedsCode(_)));
        assert_nothing_secret(&c.transport().requests(), &secrets());
    });
}

#[test]
fn two_factor_offered_after_set_up() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let tok = s.setup_token.clone().expect("setup link printed");
    runtime().block_on(async {
        let c = connect(&s);
        let made = create(&s, &c, "admin@example.com", Some(JoinToken::Setup(tok)))
            .await
            .unwrap();
        let a = done(made.next);
        // The master password is checked in the page first.
        assert!(a.start_two_factor("not the password at all").await.is_err());
        let setup = a.start_two_factor(PW).await.unwrap();
        let mut auth = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
        let codes = a.confirm_two_factor(&auth.code()).await.unwrap();
        assert_eq!(codes.len(), 10);
        assert!(a.user().totp_enabled);
        assert_nothing_secret(&a.client().transport().requests(), &secrets());
    });
}

/// The sign-in animation: the admin's default, each person's own choice
/// (kept on the account), and ids checked but not limited to today's list.
#[test]
fn sign_in_animation_default_and_own_choice() {
    const SETTINGS: &str = "/v1/admin/settings";
    const PREFS: &str = "/v1/account/preferences";
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);

    // Defaults: Match skin, and no update check.
    let (st, v) = s.get_auth(SETTINGS, &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["signin_animation"], json!("match_skin"));
    assert_eq!(v["update_check"], json!(false));

    // Someone else signs up (registration open) and has no choice yet.
    let (st, _) = s.put_auth(
        SETTINGS,
        &a,
        &json!({"registration_open": true, "require_2fa": false}),
    );
    assert_eq!(st, 200);
    let user = Account::new("user@example.com");
    let (st, r) = s.post("/v1/register", &user.register_body(None, None));
    assert_eq!(st, 200, "{r}");
    let u = access(&r);
    let (st, v) = s.get_auth(PREFS, &u);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["signin_animation"], json!(null));
    assert_eq!(v["server_signin_animation"], json!("match_skin"));

    // Their own choice; the server's default in the answer is ignored.
    let (st, v) = s.put_auth(
        PREFS,
        &u,
        &json!({"signin_animation": "real_blood", "server_signin_animation": "off"}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["signin_animation"], json!("real_blood"));
    assert_eq!(v["server_signin_animation"], json!("match_skin"));
    // Only Match skin, Off and Real blood are accepted: a removed animation
    // and a malformed id are refused, and the saved choice stays.
    for bad in [
        "live_wire",
        "molten_pour",
        "torn_open",
        "pressure_release",
        "Bad id!",
    ] {
        let (st, _) = s.put_auth(PREFS, &u, &json!({"signin_animation": bad}));
        assert_eq!(st, 400, "{bad}");
    }
    let (st, _) = s.put_auth(PREFS, &u, &json!({"signin_animation": "match_skin"}));
    assert_eq!(st, 200);
    let (_, v) = s.get_auth(PREFS, &u);
    assert_eq!(v["signin_animation"], json!("match_skin"));

    // The admin changes the default: it shows for everyone, and saving the
    // settings without the field (an older app) leaves it.
    let (st, v) = s.put_auth(
        SETTINGS,
        &a,
        &json!({"registration_open": false, "require_2fa": false, "signin_animation": "off"}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["signin_animation"], json!("off"));
    let (st, _) = s.put_auth(
        SETTINGS,
        &a,
        &json!({"registration_open": false, "require_2fa": false, "signin_animation": "x y"}),
    );
    assert_eq!(st, 400);
    let (st, _) = s.put_auth(
        SETTINGS,
        &a,
        &json!({"registration_open": false, "require_2fa": false, "signin_animation": "live_wire"}),
    );
    assert_eq!(st, 400);
    s.put_auth(
        SETTINGS,
        &a,
        &json!({"registration_open": false, "require_2fa": false}),
    );
    let (_, v) = s.get_auth(PREFS, &u);
    assert_eq!(v["server_signin_animation"], json!("off"));

    // A value stored by an older server (a removed animation) reads as Match
    // skin, for the default and for a person's own choice; it never fails.
    {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        c.execute(
            "INSERT INTO settings (key, value) VALUES ('signin_animation', 'molten_pour')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )
        .unwrap();
        c.execute("UPDATE users SET signin_animation = 'torn_open'", [])
            .unwrap();
    }
    let (st, v) = s.get_auth(PREFS, &u);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["signin_animation"], json!("match_skin"));
    assert_eq!(v["server_signin_animation"], json!("match_skin"));
    let (st, v) = s.get_auth(SETTINGS, &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["signin_animation"], json!("match_skin"));

    // Back to the server's default.
    let (st, v) = s.put_auth(PREFS, &u, &json!({"signin_animation": null}));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["signin_animation"], json!(null));
    // ... and it stays cleared on the next read (and with the field absent).
    let (_, v) = s.get_auth(PREFS, &u);
    assert_eq!(v["signin_animation"], json!(null));
    let (st, _) = s.put_auth(PREFS, &u, &json!({"signin_animation": "off"}));
    assert_eq!(st, 200);
    let (st, v) = s.put_auth(PREFS, &u, &json!({}));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["signin_animation"], json!(null));

    // Only for the signed-in person; the admin settings only for admins.
    assert_ne!(s.get(PREFS).0, 200);
    assert_eq!(
        s.put_auth(
            SETTINGS,
            &u,
            &json!({"registration_open": true, "require_2fa": false})
        )
        .0,
        403
    );
}
