// SPDX-License-Identifier: AGPL-3.0-or-later
//! Integration tests for two-factor sign-in, rate limits, password change and
//! the admin endpoints, against the real `opnterm-server` binary.
mod common;

use common::*;
use opnterm_vault::{VaultHeader, create_server_vault};
use serde_json::{Value, json};

fn code(v: &Value) -> &str {
    v["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code in {v}"))
}

fn db(dir: &std::path::Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c
}

/// Bearer setup + confirm; returns the authenticator and the recovery codes.
fn enable_totp(s: &Server, access: &str, key: &[u8]) -> (Authenticator, Vec<String>) {
    let (st, setup) = s.post_auth("/v1/account/totp/setup", access, &setup_body(key));
    assert_eq!(st, 200, "{setup}");
    let mut app = Authenticator::from_setup(&setup);
    let (st, v) = s.post_auth(
        "/v1/account/totp/confirm",
        access,
        &json!({"code": app.code()}),
    );
    assert_eq!(st, 200, "{v}");
    let codes = v["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect();
    (app, codes)
}

/// Bearer TOTP setup body: re-authenticates with the current auth key.
fn setup_body(key: &[u8]) -> Value {
    json!({"current_auth_key": b64(key)})
}

/// Login that must answer `totp_required`; returns the challenge.
fn totp_challenge(s: &Server, acct: &Account) -> String {
    let (st, v) = s.post("/v1/login", &acct.login_body());
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "totp_required", "{v}");
    assert!(v.get("access_token").is_none());
    v["challenge"].as_str().unwrap().to_string()
}

/// Open registration and sign up a second, non-admin user.
fn second_user(s: &Server, dir: &std::path::Path, email: &str) -> (Account, Value) {
    set_setting(dir, "registration_open", "true");
    let b = Account::new(email);
    let (st, v) = s.post("/v1/register", &b.register_body(None, None));
    assert_eq!(st, 200, "{v}");
    set_setting(dir, "registration_open", "false");
    (b, v)
}

#[test]
fn totp_setup_confirm_login_flow() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);

    // Setup needs a bearer token or a setup challenge.
    let (st, v) = s.post("/v1/account/totp/setup", &json!({}));
    assert_eq!((st, code(&v)), (401, "unauthorized"));
    let (st, v) = s.post("/v1/account/totp/setup", &json!({"challenge": "nope"}));
    assert_eq!((st, code(&v)), (401, "unauthorized"));

    let (st, setup) = s.post_auth("/v1/account/totp/setup", &a, &setup_body(&admin.auth_key));
    assert_eq!(st, 200, "{setup}");
    let b32 = setup["secret_base32"].as_str().unwrap();
    assert_eq!(b32.len(), 32, "20 bytes, base32 without padding");
    assert!(!b32.contains('='));
    let url = setup["otpauth_url"].as_str().unwrap();
    assert!(
        url.starts_with("otpauth://totp/OpnTerm:admin%40example.com?"),
        "{url}"
    );
    assert!(url.contains(&format!("secret={b32}")), "{url}");
    assert!(url.contains("issuer=OpnTerm"), "{url}");
    let mut app = Authenticator::from_setup(&setup);
    assert_eq!(app.secret.len(), 20);

    // Setup again before confirming replaces the pending secret.
    let (_, setup2) = s.post_auth("/v1/account/totp/setup", &a, &setup_body(&admin.auth_key));
    assert_ne!(setup2["secret_base32"], setup["secret_base32"]);
    let (st, v) = s.post_auth("/v1/account/totp/confirm", &a, &json!({"code": app.code()}));
    assert_eq!((st, code(&v)), (401, "totp_invalid"), "old pending secret");
    let mut app = Authenticator::from_setup(&setup2);
    // Not enabled yet: login still gives tokens.
    let (_, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(v["status"], "ok");

    let (st, v) = s.post_auth(
        "/v1/account/totp/confirm",
        &a,
        &json!({"code": wrong_code(&app)}),
    );
    assert_eq!((st, code(&v)), (401, "totp_invalid"));
    let (st, v) = s.post_auth("/v1/account/totp/confirm", &a, &json!({"code": app.code()}));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["recovery_codes"].as_array().unwrap().len(), 10);
    assert!(v["tokens"].is_null());

    // Login now needs the second factor.
    let ch = totp_challenge(&s, &admin);
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": wrong_code(&app)}),
    );
    assert_eq!((st, code(&v)), (401, "totp_invalid"));
    // A wrong code leaves the challenge usable.
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": app.code()}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "ok");
    assert_eq!(v["user"]["totp_enabled"], true);
    assert_eq!(s.get_auth("/v1/account/vault", &access(&v)).0, 200);
    // The challenge is single use.
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": "123456"}),
    );
    assert_eq!((st, code(&v)), (401, "unauthorized"));
    // TOTP already on: setup refused.
    let (st, v) = s.post_auth("/v1/account/totp/setup", &a, &setup_body(&admin.auth_key));
    assert_eq!((st, code(&v)), (400, "bad_request"));
}

