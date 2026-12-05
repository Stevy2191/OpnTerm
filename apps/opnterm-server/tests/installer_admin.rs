// SPDX-License-Identifier: AGPL-3.0-or-later
//! The installer's admin account (`create-admin`, `reset-admin-password`)
//! and signing in with a user name: the temporary password leads only to
//! choosing the master password, then stops working; it expires; user
//! names and emails both sign in, and an unknown one is answered like a
//! wrong password.

mod common;

use common::*;
use opnterm_vault::create_server_vault;
use serde_json::{Value, json};

/// `create-admin`; returns the temporary password.
fn create_admin(dir: &std::path::Path, secret: &str, user: &str, email: &str) -> String {
    let (st, out, err) = run_args(
        dir,
        secret,
        &["create-admin", "--username", user, "--email", email],
    );
    assert!(st.success(), "{out}{err}");
    password_in(&out)
}

fn password_in(out: &str) -> String {
    assert!(out.contains("good until: "), "{out}");
    let pw = out
        .lines()
        .find_map(|l| l.strip_prefix("temporary password: "))
        .unwrap_or_else(|| panic!("no password in {out}"))
        .to_string();
    assert_eq!(pw.len(), 20, "{pw}");
    pw
}

/// The new vault, as the web page sends it after the temporary password.
fn account_setup_body(challenge: &str) -> (Value, Account) {
    let (vault, header, _recovery, auth) = create_server_vault(PASSWORD, client_kdf()).unwrap();
    let body = json!({
        "challenge": challenge,
        "auth_key": b64(auth.as_bytes()),
        "salt": b64(&header.salt),
        "kdf": {"m_kib": header.kdf.m_kib, "t": header.kdf.t, "p": header.kdf.p},
        "vault_header": b64(&serde_json::to_vec(&header).unwrap()),
        "device_name": "Web browser",
        "recovery": {
            "recovery_auth": b64(vault.recovery_auth().as_bytes()),
            "sealed": b64(&header.by_recovery),
        },
    });
    let account = Account {
        email: "admin@example.com".into(),
        header,
        auth_key: *auth.as_bytes(),
    };
    (body, account)
}

#[test]
fn installer_admin_chooses_the_master_password_at_first_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    let setup = s
        .setup_token
        .clone()
        .expect("a new server prints its setup link");
    let pw = create_admin(dir.path(), &secret, "Admin", "Admin@Example.com");

    // No setup link any more: the admin exists.
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["setup_needed"], false, "{info}");
    let (st, v) = s.post(
        "/v1/register",
        &Account::new("x@example.com").register_body(Some(&setup), None),
    );
    assert_ne!(st, 200, "the setup link still made an account: {v}");

    // The temporary password, with the user name or the email: set-up next.
    for name in ["admin", "ADMIN@example.com"] {
        let (st, v) = app_login(&s, name, &pw);
        assert_eq!(st, 200, "{name}: {v}");
        assert_eq!(v["status"], "account_setup_required", "{v}");
    }
    let (_, v) = app_login(&s, "admin", &pw);
    let challenge = v["challenge"].as_str().unwrap().to_string();

    // A pending account has no vault and no session to reach it with.
    let (st, _) = s.get_auth("/v1/account/vault", &challenge);
    assert_eq!(st, 401);

    let (body, account) = account_setup_body(&challenge);
    let (st, v) = s.post("/v1/login/account-setup", &body);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "ok", "{v}");
    assert_eq!(v["user"]["username"], "admin", "{v}");
    assert_eq!(v["user"]["email"], "admin@example.com", "{v}");
    assert_eq!(v["user"]["is_admin"], true, "{v}");
    assert_eq!(v["user"]["recovery_enrolled"], true, "{v}");
    let (st, vault) = s.get_auth("/v1/account/vault", &access(&v));
    assert_eq!(st, 200, "{vault}");
    assert_eq!(
        unb64(&vault["vault_header"]),
        serde_json::to_vec(&account.header).unwrap()
    );

    // Used up: the challenge again, and the temporary password.
    let (st, _) = s.post("/v1/login/account-setup", &body);
    assert_eq!(st, 401);
    let (st, v) = app_login(&s, "admin", &pw);
    assert_eq!(st, 401, "{v}");
    assert_eq!(v["code"], "invalid_credentials", "{v}");
    // The master password, with either name.
    for name in ["admin", "admin@example.com"] {
        let (st, v) = app_login(&s, name, PASSWORD);
        assert_eq!(st, 200, "{name}: {v}");
        assert_eq!(v["status"], "ok", "{v}");
    }
    // Nothing waits any more.
    let (st, out, err) = run_args(dir.path(), &secret, &["reset-admin-password"]);
    assert!(!st.success(), "{out}");
    assert!(err.contains("no admin account waits"), "{err}");
    let (st, _, err) = run_args(
        dir.path(),
        &secret,
        &[
            "create-admin",
            "--username",
            "other",
            "--email",
            "o@example.com",
        ],
    );
    assert!(!st.success());
    assert!(err.contains("already has accounts"), "{err}");
}

