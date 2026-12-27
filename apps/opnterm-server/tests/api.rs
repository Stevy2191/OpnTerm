// SPDX-License-Identifier: AGPL-3.0-or-later
//! Integration tests against the real `opnterm-server` binary.
mod common;

use common::*;
use opnterm_vault::VaultHeader;
use serde_json::{Value, json};

fn code(v: &Value) -> &str {
    v["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code in {v}"))
}

#[test]
fn info_before_and_after_setup() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    // /v1/info needs no version header.
    let r = s.client.get(format!("{}/v1/info", s.base)).send().unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let v: Value = r.json().unwrap();
    assert_eq!(v["api_version"], 4);
    assert_eq!(v["server_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["setup_needed"], true);
    assert_eq!(v["registration_open"], false);
    assert_eq!(v["require_2fa"], false);

    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().unwrap();
    let (st, _) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(st, 200);
    let (_, v) = s.get("/v1/info");
    assert_eq!(v["setup_needed"], false);

    let r = s.client.get(format!("{}/healthz", s.base)).send().unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.text().unwrap(), "ok");
}

#[test]
fn missing_api_header_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let send = |hdr: Option<&str>| {
        let mut rb = s
            .client
            .post(format!("{}/v1/prelogin", s.base))
            .json(&json!({"email": "a@example.com"}));
        if let Some(h) = hdr {
            rb = rb.header("OpnTerm-Api", h);
        }
        let r = rb.send().unwrap();
        (r.status().as_u16(), r.json::<Value>().unwrap())
    };
    for hdr in [None, Some("1"), Some("2"), Some("3"), Some("")] {
        let (st, v) = send(hdr);
        assert_eq!(st, 400, "{hdr:?}");
        assert_eq!(code(&v), "unsupported_api_version");
    }
    assert_eq!(send(Some("4")).0, 200);
    // Unknown /v1 routes too, and the vault route.
    let r = s
        .client
        .get(format!("{}/v1/account/vault", s.base))
        .send()
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
}

#[test]
fn setup_token_creates_admin_once() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let tok = s.setup_token.clone().expect("setup link");
    assert_eq!(tok.len(), 43, "32 bytes base64url");

    let a = Account::new("first@example.com");
    // No token, or a wrong one, before any user exists.
    let (st, v) = s.post("/v1/register", &a.register_body(None, None));
    assert_eq!((st, code(&v)), (400, "setup_token_invalid"));
    let (st, v) = s.post("/v1/register", &a.register_body(Some("nope"), None));
    assert_eq!((st, code(&v)), (400, "setup_token_invalid"));

    let (st, v) = s.post("/v1/register", &a.register_body(Some(&tok), None));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "ok");
    assert_eq!(v["user"]["is_admin"], true);
    assert_eq!(v["user"]["email"], "first@example.com");
    assert_eq!(v["access_expires_in"], 900);

    // Second use: registration is now closed and the setup token is gone.
    let b = Account::new("second@example.com");
    let (st, v) = s.post("/v1/register", &b.register_body(Some(&tok), None));
    assert_eq!((st, code(&v)), (403, "registration_closed"));
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    let n: i64 = c
        .query_row("SELECT COUNT(*) FROM setup", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);

    // The setup page never says whether a token is valid.
    let page = |t: &str| {
        let r = s
            .client
            .get(format!("{}/setup/{t}", s.base))
            .send()
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
        let csp = r.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(csp, "default-src 'none'; style-src 'unsafe-inline'");
        r.text().unwrap().replace(t, "TOKEN")
    };
    let p1 = page(&tok);
    assert!(p1.contains("http://localhost"));
    assert!(p1.contains("Connect to a server"));
    assert_eq!(p1, page("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"));
    let inv = s
        .client
        .get(format!("{}/invite/<script>", s.base))
        .send()
        .unwrap()
        .text()
        .unwrap();
    assert!(!inv.contains("<script>"));

    // After a restart with users, no new setup link is printed.
    let secret = random_secret();
    drop(s);
    let s2 = Server::start(dir.path(), &secret);
    assert!(s2.setup_token.is_none());
}