#[test]
fn totp_challenge_consumed_after_five_wrong_codes() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let (mut app, _) = enable_totp(&s, &access(&reg), &admin.auth_key);
    let ch = totp_challenge(&s, &admin);
    for _ in 0..5 {
        let (st, v) = s.post(
            "/v1/login/totp",
            &json!({"challenge": ch, "code": wrong_code(&app)}),
        );
        assert_eq!((st, code(&v)), (401, "totp_invalid"));
    }
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": app.code()}),
    );
    assert_eq!((st, code(&v)), (401, "unauthorized"), "challenge used up");
}

#[test]
fn totp_code_replay_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let (mut app, _) = enable_totp(&s, &access(&reg), &admin.auth_key);
    let confirm_step = app.last_step().unwrap();

    // The code used to confirm cannot sign in.
    let ch = totp_challenge(&s, &admin);
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": app.code_at_step(confirm_step)}),
    );
    assert_eq!((st, code(&v)), (401, "totp_invalid"));

    let c = app.code();
    let (st, v) = s.post("/v1/login/totp", &json!({"challenge": ch, "code": c}));
    assert_eq!(st, 200, "{v}");
    // The same code again, on a fresh challenge.
    let ch = totp_challenge(&s, &admin);
    let (st, v) = s.post("/v1/login/totp", &json!({"challenge": ch, "code": c}));
    assert_eq!((st, code(&v)), (401, "totp_invalid"));
    let step: i64 = db(dir.path())
        .query_row("SELECT totp_last_step FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(step as u64, app.last_step().unwrap());
}

#[test]
fn recovery_code_single_use() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let (_app, codes) = enable_totp(&s, &access(&reg), &admin.auth_key);

    let ch = totp_challenge(&s, &admin);
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": codes[0]}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "ok");

    let ch = totp_challenge(&s, &admin);
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": codes[0]}),
    );
    assert_eq!((st, code(&v)), (401, "totp_invalid"), "used code");
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": "abcde-fghjk"}),
    );
    assert_eq!((st, code(&v)), (401, "totp_invalid"), "made-up code");
    // Case, spaces and a missing dash don't matter.
    let typed = codes[1].replace('-', " ").to_uppercase();
    let (st, v) = s.post("/v1/login/totp", &json!({"challenge": ch, "code": typed}));
    assert_eq!(st, 200, "{v}");

    let used: i64 = db(dir.path())
        .query_row(
            "SELECT COUNT(*) FROM recovery_codes WHERE used = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(used, 2);
}

#[test]
fn ten_recovery_codes_returned_once() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (_app, codes) = enable_totp(&s, &a, &admin.auth_key);
    assert_eq!(codes.len(), 10);
    let mut uniq = codes.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), 10);
    let alphabet = "0123456789abcdefghjkmnpqrstvwxyz";
    for c in &codes {
        let (l, r) = c.split_once('-').unwrap_or_else(|| panic!("{c}"));
        assert_eq!((l.len(), r.len()), (5, 5), "{c}");
        assert!(
            l.chars().chain(r.chars()).all(|ch| alphabet.contains(ch)),
            "{c}"
        );
    }
    // A second confirm has nothing pending: the codes are never shown again.
    let (st, v) = s.post_auth("/v1/account/totp/confirm", &a, &json!({"code": "123456"}));
    assert_eq!((st, code(&v)), (400, "bad_request"));

    // Only Argon2id hashes are stored.
    drop(s);
    let c = db(dir.path());
    let rows: Vec<Vec<u8>> = c
        .prepare("SELECT code_hash FROM recovery_codes")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 10);
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let data = std::fs::read(f.unwrap().path()).unwrap();
        for code in &codes {
            for needle in [code.clone(), code.replace('-', ""), code.to_uppercase()] {
                assert!(
                    !data.windows(needle.len()).any(|w| w == needle.as_bytes()),
                    "recovery code stored in clear"
                );
            }
        }
    }
}

