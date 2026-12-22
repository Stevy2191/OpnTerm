// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server sessions: the sessions key, the admin's switch and who may use
//! them. What they run: `server_sessions_live.rs` and `hub_work.rs`.
mod common;

use common::*;
use opnterm_proto::server_sessions as ss;
use serde_json::{Value, json};
use uuid::Uuid;

const KEY: [u8; 32] = [7u8; 32];

#[test]
fn the_server_always_publishes_its_sessions_key() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (_, info) = s.get("/v1/info");
    assert_eq!(unb64(&info["sessions_key"]).len(), 32, "{info}");
    let (st, v) = s.get_auth("/v1/server-sessions", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["key"], info["sessions_key"]);
    // A new server starts with them on.
    let (_, v) = s.get_auth("/v1/admin/settings", &a);
    assert_eq!(v["server_sessions"], json!({"on": true}));
    // The work the server does by itself waits for the workspaces.
    for path in [
        "/v1/server-sessions/tunnels",
        "/v1/server-sessions/schedules",
    ] {
        let (st, v) = s.get_auth(path, &a);
        assert_eq!((st, v["code"].as_str()), (403, Some("not_moved")), "{path}");
    }
}

#[test]
fn the_admin_decides_who_may_use_them() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&KEY);
    let (s, _admin, reg) = with_admin_env(dir.path(), &[("OPNTERM_SESSIONS_KEY", &key)]);
    let a = access(&reg);
    let me = reg["user"]["id"].as_str().unwrap();
    let public = ss::public_key(&KEY);
    // The key is published, in /v1/info and in the status.
    let (_, info) = s.get("/v1/info");
    assert_eq!(unb64(&info["sessions_key"]), public.to_vec());
    let status = || s.get_auth("/v1/server-sessions", &a).1;
    assert_eq!(
        status(),
        json!({"on": true, "allowed": true, "key": b64(&public)})
    );
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": true, "require_2fa": false,
                "server_sessions": {"on": false}}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["server_sessions"], json!({"on": false}));
    assert_eq!(status()["on"], json!(false));
    let (st, v) = s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": false}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(status()["allowed"], json!(false));
    let (_, users) = s.get_auth("/v1/admin/users", &a);
    assert_eq!(users["users"][0]["server_sessions"], json!(false));
}

#[test]
fn the_old_endpoints_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let host = Uuid::new_v4();
    let old = |st: u16, what: &str| assert_eq!(st, 404, "{what}");
    let none = json!({});
    old(
        s.post_auth("/v1/server-sessions/handoff", &a, &none).0,
        "hand over",
    );
    old(
        s.delete_auth(&format!("/v1/server-sessions/handoff/{host}"), &a)
            .0,
        "withdraw",
    );
    old(s.get_auth("/v1/server-sessions/stored", &a).0, "list");
    let one = format!("/v1/server-sessions/stored/{host}");
    old(s.put_auth(&one, &a, &none).0, "keep");
    old(s.delete_auth(&one, &a).0, "forget");
    old(s.put_auth(&format!("{one}/scope"), &a, &none).0, "scope");
}

/// Events of the levels that went stay readable.
#[test]
fn old_log_lines_still_read() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    for (at, level, event) in [(1, "stored", "stored"), (2, "per_session", "handoff")] {
        c.execute(
            "INSERT INTO server_sessions_log (at, user_id, email, host, level, event, address, port)
             VALUES (?1, ?2, 'a@example.com', ?3, ?4, ?5, '192.0.2.7', 22)",
            rusqlite::params![
                at,
                reg["user"]["id"].as_str().unwrap(),
                Uuid::nil().to_string(),
                level,
                event
            ],
        )
        .unwrap();
    }
    let (st, v) = s.get_auth("/v1/admin/server-sessions-log", &a);
    assert_eq!(st, 200, "{v}");
    let events: Vec<&str> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e: &Value| e["event"].as_str().unwrap())
        .collect();
    assert_eq!(events, ["handoff", "stored"]);
}

#[test]
fn the_sessions_key_must_not_be_the_secret_key() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let (st, out) = run_expect_exit_with(dir.path(), &secret, &[("OPNTERM_SESSIONS_KEY", &secret)]);
    assert!(!st.success());
    assert!(out.contains("must not be the same"), "{out}");
}

/// On a new server, accounts that join may use server sessions; with
/// "new accounts may use server sessions" off, the next one may not.
#[test]
fn new_accounts_follow_the_new_accounts_setting() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&KEY);
    let (s, _admin, reg) = with_admin_env(dir.path(), &[("OPNTERM_SESSIONS_KEY", &key)]);
    let a = access(&reg);
    let join = |email: &str, token: &str| {
        insert_invite(dir.path(), token, now() + 3600);
        let body = Account::new(email).register_body(None, Some(token));
        let (st, v) = s.post("/v1/register", &body);
        assert_eq!(st, 200, "{v}");
        let (_, st) = s.get_auth("/v1/server-sessions", &access(&v));
        st["allowed"].as_bool()
    };
    assert_eq!(join("one@example.com", "invite-one"), Some(true));
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false,
                "server_sessions_new_accounts": false}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["server_sessions_new_accounts"], json!(false));
    assert_eq!(join("two@example.com", "invite-two"), Some(false));
}