#[test]
fn registration_closed_without_invite() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, _) = with_admin(dir.path());
    let b = Account::new("b@example.com");
    let (st, v) = s.post("/v1/register", &b.register_body(None, None));
    assert_eq!((st, code(&v)), (403, "registration_closed"));
    let (st, v) = s.post("/v1/register", &b.register_body(None, Some("bogus")));
    assert_eq!((st, code(&v)), (400, "invite_invalid"));
}

#[test]
fn open_registration_allows() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    set_setting(dir.path(), "registration_open", "true");
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["registration_open"], true);
    let b = Account::new("B@Example.com ");
    let (st, v) = s.post("/v1/register", &b.register_body(None, None));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["user"]["is_admin"], false);
    assert_eq!(v["user"]["email"], "b@example.com");
    // Same email again (any case) is taken.
    let c = Account::new("b@EXAMPLE.com");
    let (st, v) = s.post("/v1/register", &c.register_body(None, None));
    assert_eq!((st, code(&v)), (409, "email_taken"));
    let (st, v) = s.post(
        "/v1/register",
        &Account::new(&admin.email).register_body(None, None),
    );
    assert_eq!((st, code(&v)), (409, "email_taken"));
}

#[test]
fn register_validates_input() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, _) = with_admin(dir.path());
    set_setting(dir.path(), "registration_open", "true");
    let a = Account::new("v@example.com");
    let cases: Vec<(&str, Value)> = vec![
        ("email", json!("not-an-email")),
        ("auth_key", json!(b64(&[1; 31]))),
        ("salt", json!(b64(&[1; 15]))),
        ("kdf", json!({"m_kib": 7, "t": 1, "p": 1})),
        ("kdf", json!({"m_kib": 64, "t": 0, "p": 1})),
        ("kdf", json!({"m_kib": 64, "t": 21, "p": 1})),
        ("kdf", json!({"m_kib": 64, "t": 1, "p": 17})),
        ("kdf", json!({"m_kib": 16, "t": 1, "p": 4})),
        ("kdf", json!({"m_kib": 1048577, "t": 1, "p": 1})),
        ("vault_header", json!(b64(&vec![0; 64 * 1024 + 1]))),
        ("vault_header", json!("")),
    ];
    for (field, val) in cases {
        let mut body = a.register_body(None, None);
        body[field] = val.clone();
        let (st, v) = s.post("/v1/register", &body);
        assert_eq!((st, code(&v)), (400, "bad_request"), "{field} = {val}");
    }
    // Malformed JSON and oversize bodies.
    let r = s
        .client
        .post(format!("{}/v1/register", s.base))
        .header("OpnTerm-Api", "4")
        .header("content-type", "application/json")
        .body("{not json")
        .send()
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
    let v: Value = r.json().unwrap();
    assert_eq!(code(&v), "bad_request");
    let mut big = a.register_body(None, None);
    big["device_name"] = json!("x".repeat(200 * 1024));
    let (st, v) = s.post("/v1/register", &big);
    assert_eq!((st, code(&v)), (400, "bad_request"), "{v}");
}

#[test]
fn invite_single_use_and_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, _) = with_admin(dir.path());
    insert_invite(dir.path(), "good-invite-token", now() + 3600);
    insert_invite(dir.path(), "old-invite-token", now() - 1);

    let b = Account::new("b@example.com");
    let (st, v) = s.post(
        "/v1/register",
        &b.register_body(None, Some("old-invite-token")),
    );
    assert_eq!((st, code(&v)), (400, "invite_invalid"));

    let (st, v) = s.post(
        "/v1/register",
        &b.register_body(None, Some("good-invite-token")),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["user"]["is_admin"], false);

    let c = Account::new("c@example.com");
    let (st, v) = s.post(
        "/v1/register",
        &c.register_body(None, Some("good-invite-token")),
    );
    assert_eq!((st, code(&v)), (400, "invite_invalid"));

    // A failed registration (email taken) does not burn the invite.
    insert_invite(dir.path(), "third-invite", now() + 3600);
    let dup = Account::new("b@example.com");
    let (st, v) = s.post(
        "/v1/register",
        &dup.register_body(None, Some("third-invite")),
    );
    assert_eq!((st, code(&v)), (409, "email_taken"));
    let (st, _) = s.post("/v1/register", &c.register_body(None, Some("third-invite")));
    assert_eq!(st, 200);
}