#[test]
fn totp_secret_sealed_at_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    // A pending secret, then an enabled one.
    let (_, pending) = s.post_auth("/v1/account/totp/setup", &a, &setup_body(&admin.auth_key));
    let pending = Authenticator::from_setup(&pending);
    let (app, _) = enable_totp(&s, &a, &admin.auth_key);
    assert_eq!(s.stop().code(), Some(0));

    let sealed: Vec<u8> = db(dir.path())
        .query_row("SELECT totp_secret FROM users", [], |r| r.get(0))
        .unwrap();
    assert!(sealed.len() >= 24 + 20 + 16, "nonce + ciphertext + tag");
    let mut needles: Vec<Vec<u8>> = Vec::new();
    for x in [&app, &pending] {
        needles.push(x.secret.clone());
        needles.push(x.secret_base32.clone().into_bytes());
        needles.push(x.secret_base32.to_lowercase().into_bytes());
        needles.push(b64(&x.secret).into_bytes());
    }
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let data = std::fs::read(f.unwrap().path()).unwrap();
        for n in &needles {
            assert!(
                !data.windows(n.len()).any(|w| w == n.as_slice()),
                "TOTP secret found in clear"
            );
        }
    }
}

#[test]
fn require_2fa_forces_setup_before_session() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": true}),
    );
    assert_eq!(st, 200, "{v}");
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["require_2fa"], true);

    let sessions = || -> i64 {
        db(dir.path())
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };
    let before = sessions();
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "totp_setup_required", "{v}");
    assert!(v.get("access_token").is_none());
    assert_eq!(sessions(), before, "no session before 2FA is set up");
    let ch = v["challenge"].as_str().unwrap().to_string();
    // A setup challenge is not a login challenge.
    let (st, _) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": "123456"}),
    );
    assert_eq!(st, 401);

    let (st, setup) = s.post("/v1/account/totp/setup", &json!({"challenge": ch}));
    assert_eq!(st, 200, "{setup}");
    let mut app = Authenticator::from_setup(&setup);
    let (st, v) = s.post(
        "/v1/account/totp/confirm",
        &json!({"challenge": ch, "code": app.code()}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["recovery_codes"].as_array().unwrap().len(), 10);
    let tokens = &v["tokens"];
    assert_eq!(tokens["user"]["totp_enabled"], true);
    assert_eq!(s.get_auth("/v1/account/vault", &access(tokens)).0, 200);
    assert_eq!(sessions(), before + 1);
    // The setup challenge is used up.
    let (st, _) = s.post("/v1/account/totp/setup", &json!({"challenge": ch}));
    assert_eq!(st, 401);

    // A new user signing up with an invite must set up 2FA first too.
    let (_, inv) = s.post_auth("/v1/admin/invites", &a, &json!({}));
    let b = Account::new("b@example.com");
    let (st, v) = s.post(
        "/v1/register",
        &b.register_body(None, inv["token"].as_str()),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "totp_setup_required", "{v}");
    let ch = v["challenge"].as_str().unwrap().to_string();
    let (st, setup) = s.post("/v1/account/totp/setup", &json!({"challenge": ch}));
    assert_eq!(st, 200);
    let mut app_b = Authenticator::from_setup(&setup);
    let (st, v) = s.post(
        "/v1/account/totp/confirm",
        &json!({"challenge": ch, "code": app_b.code()}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["tokens"]["user"]["email"], "b@example.com");
}

#[test]
fn totp_disable_requires_key_and_code() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (mut app, codes) = enable_totp(&s, &a, &admin.auth_key);
    let good = app.code();

    let (st, v) = s.post_auth(
        "/v1/account/totp/disable",
        &a,
        &json!({"current_auth_key": b64(&[7; 32]), "code": good}),
    );
    assert_eq!((st, code(&v)), (401, "invalid_credentials"));
    let (st, v) = s.post_auth(
        "/v1/account/totp/disable",
        &a,
        &json!({"current_auth_key": b64(&admin.auth_key), "code": wrong_code(&app)}),
    );
    assert_eq!((st, code(&v)), (401, "totp_invalid"));
    let (st, _) = s.post(
        "/v1/account/totp/disable",
        &json!({"current_auth_key": b64(&admin.auth_key), "code": good}),
    );
    assert_eq!(st, 401, "needs a bearer token");
    // The code from the refused attempts was not used up.
    let (st, v) = s.post_auth(
        "/v1/account/totp/disable",
        &a,
        &json!({"current_auth_key": b64(&admin.auth_key), "code": good}),
    );
    assert_eq!((st, &v), (200, &json!({})));

    let c = db(dir.path());
    let (enabled, secret, n): (bool, Option<Vec<u8>>, i64) = c
        .query_row(
            "SELECT totp_enabled, totp_secret, (SELECT COUNT(*) FROM recovery_codes) FROM users",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((enabled, secret, n), (false, None, 0));
    let (_, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(v["status"], "ok");
    // Disabling again: nothing to disable.
    let (st, _) = s.post_auth(
        "/v1/account/totp/disable",
        &a,
        &json!({"current_auth_key": b64(&admin.auth_key), "code": codes[0]}),
    );
    assert_eq!(st, 400);

    // A recovery code also works as the second factor for disabling.
    let (_app2, codes2) = enable_totp(&s, &a, &admin.auth_key);
    let (st, v) = s.post_auth(
        "/v1/account/totp/disable",
        &a,
        &json!({"current_auth_key": b64(&admin.auth_key), "code": codes2[3]}),
    );
    assert_eq!(st, 200, "{v}");
}

#[test]
fn totp_disable_refused_when_required() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (mut app, _) = enable_totp(&s, &a, &admin.auth_key);
    let (st, _) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": true}),
    );
    assert_eq!(st, 200);
    let (st, v) = s.post_auth(
        "/v1/account/totp/disable",
        &a,
        &json!({"current_auth_key": b64(&admin.auth_key), "code": app.code()}),
    );
    assert_eq!((st, code(&v)), (403, "two_factor_required"));
    let enabled: bool = db(dir.path())
        .query_row("SELECT totp_enabled FROM users", [], |r| r.get(0))
        .unwrap();
    assert!(enabled);
}

