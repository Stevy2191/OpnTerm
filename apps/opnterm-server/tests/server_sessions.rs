// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server sessions, phase S1: the sessions key, the admin's switches, who
//! may use them, and the level 1 handoff (memory only, metadata in the log).
mod common;

use common::*;
use opnterm_proto::server_sessions::{
    self as ss, KnownKey, Level, Protocol, SealedBundle, Secret, Target,
};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

const KEY: [u8; 32] = [7u8; 32];
const HANDOFF: &str = "/v1/server-sessions/handoff";

fn target() -> Target {
    Target {
        protocol: Protocol::Ssh,
        address: "10.9.8.7".into(),
        port: 2222,
        username: "ops".into(),
        secret: Secret::Password {
            password: Zeroizing::new("never-on-disk-pw".into()),
        },
        known_hosts: vec![KnownKey {
            host: "10.9.8.7".into(),
            port: 2222,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:x".into(),
        }],
        jump: None,
        algorithms: vec![],
    }
}

fn user_id(reg: &Value) -> Uuid {
    Uuid::parse_str(reg["user"]["id"].as_str().unwrap()).unwrap()
}

fn sealed(user: Uuid, host: Uuid, level: Level, created: i64) -> SealedBundle {
    ss::seal(&ss::public_key(&KEY), user, host, level, created, &target()).unwrap()
}

fn policy(s: &Server, admin: &str, per_session: bool, stored: bool) -> (u16, Value) {
    s.put_auth(
        "/v1/admin/settings",
        admin,
        &json!({"registration_open": true, "require_2fa": false,
                "server_sessions": {"per_session": per_session, "stored": stored}}),
    )
}

fn allow(s: &Server, admin: &str, user: Uuid, allowed: bool) {
    let (st, v) = s.put_auth(
        &format!("/v1/admin/users/{user}/server-sessions"),
        admin,
        &json!({"allowed": allowed}),
    );
    assert_eq!(st, 200, "{v}");
}

fn hand_off(s: &Server, access: &str, b: &SealedBundle) -> (u16, Value) {
    s.post_auth(HANDOFF, access, &serde_json::to_value(b).unwrap())
}

#[test]
fn without_a_key_server_sessions_cannot_be_turned_on() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (_, info) = s.get("/v1/info");
    assert!(info.get("sessions_key").is_none(), "{info}");
    let (st, v) = s.get_auth("/v1/server-sessions", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        v,
        json!({"per_session": false, "stored": false, "allowed": false})
    );
    let (st, v) = policy(&s, &a, true, false);
    assert_eq!(st, 400, "{v}");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("OPNTERM_SESSIONS_KEY"),
        "{v}"
    );
    let (_, v) = s.get_auth("/v1/admin/settings", &a);
    assert_eq!(
        v["server_sessions"],
        json!({"per_session": false, "stored": false})
    );
    // What the apps and the web page poll answers with empty lists, not
    // errors.
    for path in [
        "/v1/server-sessions/stored",
        "/v1/server-sessions/tunnels",
        "/v1/server-sessions/schedules",
    ] {
        let (st, v) = s.get_auth(path, &a);
        assert_eq!(st, 200, "{path}: {v}");
    }
    let (_, v) = s.get_auth("/v1/server-sessions/schedules", &a);
    assert_eq!(v, json!({"schedules": []}));
}