#[test]
fn prelogin_known_vs_unknown_indistinguishable() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().unwrap();
    assert_eq!(
        s.post("/v1/register", &admin.register_body(Some(&tok), None))
            .0,
        200
    );

    let (st, known) = s.post("/v1/prelogin", &json!({"email": " Admin@Example.com"}));
    assert_eq!(st, 200);
    let (st, unknown) = s.post("/v1/prelogin", &json!({"email": "ghost@example.com"}));
    assert_eq!(st, 200);

    let keys = |v: &Value| {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        let mut kk: Vec<String> = v["kdf"].as_object().unwrap().keys().cloned().collect();
        kk.sort();
        (k, kk)
    };
    assert_eq!(keys(&known), keys(&unknown));
    assert_eq!(unb64(&known["salt"]), admin.header.salt.to_vec());
    assert_eq!(known["kdf"], json!({"m_kib": 64, "t": 1, "p": 1}));
    assert_eq!(unb64(&unknown["salt"]).len(), 16);
    assert_eq!(unknown["kdf"], json!({"m_kib": 65536, "t": 3, "p": 1}));

    // Deterministic for the same unknown email, across calls and restarts.
    let (_, again) = s.post("/v1/prelogin", &json!({"email": "GHOST@example.com"}));
    assert_eq!(again, unknown);
    let (_, other) = s.post("/v1/prelogin", &json!({"email": "ghost2@example.com"}));
    assert_ne!(other["salt"], unknown["salt"]);
    assert_eq!(s.stop().code(), Some(0));
    let s = Server::start(dir.path(), &secret);
    let (_, after) = s.post("/v1/prelogin", &json!({"email": "ghost@example.com"}));
    assert_eq!(after, unknown);
    // A different server secret gives a different fake salt.
    drop(s);
    let s = Server::start(dir.path(), &random_secret());
    let (_, diff) = s.post("/v1/prelogin", &json!({"email": "ghost@example.com"}));
    assert_ne!(diff["salt"], unknown["salt"]);
}

#[test]
fn login_ok_and_wrong_key_same_error_as_unknown_email() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());

    let (st, v) = app_login(&s, &admin.email, PASSWORD);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "ok");
    assert_eq!(v["user"]["email"], "admin@example.com");
    assert!(v["access_token"].as_str().unwrap().starts_with("v1."));
    assert_eq!(v["refresh_token"].as_str().unwrap().len(), 43);

    let (st_wrong, wrong) = app_login(&s, &admin.email, "wrong password");
    let (st_unknown, unknown) = app_login(&s, "nobody@example.com", PASSWORD);
    assert_eq!(st_wrong, 401);
    assert_eq!((st_wrong, &wrong), (st_unknown, &unknown));
    assert_eq!(code(&wrong), "invalid_credentials");

    // Disabled accounts are refused only after a correct key.
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    c.execute("UPDATE users SET disabled = 1", []).unwrap();
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!((st, code(&v)), (403, "account_disabled"));
    let (st, v) = app_login(&s, &admin.email, "wrong password");
    assert_eq!((st, code(&v)), (401, "invalid_credentials"));
}