#[test]
fn account_lockout_and_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    let wrong = login_body(&admin.email, &[9; 32]);
    for i in 0..5 {
        let (st, v) = s.post("/v1/login", &wrong);
        assert_eq!((st, code(&v)), (401, "invalid_credentials"), "attempt {i}");
    }
    // Locked: even the right key is refused, before Argon2 runs.
    let r = s.post_raw("/v1/login", &admin.login_body());
    assert_eq!(r.status().as_u16(), 429);
    let ra: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let v: Value = r.json().unwrap();
    assert_eq!(code(&v), "rate_limited");
    let secs = v["retry_after"].as_u64().unwrap();
    assert!((55..=60).contains(&secs), "{secs}");
    assert_eq!(ra, secs);

    // Unknown emails lock the same way, so a lockout reveals nothing.
    let ghost = login_body("ghost@example.com", &[9; 32]);
    for _ in 0..5 {
        assert_eq!(s.post_from("203.0.113.50", "/v1/login", &ghost).0, 401);
    }
    let (st, v) = s.post_from("203.0.113.51", "/v1/login", &ghost);
    assert_eq!((st, code(&v)), (429, "rate_limited"));

    // The lock runs out (moved into the past here): five more failures lock
    // again, now for 5 minutes.
    let expire = || {
        db(dir.path())
            .execute("UPDATE lockouts SET until = until - 4000", [])
            .unwrap();
    };
    expire();
    for _ in 0..5 {
        assert_eq!(s.post("/v1/login", &wrong).0, 401);
    }
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(st, 429);
    let secs = v["retry_after"].as_u64().unwrap();
    assert!((295..=300).contains(&secs), "{secs}");

    // After that block, a correct sign-in clears the account counter.
    expire();
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(st, 200, "{v}");
    let c = db(dir.path());
    let n: i64 = c
        .query_row(
            "SELECT (SELECT COUNT(*) FROM lockouts WHERE key = 'acct:admin@example.com')
                  + (SELECT COUNT(*) FROM login_attempts WHERE key = 'acct:admin@example.com')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
    for _ in 0..4 {
        assert_eq!(s.post("/v1/login", &wrong).0, 401);
    }
    assert_eq!(s.post("/v1/login", &admin.login_body()).0, 200);
}

#[test]
fn ip_rate_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, _) = with_admin(dir.path());
    let ip = "203.0.113.7";
    for i in 0..20 {
        let (st, v) = s.post_from(
            ip,
            "/v1/login",
            &login_body(&format!("user{i}@example.com"), &[1; 32]),
        );
        assert_eq!((st, code(&v)), (401, "invalid_credentials"), "attempt {i}");
    }
    let (st, v) = s.post_from(ip, "/v1/login", &admin.login_body());
    assert_eq!((st, code(&v)), (429, "rate_limited"));
    let secs = v["retry_after"].as_u64().unwrap();
    assert!((590..=600).contains(&secs), "{secs}");
    // Register from that address is refused too; another address is fine.
    let b = Account::new("b@example.com");
    let (st, _) = s.post_from(ip, "/v1/register", &b.register_body(None, Some("x")));
    assert_eq!(st, 429);
    let (st, v) = s.post_from("203.0.113.8", "/v1/login", &admin.login_body());
    assert_eq!(st, 200, "{v}");

    // Bad invite tokens count as failures for the address.
    let ip2 = "198.51.100.20";
    for _ in 0..20 {
        let (st, v) = s.post_from(ip2, "/v1/register", &b.register_body(None, Some("x")));
        assert_eq!((st, code(&v)), (400, "invite_invalid"));
    }
    let (st, _) = s.post_from(ip2, "/v1/register", &b.register_body(None, Some("x")));
    assert_eq!(st, 429);

    // Prelogin: 60 requests a minute per address, failed or not.
    let pre = json!({"email": "someone@example.com"});
    for i in 0..60 {
        assert_eq!(s.post_from("192.0.2.1", "/v1/prelogin", &pre).0, 200, "{i}");
    }
    let (st, v) = s.post_from("192.0.2.1", "/v1/prelogin", &pre);
    assert_eq!((st, code(&v)), (429, "rate_limited"));
    assert_eq!(s.post_from("192.0.2.2", "/v1/prelogin", &pre).0, 200);
}

