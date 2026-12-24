// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the server does for its accounts: its key and the old endpoints.
//! What it runs: `server_sessions_live.rs` and `hub_work.rs`; who may use
//! it: `open_to_everyone.rs`.
mod common;

use common::*;
use serde_json::{Value, json};
use uuid::Uuid;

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