#[test]
fn vault_fetch_roundtrip_unlocks_on_client() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    let (_, v) = app_login(&s, &admin.email, PASSWORD);
    let access = v["access_token"].as_str().unwrap();
    let (st, vault) = s.get_auth("/v1/account/vault", access);
    assert_eq!(st, 200, "{vault}");
    let header: VaultHeader = serde_json::from_slice(&unb64(&vault["vault_header"])).unwrap();
    assert_eq!(header, admin.header);
    assert_eq!(unb64(&vault["salt"]), admin.header.salt.to_vec());
    let (_vault, auth) = header.unlock_server(PASSWORD).unwrap();
    assert_eq!(auth.as_bytes(), &admin.auth_key);
    assert!(header.unlock_server("wrong").is_err());

    // No token, a garbage token, or a tampered one.
    for bad in ["", "v1.abc.def", &format!("{access}x")] {
        let (st, v) = s.get_auth("/v1/account/vault", bad);
        assert_eq!((st, code(&v)), (401, "unauthorized"), "{bad}");
    }
    let (st, _) = s.get("/v1/account/vault");
    assert_eq!(st, 401);
}

#[test]
fn refresh_rotation_and_reuse_revokes_session() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    let (_, v) = s.post("/v1/login", &admin.login_body());
    let r1 = v["refresh_token"].as_str().unwrap().to_string();

    let (st, t2) = s.post("/v1/token/refresh", &json!({"refresh_token": r1}));
    assert_eq!(st, 200, "{t2}");
    let r2 = t2["refresh_token"].as_str().unwrap().to_string();
    let a2 = t2["access_token"].as_str().unwrap().to_string();
    assert_ne!(r1, r2);
    assert_eq!(t2["user"]["email"], "admin@example.com");
    assert_eq!(s.get_auth("/v1/account/vault", &a2).0, 200);

    // Unknown token.
    let (st, v) = s.post("/v1/token/refresh", &json!({"refresh_token": "nope"}));
    assert_eq!((st, code(&v)), (401, "unauthorized"));

    // Reusing r1 revokes the whole session: r2 and its access token stop working.
    let (st, v) = s.post("/v1/token/refresh", &json!({"refresh_token": r1}));
    assert_eq!((st, code(&v)), (401, "unauthorized"));
    let (st, _) = s.post("/v1/token/refresh", &json!({"refresh_token": r2}));
    assert_eq!(st, 401);
    assert_eq!(s.get_auth("/v1/account/vault", &a2).0, 401);

    // Other sessions are untouched.
    let (_, other) = s.post("/v1/login", &admin.login_body());
    let (st, _) = s.post(
        "/v1/token/refresh",
        &json!({"refresh_token": other["refresh_token"]}),
    );
    assert_eq!(st, 200);
}

#[test]
fn logout_revokes() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    let (_, v) = s.post("/v1/login", &admin.login_body());
    let r = v["refresh_token"].clone();
    let (st, body) = s.post("/v1/logout", &json!({"refresh_token": r}));
    assert_eq!((st, body), (200, json!({})));
    let (st, _) = s.post("/v1/token/refresh", &json!({"refresh_token": r}));
    assert_eq!(st, 401);
    // Idempotent.
    let (st, _) = s.post("/v1/logout", &json!({"refresh_token": r}));
    assert_eq!(st, 200);
    let (st, _) = s.post("/v1/logout", &json!({"refresh_token": "unknown"}));
    assert_eq!(st, 200);
}

/// The resume cookie a response sets, as sent (`opnterm_resume=...; ...`).
fn set_resume_cookie(r: &reqwest::blocking::Response) -> Option<String> {
    r.headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .find(|c| c.starts_with("opnterm_resume="))
}

fn cookie_value(set_cookie: &str) -> String {
    let first = set_cookie.split(';').next().unwrap();
    first.trim_start_matches("opnterm_resume=").to_string()
}

fn remember(s: &Server, access: Option<&str>) -> reqwest::blocking::Response {
    remember_with(s, access, &json!({}))
}

fn remember_with(s: &Server, access: Option<&str>, body: &Value) -> reqwest::blocking::Response {
    let mut r = s
        .client
        .post(format!("{}/v1/token/remember", s.base))
        .header("OpnTerm-Api", "4")
        .json(body);
    if let Some(a) = access {
        r = r.bearer_auth(a);
    }
    r.send().unwrap()
}