#[test]
fn forwarded_for_ignored_from_untrusted_peer() {
    let dir = tempfile::tempdir().unwrap();
    // No trusted proxies: X-Forwarded-For is ignored, so rotating it doesn't
    // escape the per-address limit.
    let s = Server::start_with(
        dir.path(),
        &random_secret(),
        &[("OPNTERM_TRUSTED_PROXIES", "")],
    );
    let pre = json!({"email": "someone@example.com"});
    for i in 0..60 {
        let (st, _) = s.post_from(&format!("192.0.2.{i}"), "/v1/prelogin", &pre);
        assert_eq!(st, 200);
    }
    let (st, _) = s.post_from("192.0.2.200", "/v1/prelogin", &pre);
    assert_eq!(st, 429);
}

#[test]
fn password_change_revokes_other_sessions_and_new_key_works() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let (_, other) = s.post("/v1/login", &admin.login_body());
    let (_, this) = s.post("/v1/login", &admin.login_body());
    let a = access(&this);

    let new_pw = "a brand new master password";
    let (_vault, header, _rec, auth) = create_server_vault(new_pw, client_kdf()).unwrap();
    let body = |current: &[u8]| {
        json!({
            "current_auth_key": b64(current),
            "new_auth_key": b64(auth.as_bytes()),
            "new_salt": b64(&header.salt),
            "new_kdf": {"m_kib": header.kdf.m_kib, "t": header.kdf.t, "p": header.kdf.p},
            "new_vault_header": b64(&serde_json::to_vec(&header).unwrap()),
        })
    };
    let (st, v) = s.post_auth("/v1/account/password", &a, &body(&[3; 32]));
    assert_eq!((st, code(&v)), (401, "invalid_credentials"));
    let mut bad = body(&admin.auth_key);
    bad["new_salt"] = json!(b64(&[1; 15]));
    let (st, v) = s.post_auth("/v1/account/password", &a, &bad);
    assert_eq!((st, code(&v)), (400, "bad_request"));
    let (st, v) = s.post("/v1/account/password", &body(&admin.auth_key));
    assert_eq!(st, 401, "{v}");

    let (st, v) = s.post_auth("/v1/account/password", &a, &body(&admin.auth_key));
    assert_eq!((st, &v), (200, &json!({})));

    // Other sessions are revoked; this one keeps working.
    for t in [&other, &reg] {
        assert_eq!(s.get_auth("/v1/account/vault", &access(t)).0, 401);
        let (st, _) = s.post("/v1/token/refresh", &json!({"refresh_token": refresh(t)}));
        assert_eq!(st, 401);
    }
    let (st, vault) = s.get_auth("/v1/account/vault", &a);
    assert_eq!(st, 200);
    let got: VaultHeader = serde_json::from_slice(&unb64(&vault["vault_header"])).unwrap();
    assert_eq!(got, header);
    let (st, _) = s.post(
        "/v1/token/refresh",
        &json!({"refresh_token": refresh(&this)}),
    );
    assert_eq!(st, 200);

    // The old key no longer signs in; the new password does (via prelogin).
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!((st, code(&v)), (401, "invalid_credentials"));
    let (st, v) = app_login(&s, &admin.email, PASSWORD);
    assert_eq!(st, 401, "{v}");
    let (st, v) = app_login(&s, &admin.email, new_pw);
    assert_eq!(st, 200, "{v}");
}

