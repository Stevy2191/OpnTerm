// SPDX-License-Identifier: AGPL-3.0-or-later
//! Every account may use everything the server does, whatever an older
//! version had switched off, and each account sees only its own things,
//! admins included.
mod common;

use common::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const ALLOW_HERE: (&str, &str) = ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32");

fn member(s: &Server, dir: &std::path::Path, email: &str) -> Value {
    let token = format!("invite-{email}");
    insert_invite(dir, &token, now() + 3600);
    let (st, v) = s.post(
        "/v1/register",
        &Account::new(email).register_body(None, Some(&token)),
    );
    assert_eq!(st, 200, "{v}");
    v
}

/// What an older version's admin could switch off or not allow.
fn as_an_older_version_left_it(dir: &std::path::Path) {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    for k in [
        "web_client",
        "server_sessions_per_session",
        "server_sessions_new_accounts",
        "monitoring",
        "discovery_enabled",
        "discovery_scheduled_scans",
    ] {
        c.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, 'false')",
            [k],
        )
        .unwrap();
    }
    c.execute("UPDATE users SET server_sessions = 0, discovery = 0", [])
        .unwrap();
}

#[test]
fn every_account_may_use_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE]);
    let m = member(&s, dir.path(), "member@example.com");
    as_an_older_version_left_it(dir.path());
    for t in [access(&reg), access(&m)] {
        let (st, v) = s.get_auth("/v1/server-sessions", &t);
        assert_eq!(
            (st, &v["on"], &v["allowed"]),
            (200, &json!(true), &json!(true)),
            "{v}"
        );
        // Refused for its workspaces only (not handed over yet), never
        // because someone has to allow it.
        let (_, v) = s.get_auth("/v1/server-sessions/tunnels", &t);
        assert_eq!(v["code"], "not_moved", "{v}");
        let (st, v) = s.get_auth("/v1/discovery", &t);
        assert_eq!((st, &v["allowed"]), (200, &json!(true)), "{v}");
        let (st, v) = s.post_auth(
            "/v1/discovery/schedules",
            &t,
            &json!({"targets": "127.0.0.1", "ports": "22", "every_minutes": 60,
                    "enabled": false}),
        );
        assert_eq!(st, 200, "{v}");
    }
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["monitoring"], true, "{info}");
}

/// An app of an older version still shows the switches: they read as on,
/// and turning one off changes nothing.
#[test]
fn an_older_apps_switches_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false,
                "server_sessions": {"on": false}, "server_sessions_new_accounts": false,
                "monitoring": false,
                "discovery": {"enabled": false, "shared_inventory": true,
                              "scheduled_scans": false}}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["server_sessions"], json!({"on": true}));
    assert_eq!(v["server_sessions_new_accounts"], true);
    assert_eq!(v["monitoring"], true);
    assert_eq!(
        v["discovery"],
        json!({"enabled": true, "shared_inventory": false, "scheduled_scans": true})
    );
    let me = reg["user"]["id"].as_str().unwrap();
    for what in ["server-sessions", "discovery"] {
        let (st, _) = s.put_auth(
            &format!("/v1/admin/users/{me}/{what}"),
            &a,
            &json!({"allowed": false}),
        );
        assert_eq!(st, 404, "{what}");
    }
    let (_, v) = s.get_auth("/v1/admin/users", &a);
    assert_eq!(v["users"][0]["server_sessions"], true, "{v}");
    assert_eq!(v["users"][0]["discovery"], true, "{v}");
}

/// A member's networks, scans, schedules and connections are theirs: an
/// admin sees none of them.
#[test]
fn an_admin_sees_only_their_own_things() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE]);
    let a = access(&reg);
    let v = member(&s, dir.path(), "member@example.com");
    let (m, mid) = (access(&v), v["user"]["id"].as_str().unwrap().to_string());

    let (st, v) = s.post_auth(
        "/v1/discovery/scans",
        &m,
        &json!({"targets": "127.0.0.1", "ports": "22"}),
    );
    assert_eq!(st, 200, "{v}");
    let scan = v["id"].as_str().unwrap().to_string();
    let until = Instant::now() + Duration::from_secs(120);
    loop {
        let (st, v) = s.get_auth(&format!("/v1/discovery/scans/{scan}"), &m);
        assert_eq!(st, 200, "{v}");
        if v["info"]["state"] != "running" {
            break;
        }
        assert!(Instant::now() < until, "the scan did not finish: {v}");
        std::thread::sleep(Duration::from_millis(300));
    }
    let (st, v) = s.post_auth(
        "/v1/discovery/schedules",
        &m,
        &json!({"targets": "127.0.0.1", "ports": "22", "every_minutes": 60, "enabled": false}),
    );
    assert_eq!(st, 200, "{v}");
    // Nothing listens there: it is kept with why it did not answer.
    let (st, v) = s.post_auth(
        "/v1/discovery/switches",
        &m,
        &json!({"name": "core", "address": "127.0.0.1", "port": 9, "version": "v2c",
                "community": "lab-ro"}),
    );
    assert_eq!(st, 200, "{v}");
    let switch = format!("/v1/discovery/switches/{}", v["id"].as_str().unwrap());
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c.execute(
        "INSERT OR REPLACE INTO settings (key, value)
         VALUES ('discovery_shared_inventory', 'true')",
        [],
    )
    .unwrap();
    c.execute(
        "INSERT INTO server_sessions_log (at, user_id, email, host, level, event, address, port)
         VALUES (1, ?1, 'member@example.com', '00000000-0000-0000-0000-000000000000', 'hub',
                 'started', '192.0.2.7', 22)",
        [&mid],
    )
    .unwrap();
    c.execute(
        "INSERT INTO relay_log (user_id, email, client_ip, host, port, protocol, started)
         VALUES (?1, 'member@example.com', '192.0.2.9', 'secret-host', 22, 'ssh', ?2)",
        rusqlite::params![mid, now()],
    )
    .unwrap();

    let count = |path: &str, list: &str, t: &str| {
        let (st, v) = s.get_auth(path, t);
        assert_eq!(st, 200, "{path}: {v}");
        v[list].as_array().unwrap().len()
    };
    for (path, list) in [
        ("/v1/discovery/networks", "networks"),
        ("/v1/discovery/scans", "scans"),
        ("/v1/discovery/schedules", "schedules"),
        ("/v1/discovery/switches", "switches"),
    ] {
        assert_eq!(count(path, list, &m), 1, "{path}");
        assert_eq!(count(path, list, &a), 0, "{path}");
    }
    let (st, _) = s.get_auth(&format!("/v1/discovery/scans/{scan}"), &a);
    assert_eq!(st, 404);
    assert_eq!(
        s.post_auth(&format!("{switch}/poll"), &a, &json!({})).0,
        404
    );
    assert_eq!(s.delete_auth(&switch, &a).0, 404);
    assert_eq!(s.delete_auth(&switch, &m).0, 200);
    for path in [
        "/v1/admin/server-sessions-log",
        "/v1/admin/relay-log",
        "/v1/admin/discovery/log",
    ] {
        assert_eq!(count(path, "entries", &a), 0, "{path}");
    }
}