/// What a resume answered: `resumed` or `nothing`.
fn status(r: reqwest::blocking::Response) -> String {
    assert_eq!(r.status(), 200);
    let v: Value = r.json().unwrap();
    v["status"].as_str().unwrap().to_string()
}

fn resume(s: &Server, cookie: Option<&str>) -> reqwest::blocking::Response {
    let mut r = s
        .client
        .post(format!("{}/v1/token/resume", s.base))
        .header("OpnTerm-Api", "4")
        .json(&json!({}));
    if let Some(c) = cookie {
        r = r.header("Cookie", format!("opnterm_resume={c}"));
    }
    r.send().unwrap()
}

#[test]
fn a_browser_session_resumes_from_its_cookie() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    let (_, v) = s.post("/v1/login", &admin.login_body());
    let access = v["access_token"].as_str().unwrap().to_string();
    let page_refresh = v["refresh_token"].as_str().unwrap().to_string();

    // Remember takes a signed-in page.
    let r = remember(&s, None);
    assert_eq!(r.status(), 401);
    assert!(set_resume_cookie(&r).is_none());
    let r = remember(&s, Some(&access));
    assert_eq!(r.status(), 200);
    let set = set_resume_cookie(&r).expect("the resume cookie");
    for part in ["HttpOnly", "SameSite=Strict", "Path=/v1/token/resume"] {
        assert!(set.contains(part), "{set}");
    }
    // Plain HTTP (the test server's public URL): not Secure. Ends with the
    // browser: no Max-Age.
    assert!(!set.contains("Secure") && !set.contains("Max-Age"), "{set}");
    let c1 = cookie_value(&set);

    // A reload: new tokens for the page, and the cookie rotated.
    let r = resume(&s, Some(&c1));
    assert_eq!(r.status(), 200);
    let c2 = cookie_value(&set_resume_cookie(&r).expect("a new cookie"));
    assert_ne!(c1, c2);
    let t: Value = r.json().unwrap();
    assert_eq!(t["status"], "resumed");
    assert_eq!(t["user"]["email"], "admin@example.com");
    let a2 = t["access_token"].as_str().unwrap();
    assert_eq!(s.get_auth("/v1/account/vault", a2).0, 200);
    let (st, _) = s.post(
        "/v1/token/refresh",
        &json!({"refresh_token": t["refresh_token"]}),
    );
    assert_eq!(st, 200);

    // The page that set the cookie keeps its own refresh token (another tab
    // resuming does not sign it out).
    let (st, t) = s.post("/v1/token/refresh", &json!({"refresh_token": page_refresh}));
    assert_eq!(st, 200, "{t}");
    let page_refresh = t["refresh_token"].as_str().unwrap().to_string();

    // The old cookie again (two tabs restored at once): refused, without
    // revoking the session or clearing the browser's newer cookie.
    let r = resume(&s, Some(&c1));
    assert!(set_resume_cookie(&r).is_none());
    assert_eq!(status(r), "nothing");
    let r = resume(&s, Some(&c2));
    assert_eq!(r.status(), 200);
    let c3 = cookie_value(&set_resume_cookie(&r).unwrap());

    // No cookie (most page loads: not an error), or one the server doesn't
    // know (cleared).
    let r = resume(&s, None);
    assert!(set_resume_cookie(&r).is_none());
    assert_eq!(status(r), "nothing");
    let r = resume(&s, Some("nope"));
    assert!(set_resume_cookie(&r).unwrap().contains("Max-Age=0"));
    assert_eq!(status(r), "nothing");

    // Only JSON: a form on another site can't post here (CSRF).
    let r = s
        .client
        .post(format!("{}/v1/token/resume", s.base))
        .header("OpnTerm-Api", "4")
        .header("Content-Type", "text/plain")
        .header("Cookie", format!("opnterm_resume={c3}"))
        .body("{}")
        .send()
        .unwrap();
    assert_ne!(r.status(), 200);

    // Signing out ends the session and clears the cookie.
    let r = s.post_raw("/v1/logout", &json!({"refresh_token": page_refresh}));
    assert_eq!(r.status(), 200);
    assert!(set_resume_cookie(&r).unwrap().contains("Max-Age=0"));
    assert_eq!(status(resume(&s, Some(&c3))), "nothing");
}