#[test]
fn admin_endpoints_require_admin() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let (_b, breg) = second_user(&s, dir.path(), "b@example.com");
    let admin_id = reg["user"]["id"].as_str().unwrap().to_string();
    let disable = format!("/v1/admin/users/{admin_id}/disable");
    let settings = json!({"registration_open": true, "require_2fa": false});

    for tok in [access(&breg), String::new()] {
        let want = if tok.is_empty() {
            (401, "unauthorized")
        } else {
            (403, "forbidden")
        };
        let (st, v) = s.get_auth("/v1/admin/settings", &tok);
        assert_eq!((st, code(&v)), want);
        let (st, v) = s.put_auth("/v1/admin/settings", &tok, &settings);
        assert_eq!((st, code(&v)), want);
        let (st, v) = s.post_auth("/v1/admin/invites", &tok, &json!({}));
        assert_eq!((st, code(&v)), want);
        let (st, v) = s.get_auth("/v1/admin/users", &tok);
        assert_eq!((st, code(&v)), want);
        let (st, v) = s.post_auth(&disable, &tok, &json!({"disabled": true}));
        assert_eq!((st, code(&v)), want);
    }
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["registration_open"], false);

    let a = access(&reg);
    let (st, v) = s.get_auth("/v1/admin/settings", &a);
    assert_eq!(
        (st, &v),
        (
            200,
            &json!({"registration_open": false, "require_2fa": false,
                    "server_sessions": {"per_session": false, "stored": false},
                    "server_sessions_new_accounts": false,
                    "signin_animation": "match_skin", "update_check": false,
                    "discovery": {"enabled": true, "shared_inventory": false,
                                  "scheduled_scans": false},
                    "remember_days": 30, "monitoring": true, "device_unlock": true,
                    "account_unlock": false,
                    "session_limits": {"max_per_user": 20, "max_total": 200,
                                       "idle_hours": 8, "idle_tmux_hours": 24},
                    "history_days": 90})
        )
    );
    let (st, v) = s.put_auth("/v1/admin/settings", &a, &settings);
    let mut want = settings.clone();
    want["server_sessions"] = json!({"per_session": false, "stored": false});
    want["signin_animation"] = json!("match_skin");
    want["update_check"] = json!(false);
    want["server_sessions_new_accounts"] = json!(false);
    want["discovery"] =
        json!({"enabled": true, "shared_inventory": false, "scheduled_scans": false});
    want["remember_days"] = json!(30);
    want["monitoring"] = json!(true);
    want["device_unlock"] = json!(true);
    want["account_unlock"] = json!(false);
    want["session_limits"] =
        json!({"max_per_user": 20, "max_total": 200, "idle_hours": 8, "idle_tmux_hours": 24});
    want["history_days"] = json!(90);
    assert_eq!((st, &v), (200, &want));
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["registration_open"], true);
    let (st, _) = s.put_auth("/v1/admin/settings", &a, &json!({"registration_open": 1}));
    assert_eq!(st, 400);
}

#[test]
fn invite_flow_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (st, inv) = s.post_auth("/v1/admin/invites", &a, &json!({}));
    assert_eq!(st, 200, "{inv}");
    let token = inv["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 43);
    assert_eq!(inv["url"], format!("http://localhost/invite/{token}"));
    let exp = inv["expires_at"].as_i64().unwrap();
    assert!((exp - (now() + 7 * 86400)).abs() <= 5, "{exp}");
    // Only the hash is stored.
    let stored: Vec<u8> = db(dir.path())
        .query_row("SELECT token_hash FROM invites", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, sha256(&token));

    let b = Account::new("b@example.com");
    let (st, v) = s.post("/v1/register", &b.register_body(None, Some(&token)));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["user"]["is_admin"], false);
    let c = Account::new("c@example.com");
    let (st, v) = s.post("/v1/register", &c.register_body(None, Some(&token)));
    assert_eq!((st, code(&v)), (400, "invite_invalid"));

    let (st, users) = s.get_auth("/v1/admin/users", &a);
    assert_eq!(st, 200, "{users}");
    let list = users["users"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    for u in list {
        let mut keys: Vec<&str> = u.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "created_at",
                "disabled",
                "discovery",
                "email",
                "id",
                "is_admin",
                "moved",
                "passkeys",
                "server_sessions",
                "totp_enabled"
            ]
        );
    }
    assert_eq!(list[0]["email"], "admin@example.com");
    assert_eq!(list[0]["is_admin"], true);
    assert_eq!(list[1]["email"], "b@example.com");
    assert_eq!(list[1]["disabled"], false);
}