#[test]
fn an_expired_temporary_password_is_refused_until_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    let old = create_admin(dir.path(), &secret, "root", "root@example.com");
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute("UPDATE users SET pending_until = ?1", [now() - 1])
        .unwrap();
    let (st, v) = app_login(&s, "root", &old);
    assert_eq!(st, 401, "{v}");
    assert_eq!(v["code"], "invalid_credentials", "{v}");

    let (st, out, err) = run_args(dir.path(), &secret, &["reset-admin-password"]);
    assert!(st.success(), "{out}{err}");
    let new = password_in(&out);
    assert!(
        out.contains("admin account: root (root@example.com)"),
        "{out}"
    );
    assert_ne!(new, old);
    let (st, _) = app_login(&s, "root", &old);
    assert_eq!(st, 401);
    let (st, v) = app_login(&s, "root", &new);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "account_setup_required", "{v}");

    // Running create-admin again (the installer re-run) replaces it.
    let again = create_admin(dir.path(), &secret, "boss", "boss@example.com");
    let (st, _) = app_login(&s, "root", &new);
    assert_eq!(st, 401);
    let (st, v) = app_login(&s, "boss", &again);
    assert_eq!(v["status"], "account_setup_required", "{st} {v}");
}

#[test]
fn create_admin_checks_what_it_is_given() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    for args in [
        &[
            "create-admin",
            "--username",
            "-bad",
            "--email",
            "a@example.com",
        ][..],
        &[
            "create-admin",
            "--username",
            "ok",
            "--email",
            "not-an-email",
        ][..],
        &["create-admin", "--email", "a@example.com"][..],
        &[
            "create-admin",
            "--username",
            "ok",
            "--email",
            "a@example.com",
            "--x",
        ][..],
    ] {
        let (st, out, err) = run_args(dir.path(), &secret, args);
        assert!(!st.success(), "{args:?}: {out}");
        assert!(!out.contains("temporary password"), "{args:?}: {out}");
        assert!(!err.is_empty());
    }
}

#[test]
fn user_names_sign_in_like_emails_and_unknown_ones_like_wrong_passwords() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, v) = with_admin(dir.path());
    // Made from the email.
    assert_eq!(v["user"]["username"], "admin", "{v}");
    let token = "invite-token-1";
    insert_invite(dir.path(), token, now() + 3600);
    let other = Account::new("admin@other.example");
    let (st, v) = s.post("/v1/register", &other.register_body(None, Some(token)));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["user"]["username"], "admin2", "{v}");

    // A wrong password and an unknown name get the same answer.
    let wrong = s.post("/v1/login", &login_body("admin", &[7u8; 32]));
    let unknown = s.post("/v1/login", &login_body("nobody", &[7u8; 32]));
    let bad = s.post("/v1/login", &login_body("-not valid-", &[7u8; 32]));
    assert_eq!(wrong.0, 401);
    assert_eq!(wrong, unknown);
    assert_eq!(wrong, bad);
    // Prelogin of an unknown name gives a salt, the same each time.
    let (st, a) = s.post("/v1/prelogin", &json!({"email": "nobody"}));
    assert_eq!(st, 200, "{a}");
    let (_, b) = s.post("/v1/prelogin", &json!({"email": "nobody"}));
    assert_eq!(a, b);
    let (_, c) = s.post("/v1/prelogin", &json!({"email": "nobody@example.com"}));
    assert_ne!(a["salt"], c["salt"]);

    let (st, v) = s.post("/v1/login", &login_body("admin", &admin.auth_key));
    assert_eq!(st, 200, "{v}");
    let tok = access(&v);
    // Change it; a taken one is refused; the old one no longer signs in.
    let (st, e) = s.put_auth("/v1/account/username", &tok, &json!({"username": "admin2"}));
    assert_eq!(st, 409, "{e}");
    assert_eq!(e["code"], "username_taken", "{e}");
    let (st, e) = s.put_auth(
        "/v1/account/username",
        &tok,
        &json!({"username": "no spaces"}),
    );
    assert_eq!(st, 400, "{e}");
    let (st, e) = s.put_auth(
        "/v1/account/username",
        &tok,
        &json!({"username": " Sam.Ops "}),
    );
    assert_eq!(st, 200, "{e}");
    let (st, _) = s.post("/v1/login", &login_body("admin", &admin.auth_key));
    assert_eq!(st, 401);
    let (st, v) = s.post("/v1/login", &login_body("sam.ops", &admin.auth_key));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["user"]["username"], "sam.ops", "{v}");
}

#[test]
fn accounts_from_before_get_a_user_name_when_the_server_starts() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let (s, admin, _) = {
        let s = Server::start(dir.path(), &secret);
        let admin = Account::new("j.doe+ops@example.com");
        let tok = s.setup_token.clone().unwrap();
        let (st, v) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
        assert_eq!(st, 200, "{v}");
        (s, admin, v)
    };
    s.stop();
    // As a 0.4.3 server left it.
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    c.execute("UPDATE users SET username = NULL", []).unwrap();
    drop(c);
    let s = Server::start(dir.path(), &secret);
    let (st, v) = s.post("/v1/login", &login_body("j.doe-ops", &admin.auth_key));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["user"]["username"], "j.doe-ops", "{v}");
}