/// The `Max-Age` a resume cookie was set with, if any.
fn max_age(set_cookie: &str) -> Option<i64> {
    set_cookie
        .split(';')
        .find_map(|p| p.trim().strip_prefix("Max-Age="))
        .map(|v| v.parse().unwrap())
}

/// "Remember me" (#78): the cookie outlives the browser for the admin's
/// period, a shorter period applies to browsers already remembered, 0
/// turns it off, and once the period is over the session ends.
#[test]
fn remember_me_keeps_a_browser_signed_in_for_the_admins_period() {
    const DAY: i64 = 24 * 60 * 60;
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let admin_access = reg["access_token"].as_str().unwrap().to_string();
    let settings = |days: u32| {
        s.put_auth(
            "/v1/admin/settings",
            &admin_access,
            &json!({"registration_open": false, "require_2fa": false, "remember_days": days}),
        )
    };

    // The sign-in page learns the period from the server's info: 30 days
    // until an admin sets one.
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["remember_days"], 30);
    let (_, v) = s.get_auth("/v1/admin/settings", &admin_access);
    assert_eq!(v["remember_days"], 30);

    // Not ticked: ends with the browser, as before.
    let (_, v) = s.post("/v1/login", &admin.login_body());
    let r = remember_with(
        &s,
        Some(v["access_token"].as_str().unwrap()),
        &json!({"remember": false}),
    );
    assert_eq!(max_age(&set_resume_cookie(&r).unwrap()), None);

    // Ticked: the whole period, and again after each resume.
    let (_, v) = s.post("/v1/login", &admin.login_body());
    let r = remember_with(
        &s,
        Some(v["access_token"].as_str().unwrap()),
        &json!({"remember": true}),
    );
    let set = set_resume_cookie(&r).unwrap();
    let age = max_age(&set).expect("a cookie that outlives the browser");
    assert!((30 * DAY - 5..=30 * DAY).contains(&age), "{set}");
    let r = resume(&s, Some(&cookie_value(&set)));
    let set = set_resume_cookie(&r).unwrap();
    assert!(max_age(&set).unwrap() > 29 * DAY, "{set}");
    assert_eq!(status(r), "resumed");

    // The admin shortens the period: browsers already remembered follow.
    let (st, v) = settings(7);
    assert_eq!((st, &v["remember_days"]), (200, &json!(7)));
    assert_eq!(s.get("/v1/info").1["remember_days"], 7);
    let r = resume(&s, Some(&cookie_value(&set)));
    let set = set_resume_cookie(&r).unwrap();
    assert!(max_age(&set).unwrap() <= 7 * DAY, "{set}");

    // The period is over (remembered 8 days ago): the session ends.
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    c.execute(
        "UPDATE sessions SET remember_from = remember_from - ?1 WHERE remember_from IS NOT NULL",
        [8 * DAY],
    )
    .unwrap();
    let r = resume(&s, Some(&cookie_value(&set)));
    assert!(set_resume_cookie(&r).unwrap().contains("Max-Age=0"));
    assert_eq!(status(r), "nothing");
    let left: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE remember_from IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0, "the expired session is revoked");

    // Turned off: the page offers nothing, and a tick changes nothing.
    assert_eq!(settings(0).0, 200);
    assert_eq!(s.get("/v1/info").1["remember_days"], 0);
    let (_, v) = s.post("/v1/login", &admin.login_body());
    let r = remember_with(
        &s,
        Some(v["access_token"].as_str().unwrap()),
        &json!({"remember": true}),
    );
    assert_eq!(max_age(&set_resume_cookie(&r).unwrap()), None);

    // At most a year.
    let (st, v) = settings(366);
    assert_eq!((st, code(&v)), (400, "bad_request"));
    assert_eq!(settings(365).0, 200);
}