#[test]
fn disable_user_revokes_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (b, breg) = second_user(&s, dir.path(), "b@example.com");
    let (_, blog) = s.post("/v1/login", &b.login_body());
    let bid = breg["user"]["id"].as_str().unwrap().to_string();
    let path = format!("/v1/admin/users/{bid}/disable");

    // "Enable" on an account that is already enabled changes nothing: its
    // sessions keep working.
    let (st, v) = s.post_auth(&path, &a, &json!({"disabled": false}));
    assert_eq!((st, &v), (200, &json!({})));
    for t in [&breg, &blog] {
        assert_eq!(s.get_auth("/v1/account/vault", &access(t)).0, 200);
    }

    let (st, v) = s.post_auth(&path, &a, &json!({"disabled": true}));
    assert_eq!((st, &v), (200, &json!({})));
    // Already-issued access and refresh tokens: account_disabled.
    for t in [&breg, &blog] {
        let (st, v) = s.get_auth("/v1/account/vault", &access(t));
        assert_eq!((st, code(&v)), (403, "account_disabled"));
        let (st, v) = s.post("/v1/token/refresh", &json!({"refresh_token": refresh(t)}));
        assert_eq!((st, code(&v)), (403, "account_disabled"));
    }
    let (st, v) = s.post("/v1/login", &b.login_body());
    assert_eq!((st, code(&v)), (403, "account_disabled"));
    let (_, users) = s.get_auth("/v1/admin/users", &a);
    assert_eq!(users["users"][1]["disabled"], true);
    // The admin is unaffected.
    assert_eq!(s.get_auth("/v1/account/vault", &a).0, 200);

    // Enabling again does not bring the old sessions back.
    let (st, _) = s.post_auth(&path, &a, &json!({"disabled": false}));
    assert_eq!(st, 200);
    for t in [&breg, &blog] {
        assert_eq!(s.get_auth("/v1/account/vault", &access(t)).0, 401);
        let (st, _) = s.post("/v1/token/refresh", &json!({"refresh_token": refresh(t)}));
        assert_eq!(st, 401);
    }
    let n: i64 = db(dir.path())
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE user_id = ?1",
            [&bid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
    assert_eq!(s.post("/v1/login", &b.login_body()).0, 200);

    // Unknown or malformed ids.
    let unknown = format!("/v1/admin/users/{}/disable", uuid::Uuid::new_v4());
    let (st, v) = s.post_auth(&unknown, &a, &json!({"disabled": true}));
    assert_eq!((st, code(&v)), (404, "not_found"));
    let (st, v) = s.post_auth(
        "/v1/admin/users/not-a-uuid/disable",
        &a,
        &json!({"disabled": true}),
    );
    assert_eq!((st, code(&v)), (404, "not_found"));
}

#[test]
fn admin_cannot_disable_self() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let id = reg["user"]["id"].as_str().unwrap();
    let (st, v) = s.post_auth(
        &format!("/v1/admin/users/{id}/disable"),
        &a,
        &json!({"disabled": true}),
    );
    assert_eq!((st, code(&v)), (400, "bad_request"));
    assert_eq!(s.get_auth("/v1/account/vault", &a).0, 200);
}

#[test]
fn concurrent_setup_registers_make_one_admin() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let tok = s.setup_token.clone().unwrap();
    let bodies: Vec<Value> = (0..2)
        .map(|i| Account::new(&format!("admin{i}@example.com")).register_body(Some(&tok), None))
        .collect();
    let results: Vec<u16> = std::thread::scope(|sc| {
        let hs: Vec<_> = bodies
            .iter()
            .map(|b| sc.spawn(|| s.post("/v1/register", b).0))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(
        results.iter().filter(|&&st| st == 200).count(),
        1,
        "{results:?}"
    );
    let admins: i64 = db(dir.path())
        .query_row("SELECT COUNT(*) FROM users WHERE is_admin = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let users: i64 = db(dir.path())
        .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!((admins, users), (1, 1));
}

/// Signs an access token with the server's key, as the server would.
fn forge_access(secret: &str, sid: &str, uid: &str, exp: i64) -> String {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use hmac::{KeyInit, Mac};
    let raw = URL_SAFE_NO_PAD.decode(secret).unwrap();
    let hk = hkdf::Hkdf::<sha2::Sha256>::new(None, &raw);
    let mut key = [0u8; 32];
    hk.expand(b"opnterm access token", &mut key).unwrap();
    let payload = URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&json!({"sid": sid, "uid": uid, "exp": exp})).unwrap());
    let mut mac = <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(&key).unwrap();
    mac.update(payload.as_bytes());
    let tag = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("v1.{payload}.{tag}")
}

#[test]
fn expired_access_token_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().unwrap();
    let (_, reg) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    let uid = reg["user"]["id"].as_str().unwrap();
    let sid: String = db(dir.path())
        .query_row("SELECT id FROM sessions", [], |r| r.get(0))
        .unwrap();
    // Control: a fresh token forged the same way is accepted.
    let live = forge_access(&secret, &sid, uid, now() + 60);
    assert_eq!(s.get_auth("/v1/account/vault", &live).0, 200);
    for exp in [now() - 1, now() - 3600] {
        let t = forge_access(&secret, &sid, uid, exp);
        let (st, v) = s.get_auth("/v1/account/vault", &t);
        assert_eq!((st, code(&v)), (401, "unauthorized"));
    }
}