#[test]
fn level_1_handoff_is_checked_kept_in_memory_and_logged() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&KEY);
    let (s, _admin, reg) = with_admin_env(dir.path(), &[("OPNTERM_SESSIONS_KEY", &key)]);
    let a = access(&reg);
    let me = user_id(&reg);
    let public = ss::public_key(&KEY);

    // The key is published, in /v1/info and in the status.
    let (_, info) = s.get("/v1/info");
    assert_eq!(unb64(&info["sessions_key"]), public.to_vec());
    let (_, st) = s.get_auth("/v1/server-sessions", &a);
    assert_eq!(unb64(&st["key"]), public.to_vec());
    // A new server with a sessions key starts with both levels on, and its
    // accounts allowed.
    assert_eq!(
        (
            st["per_session"].as_bool(),
            st["stored"].as_bool(),
            st["allowed"].as_bool()
        ),
        (Some(true), Some(true), Some(true))
    );
    let (_, v) = s.get_auth("/v1/admin/settings", &a);
    assert_eq!(v["server_sessions_new_accounts"], json!(true));
    let (code, _) = policy(&s, &a, false, false);
    assert_eq!(code, 200);
    allow(&s, &a, me, false);

    // Off: refused, and the refusal is logged.
    let host = Uuid::new_v4();
    let (code, v) = hand_off(&s, &a, &sealed(me, host, Level::PerSession, now()));
    assert_eq!(
        (code, v["code"].as_str()),
        (403, Some("server_sessions_off")),
        "{v}"
    );
    // Level 2 needs level 1.
    let (code, _) = policy(&s, &a, false, true);
    assert_eq!(code, 400);
    // Level 1 on, but this account not allowed yet.
    let (code, v) = policy(&s, &a, true, false);
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        v["server_sessions"],
        json!({"per_session": true, "stored": false})
    );
    let (code, _) = hand_off(&s, &a, &sealed(me, host, Level::PerSession, now()));
    assert_eq!(code, 403);
    allow(&s, &a, me, true);
    let (_, users) = s.get_auth("/v1/admin/users", &a);
    assert_eq!(users["users"][0]["server_sessions"], json!(true));

    // Accepted.
    let (code, v) = hand_off(&s, &a, &sealed(me, host, Level::PerSession, now()));
    assert_eq!(code, 200, "{v}");
    let id = v["handoff"].as_str().unwrap().to_string();
    let expires = v["expires_at"].as_i64().unwrap();
    assert!(expires > now() && expires <= now() + ss::HANDOFF_TTL_SECS + 1);

    // Refused: for another account, sealed to another key, changed, too old,
    // and level 2 (not kept by this version).
    let (code, _) = hand_off(
        &s,
        &a,
        &sealed(Uuid::new_v4(), host, Level::PerSession, now()),
    );
    assert_eq!(code, 403);
    let other = ss::seal(
        &ss::public_key(&[9u8; 32]),
        me,
        host,
        Level::PerSession,
        now(),
        &target(),
    )
    .unwrap();
    let (code, v) = hand_off(&s, &a, &other);
    assert_eq!(
        (code, v["code"].as_str()),
        (409, Some("sessions_key_changed")),
        "{v}"
    );
    let mut changed = sealed(me, host, Level::PerSession, now());
    changed.host = Uuid::new_v4();
    let (code, _) = hand_off(&s, &a, &changed);
    assert_eq!(code, 400);
    let (code, v) = hand_off(&s, &a, &sealed(me, host, Level::PerSession, now() - 3600));
    assert_eq!(code, 400, "{v}");
    let (code, _) = hand_off(&s, &a, &sealed(me, host, Level::Stored, now()));
    assert_eq!(code, 403, "level 2 is off");

    // Withdrawn by its owner only once.
    let (code, _) = s.delete_auth(&format!("{HANDOFF}/{}", Uuid::new_v4()), &a);
    assert_eq!(code, 404);
    let (code, v) = s.delete_auth(&format!("{HANDOFF}/{id}"), &a);
    assert_eq!(code, 200, "{v}");
    let (code, _) = s.delete_auth(&format!("{HANDOFF}/{id}"), &a);
    assert_eq!(code, 404);

    // Taking server sessions away, or turning the level off, forgets the
    // account's handoffs at once.
    let (_, v) = hand_off(&s, &a, &sealed(me, host, Level::PerSession, now()));
    let id2 = v["handoff"].as_str().unwrap().to_string();
    allow(&s, &a, me, false);
    let (code, _) = s.delete_auth(&format!("{HANDOFF}/{id2}"), &a);
    assert_eq!(code, 404);
    allow(&s, &a, me, true);
    let (_, v) = hand_off(&s, &a, &sealed(me, host, Level::PerSession, now()));
    let id3 = v["handoff"].as_str().unwrap().to_string();
    policy(&s, &a, false, false);
    let (code, _) = s.delete_auth(&format!("{HANDOFF}/{id3}"), &a);
    assert_eq!(code, 404);

    // The log: metadata only, newest first.
    let (code, log) = s.get_auth("/v1/admin/server-sessions-log", &a);
    assert_eq!(code, 200, "{log}");
    let events: Vec<&str> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert!(
        events.contains(&"handoff") && events.contains(&"withdrawn") && events.contains(&"refused"),
        "{events:?}"
    );
    let handoff = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"] == "handoff")
        .unwrap();
    assert_eq!(handoff["address"], "10.9.8.7");
    assert_eq!(handoff["port"], 2222);
    assert_eq!(handoff["email"], "admin@example.com");
    assert_eq!(handoff["host"], host.to_string());

    // Nothing secret reached the disk.
    s.stop();
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let bytes = std::fs::read(f.unwrap().path()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("never-on-disk-pw"));
        assert!(!text.contains(&key));
    }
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