#[test]
fn access_token_rejected_after_logout() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a0 = reg["access_token"].as_str().unwrap().to_string();
    let (_, v) = s.post("/v1/login", &admin.login_body());
    let access = v["access_token"].as_str().unwrap().to_string();
    assert_eq!(s.get_auth("/v1/account/vault", &access).0, 200);
    s.post("/v1/logout", &json!({"refresh_token": v["refresh_token"]}));
    let (st, v) = s.get_auth("/v1/account/vault", &access);
    assert_eq!((st, code(&v)), (401, "unauthorized"));
    // The registration session is a different device and still works.
    assert_eq!(s.get_auth("/v1/account/vault", &a0).0, 200);
}

#[test]
fn restart_keeps_data() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().unwrap();
    let (_, reg) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(s.stop().code(), Some(0), "graceful exit on SIGTERM");

    let s = Server::start(dir.path(), &secret);
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["setup_needed"], false);
    let (st, _) = app_login(&s, &admin.email, PASSWORD);
    assert_eq!(st, 200);
    // Tokens from before the restart remain valid with the same secret.
    let (st, _) = s.get_auth("/v1/account/vault", reg["access_token"].as_str().unwrap());
    assert_eq!(st, 200);
    let (st, _) = s.post(
        "/v1/token/refresh",
        &json!({"refresh_token": reg["refresh_token"]}),
    );
    assert_eq!(st, 200);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(db_path(dir.path()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[cfg(unix)]
#[test]
fn data_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let (s, admin, _) = with_admin(&data);
    // Keep the server busy writing so -wal/-shm exist.
    assert_eq!(s.post("/v1/login", &admin.login_body()).0, 200);
    let mode = |name: &str| {
        std::fs::metadata(data.join(name))
            .unwrap_or_else(|e| panic!("{name}: {e}"))
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(""), 0o700, "data dir");
    for f in [
        "opnterm-server.db",
        "opnterm-server.db-wal",
        "opnterm-server.db-shm",
    ] {
        assert_eq!(mode(f), 0o600, "{f}");
    }
}

#[test]
fn newer_db_refused() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    assert_eq!(s.stop().code(), Some(0));
    {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        c.pragma_update(None, "user_version", 99).unwrap();
        c.execute("DELETE FROM setup", []).unwrap();
    }
    let before = std::fs::read(db_path(dir.path())).unwrap();
    let (st, out) = run_expect_exit(dir.path(), &secret);
    assert_eq!(st.code(), Some(1), "{out}");
    assert!(out.contains("newer"), "{out}");
    assert!(!out.contains("listening on"), "{out}");
    assert_eq!(std::fs::read(db_path(dir.path())).unwrap(), before);
}

#[test]
fn bad_config_exits() {
    let dir = tempfile::tempdir().unwrap();
    let (st, out) = run_expect_exit(dir.path(), "dG9vIHNob3J0");
    assert_eq!(st.code(), Some(1));
    assert!(out.contains("OPNTERM_SECRET_KEY"), "{out}");
}

#[test]
fn server_never_stores_auth_key() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    drop(s);
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    let hash: String = c
        .query_row("SELECT auth_hash FROM users", [], |r| r.get(0))
        .unwrap();
    assert!(
        hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
        "{hash}"
    );

    use base64::Engine;
    let needles: Vec<Vec<u8>> = vec![
        admin.auth_key.to_vec(),
        b64(&admin.auth_key).into_bytes(),
        base64::engine::general_purpose::STANDARD
            .encode(admin.auth_key)
            .into_bytes(),
    ];
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(tables.contains(&"challenges".to_string()));
    let mut cells = 0;
    for t in tables {
        let mut st = c.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
        let n = st.column_count();
        let mut rows = st.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..n {
                let bytes: Vec<u8> = match row.get_ref(i).unwrap() {
                    rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) => {
                        b.to_vec()
                    }
                    _ => continue,
                };
                cells += 1;
                for nd in &needles {
                    assert!(
                        !bytes.windows(nd.len()).any(|w| w == nd.as_slice()),
                        "auth key found in {t}"
                    );
                }
            }
        }
    }
    assert!(cells > 5);
    // The raw file too (WAL folded in on clean shutdown or not).
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let data = std::fs::read(f.unwrap().path()).unwrap();
        for nd in &needles {
            assert!(!data.windows(nd.len()).any(|w| w == nd.as_slice()));
        }
    }
}