#[test]
fn logs_never_contain_totp_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let (mut app, codes) = enable_totp(&s, &access(&reg), &admin.auth_key);
    let ch = totp_challenge(&s, &admin);
    let c = app.code();
    s.post("/v1/login/totp", &json!({"challenge": ch, "code": c}));
    let (_, inv) = s.post_auth("/v1/admin/invites", &access(&reg), &json!({}));
    let out = s.output().join("\n");
    let mut secrets = vec![
        app.secret_base32.clone(),
        ch,
        c,
        inv["token"].as_str().unwrap().to_string(),
    ];
    secrets.extend(codes);
    for x in secrets {
        assert!(!out.contains(&x), "secret in log: {out}");
    }
}

#[test]
fn totp_setup_with_bearer_requires_current_key() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let path = "/v1/account/totp/setup";
    // A stolen access token alone can't enroll a secret.
    let (st, v) = s.post_auth(path, &a, &json!({}));
    assert_eq!((st, code(&v)), (401, "invalid_credentials"));
    let (st, v) = s.post_auth(path, &a, &setup_body(&[9; 32]));
    assert_eq!((st, code(&v)), (401, "invalid_credentials"));
    let (st, v) = s.post_auth(path, &a, &json!({"current_auth_key": b64(&[1; 5])}));
    assert_eq!((st, code(&v)), (400, "bad_request"));
    let pending: Option<Vec<u8>> = db(dir.path())
        .query_row("SELECT totp_pending FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(pending, None, "nothing written");
    // Wrong keys count toward the lockout (1 so far; a missing or malformed
    // key is refused before any attempt is recorded).
    for _ in 0..4 {
        let (st, _) = s.post_auth(path, &a, &setup_body(&[9; 32]));
        assert_eq!(st, 401);
    }
    let (st, v) = s.post_auth(path, &a, &setup_body(&admin.auth_key));
    assert_eq!((st, code(&v)), (429, "rate_limited"));
    db(dir.path())
        .execute("UPDATE lockouts SET until = 0", [])
        .unwrap();
    // The right key works.
    let (st, v) = s.post_auth(path, &a, &setup_body(&admin.auth_key));
    assert_eq!(st, 200, "{v}");
}

#[test]
fn password_change_invalidates_open_challenges() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let new_pw = "another new master password";
    let (_vault, header, _rec, auth) = create_server_vault(new_pw, client_kdf()).unwrap();
    let change = |current: &[u8], new: &[u8]| {
        json!({
            "current_auth_key": b64(current),
            "new_auth_key": b64(new),
            "new_salt": b64(&header.salt),
            "new_kdf": {"m_kib": header.kdf.m_kib, "t": header.kdf.t, "p": header.kdf.p},
            "new_vault_header": b64(&serde_json::to_vec(&header).unwrap()),
        })
    };

    // A setup challenge from the old password (require_2fa, no TOTP yet).
    set_setting(dir.path(), "require_2fa", "true");
    let (_, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(v["status"], "totp_setup_required", "{v}");
    let ch = v["challenge"].as_str().unwrap().to_string();
    let (st, setup) = s.post("/v1/account/totp/setup", &json!({"challenge": ch}));
    assert_eq!(st, 200);
    let mut app = Authenticator::from_setup(&setup);
    let (st, v) = s.post_auth(
        "/v1/account/password",
        &a,
        &change(&admin.auth_key, auth.as_bytes()),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.post(
        "/v1/account/totp/confirm",
        &json!({"challenge": ch, "code": app.code()}),
    );
    assert_eq!((st, code(&v)), (401, "unauthorized"));
    let (st, _) = s.post("/v1/account/totp/setup", &json!({"challenge": ch}));
    assert_eq!(st, 401);

    // A login challenge from before a password change.
    set_setting(dir.path(), "require_2fa", "false");
    let new_key = *auth.as_bytes();
    let (mut app, _) = enable_totp(&s, &a, &new_key);
    let (_, v) = s.post("/v1/login", &login_body(&admin.email, &new_key));
    assert_eq!(v["status"], "totp_required", "{v}");
    let ch = v["challenge"].as_str().unwrap().to_string();
    let (st, v) = s.post_auth(
        "/v1/account/password",
        &a,
        &change(&new_key, &admin.auth_key),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": ch, "code": app.code()}),
    );
    assert_eq!((st, code(&v)), (401, "unauthorized"));
}