#[test]
fn logs_never_contain_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let (_, v) = s.post("/v1/login", &admin.login_body());
    s.post(
        "/v1/token/refresh",
        &json!({"refresh_token": v["refresh_token"]}),
    );
    s.get_auth("/v1/account/vault", v["access_token"].as_str().unwrap());
    s.get("/setup/some-token-in-path");
    let out = s.output().join("\n");
    for secret in [
        b64(&admin.auth_key),
        v["refresh_token"].as_str().unwrap().to_string(),
        v["access_token"].as_str().unwrap().to_string(),
        reg["refresh_token"].as_str().unwrap().to_string(),
        "some-token-in-path".to_string(),
    ] {
        assert!(!out.contains(&secret), "secret in log: {out}");
    }
}

/// Turning off two-factor that is not on: `bad_request` with exactly this
/// message. The app matches it (crates/opnterm-sync/src/account.rs,
/// `disable_two_factor` → "Two-factor is already off"); change both
/// together.
#[test]
fn totp_disable_when_off_message() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, v) = with_admin(dir.path());
    let (st, e) = s.post_auth(
        "/v1/account/totp/disable",
        &access(&v),
        &json!({"current_auth_key": b64(&admin.auth_key), "code": "123456"}),
    );
    assert_eq!(st, 400, "{e}");
    assert_eq!(code(&e), "bad_request");
    assert_eq!(e["message"], "two-factor is not on");
}

#[test]
fn the_status_card_counts_failed_sign_ins() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    set_setting(dir.path(), "registration_open", "true");
    let b = Account::new("b@example.com");
    let (st, v) = s.post("/v1/register", &b.register_body(None, None));
    assert_eq!(st, 200, "{v}");

    // Signed in only.
    let (st, _) = s.get("/v1/status");
    assert_eq!(st, 401);

    // Two wrong passwords for the admin, one for b, one for nobody.
    for _ in 0..2 {
        assert_eq!(app_login(&s, &admin.email, "wrong password").0, 401);
    }
    assert_eq!(app_login(&s, &b.email, "wrong password").0, 401);
    assert_eq!(app_login(&s, "nobody@example.com", PASSWORD).0, 401);

    // An admin sees every account's; b only its own.
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(st, 200, "{v}");
    let (st, card) = s.get_auth("/v1/status", &access(&v));
    assert_eq!(st, 200, "{card}");
    assert_eq!(card["failed_sign_ins"], 4, "{card}");
    assert_eq!(card["failed_sign_ins_all"], true);
    assert_eq!(card["database_ok"], true);
    assert_eq!(card["server_version"], env!("CARGO_PKG_VERSION"));
    assert!(card["uptime_secs"].as_u64().is_some());

    let (st, v) = s.post("/v1/login", &b.login_body());
    assert_eq!(st, 200, "{v}");
    let (_, card) = s.get_auth("/v1/status", &access(&v));
    assert_eq!(card["failed_sign_ins"], 1, "{card}");
    assert_eq!(card["failed_sign_ins_all"], false);

    // A good sign-in doesn't clear the count (unlike the lockout counter).
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(st, 200, "{v}");
    let (_, card) = s.get_auth("/v1/status", &access(&v));
    assert_eq!(card["failed_sign_ins"], 4, "{card}");
}

#[test]
fn a_server_without_a_sessions_key_stops() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out) = run_expect_exit_with(
        dir.path(),
        &random_secret(),
        &[("OPNTERM_SESSIONS_KEY", "")],
    );
    assert!(!status.success(), "{out}");
    assert!(out.contains("openssl rand -base64 32"), "{out}");
}
