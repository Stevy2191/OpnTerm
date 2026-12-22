// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server sessions, phase S3 (level 2): credentials the server keeps, the
//! tunnels, monitoring and scheduled snippets that use them, sealing at
//! rest, a change of sessions key, and deleting it all when level 2 is
//! turned off.
//!
//! Most tests need no host (a kept SSH credential to an address nothing
//! answers on is enough to schedule against); the ones marked
//! `needs docker` use the SSH fixtures (tests/fixtures).
mod common;

use common::*;
use opnterm_proto::server_sessions::{self as ss, KnownKey, Level, Protocol, Secret, Target};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use uuid::Uuid;
use zeroize::Zeroizing;

const KEY: [u8; 32] = [9u8; 32];
const NEW_KEY: [u8; 32] = [7u8; 32];
const PASSWORD: &str = "opnterm";
const SNIPPET: &str = "echo snippet-$((40+2)) && uname -s";

/// A server with level 1 and 2 on and the admin allowed; its access token
/// and user id. Loopback is allowed, where the test hosts are.
fn server_with(dir: &std::path::Path, env: &[(&str, &str)]) -> (Server, String, Uuid) {
    let (s, _, a, me) = server_as(dir, &random_secret(), env);
    (s, a, me)
}

fn env_with<'a>(key: &'a str, env: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut all = vec![
        ("OPNTERM_SESSIONS_KEY", key),
        ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
        ("OPNTERM_TEST_LEVEL2_TICK_SECS", "1"),
    ];
    all.extend_from_slice(env);
    all
}

/// [`server_with`] with the server's secret given; also returns the admin.
fn server_as(
    dir: &std::path::Path,
    secret: &str,
    env: &[(&str, &str)],
) -> (Server, Account, String, Uuid) {
    let key = b64(&KEY);
    let s = Server::start_with(dir, secret, &env_with(&key, env));
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().expect("setup link printed");
    let (st, reg) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(st, 200, "{reg}");
    let a = access(&reg);
    let me = Uuid::parse_str(reg["user"]["id"].as_str().unwrap()).unwrap();
    set_level2(&s, &a, true);
    let (st, v) = s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": true}),
    );
    assert_eq!(st, 200, "{v}");
    (s, admin, a, me)
}

fn server(dir: &std::path::Path) -> (Server, String, Uuid) {
    server_with(dir, &[])
}

fn set_level2(s: &Server, a: &str, on: bool) {
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        a,
        &json!({"registration_open": true, "require_2fa": false,
                "server_sessions": {"per_session": true, "stored": on}}),
    );
    assert_eq!(st, 200, "{v}");
}

fn target(protocol: Protocol, port: u16, known: Vec<KnownKey>) -> Target {
    Target {
        protocol,
        address: "127.0.0.1".into(),
        port,
        username: if protocol == Protocol::Ssh {
            "opnterm".into()
        } else {
            String::new()
        },
        secret: if protocol == Protocol::Ssh {
            Secret::Password {
                password: Zeroizing::new(PASSWORD.into()),
            }
        } else {
            Secret::None
        },
        known_hosts: known,
        jump: None,
        algorithms: vec![],
    }
}

/// Seals `target` for level `level` to `key`, as the app does.
fn bundle(key: &[u8; 32], me: Uuid, host: Uuid, level: Level, t: &Target) -> Value {
    serde_json::to_value(ss::seal(&ss::public_key(key), me, host, level, now(), t).unwrap())
        .unwrap()
}

fn keep(s: &Server, a: &str, me: Uuid, host: Uuid, t: &Target, metrics: bool) -> (u16, Value) {
    s.put_auth(
        &format!("/v1/server-sessions/stored/{host}"),
        a,
        &json!({"bundle": bundle(&KEY, me, host, Level::Stored, t), "metrics": metrics}),
    )
}

fn kept(s: &Server, a: &str) -> Vec<Value> {
    let (st, v) = s.get_auth("/v1/server-sessions/stored", a);
    assert_eq!(st, 200, "{v}");
    v["credentials"].as_array().unwrap().clone()
}

fn schedules(s: &Server, a: &str) -> Vec<Value> {
    let (st, v) = s.get_auth("/v1/server-sessions/schedules", a);
    assert_eq!(st, 200, "{v}");
    v["schedules"].as_array().unwrap().clone()
}

fn schedule(s: &Server, a: &str, host: Uuid, minutes: u32) -> (u16, Value) {
    s.post_auth(
        "/v1/server-sessions/schedules",
        a,
        &json!({"host": host, "name": "uname", "body": SNIPPET,
                "schedule": {"every": "interval", "minutes": minutes}, "enabled": true}),
    )
}

/// An SSH host kept, at an address nothing answers on.
fn kept_ssh_host(s: &Server, a: &str, me: Uuid) -> Uuid {
    let host = Uuid::new_v4();
    let (st, v) = keep(
        s,
        a,
        me,
        host,
        &target(Protocol::Ssh, closed_port(), vec![]),
        false,
    );
    assert_eq!(st, 200, "{v}");
    host
}

fn closed_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// Every file in `dir` (the database, its WAL, backups...).
fn files_contain(dir: &std::path::Path, needle: &[u8]) -> Vec<String> {
    let mut hits = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if std::fs::read(&p)
                .unwrap()
                .windows(needle.len())
                .any(|w| w == needle)
            {
                hits.push(p.display().to_string());
            }
        }
    }
    hits
}

fn count(dir: &std::path::Path, table: &str) -> i64 {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn credentials_are_kept_listed_and_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let host = Uuid::new_v4();
    let t = target(Protocol::Ssh, 2222, vec![]);
    // A level 1 bundle is not kept.
    let (st, _) = s.put_auth(
        &format!("/v1/server-sessions/stored/{host}"),
        &a,
        &json!({"bundle": bundle(&KEY, me, host, Level::PerSession, &t), "metrics": false}),
    );
    assert_eq!(st, 400);
    // Nor one sealed to another key, or for another host.
    let (st, _) = s.put_auth(
        &format!("/v1/server-sessions/stored/{host}"),
        &a,
        &json!({"bundle": bundle(&NEW_KEY, me, host, Level::Stored, &t), "metrics": false}),
    );
    assert_ne!(st, 200);
    let (st, _) = s.put_auth(
        &format!("/v1/server-sessions/stored/{}", Uuid::new_v4()),
        &a,
        &json!({"bundle": bundle(&KEY, me, host, Level::Stored, &t), "metrics": false}),
    );
    assert_eq!(st, 403);
    let (st, v) = keep(&s, &a, me, host, &t, true);
    assert_eq!(st, 200, "{v}");
    // Again (the app re-sends it at each start): still one.
    let (st, v) = keep(&s, &a, me, host, &t, true);
    assert_eq!(st, 200, "{v}");
    let list = kept(&s, &a);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["host"], host.to_string());
    assert_eq!(list[0]["address"], "127.0.0.1");
    assert_eq!(list[0]["metrics"], true);
    // The password is never on disk in the clear.
    assert!(files_contain(dir.path(), b"\"opnterm\"").is_empty());
    let (st, _) = s.delete_auth(&format!("/v1/server-sessions/stored/{host}"), &a);
    assert_eq!(st, 200);
    assert!(kept(&s, &a).is_empty());
}

#[test]
fn level_2_needs_the_switch_and_the_account() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    set_level2(&s, &a, false);
    let host = Uuid::new_v4();
    let (st, v) = keep(
        &s,
        &a,
        me,
        host,
        &target(Protocol::Ssh, 2222, vec![]),
        false,
    );
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("server_sessions_off")),
        "{v}"
    );
    set_level2(&s, &a, true);
    let (st, _) = s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": false}),
    );
    assert_eq!(st, 200);
    let (st, _) = keep(
        &s,
        &a,
        me,
        host,
        &target(Protocol::Ssh, 2222, vec![]),
        false,
    );
    assert_eq!(st, 403);
}

#[test]
fn snippets_are_sealed_at_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let host = kept_ssh_host(&s, &a, me);
    // Not more often than every 5 minutes.
    let (st, _) = schedule(&s, &a, host, 1);
    assert_eq!(st, 400);
    let (st, v) = schedule(&s, &a, host, 60);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["body"], SNIPPET);
    assert!(v["next_run"].as_i64().unwrap() > now());
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(schedules(&s, &a)[0]["body"], SNIPPET);
    // On disk only sealed.
    assert!(files_contain(dir.path(), b"snippet-$((40+2))").is_empty());
    // A Telnet host runs no snippets.
    let telnet = Uuid::new_v4();
    let (st, _) = keep(
        &s,
        &a,
        me,
        telnet,
        &target(Protocol::Telnet, 23, vec![]),
        false,
    );
    assert_eq!(st, 200);
    let (st, _) = schedule(&s, &a, telnet, 60);
    assert_eq!(st, 400);
    // Changed, then deleted.
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/schedules/{id}"),
        &a,
        &json!({"host": host, "name": "daily", "body": "uptime",
                "schedule": {"every": "daily", "hour": 3, "minute": 30, "utc_offset_minutes": 60},
                "enabled": false}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        (v["body"].as_str(), v["next_run"].as_i64()),
        (Some("uptime"), None)
    );
    let (st, _) = s.delete_auth(&format!("/v1/server-sessions/schedules/{id}"), &a);
    assert_eq!(st, 200);
    assert!(schedules(&s, &a).is_empty());
}

#[test]
fn a_failed_run_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let host = kept_ssh_host(&s, &a, me);
    let (_, v) = schedule(&s, &a, host, 60);
    let id = v["id"].as_str().unwrap().to_string();
    let (st, v) = s.post_auth(
        &format!("/v1/server-sessions/schedules/{id}/run"),
        &a,
        &json!({}),
    );
    assert_eq!(st, 200, "{v}");
    let mut runs = Value::Null;
    wait_for("the run", 30, || {
        runs = s
            .get_auth(&format!("/v1/server-sessions/schedules/{id}/runs"), &a)
            .1;
        !runs["runs"].as_array().unwrap().is_empty()
    });
    let run = &runs["runs"][0];
    assert!(run["exit"].is_null(), "{run}");
    assert!(run["error"].as_str().unwrap().contains("connect"), "{run}");
}

#[test]
fn turning_level_2_off_deletes_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let host = kept_ssh_host(&s, &a, me);
    let (st, _) = schedule(&s, &a, host, 60);
    assert_eq!(st, 200);
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/tunnels/{host}"),
        &a,
        &json!({"forwards": [{"to_host": "127.0.0.1", "to_port": 5432}]}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["tunnels"][0]["port"], 20000);
    for t in ["stored_credentials", "scheduled_snippets", "server_tunnels"] {
        assert_eq!(count(dir.path(), t), 1, "{t}");
    }
    set_level2(&s, &a, false);
    for t in [
        "stored_credentials",
        "scheduled_snippets",
        "snippet_runs",
        "server_tunnels",
        "metrics_samples",
    ] {
        assert_eq!(count(dir.path(), t), 0, "{t}");
    }
    // Taking an account's level 2 away does the same, for that account.
    set_level2(&s, &a, true);
    kept_ssh_host(&s, &a, me);
    let (st, _) = s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": false}),
    );
    assert_eq!(st, 200);
    assert_eq!(count(dir.path(), "stored_credentials"), 0);
}

#[test]
fn tunnel_ports_are_kept_and_published_by_an_admin() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server_with(
        dir.path(),
        &[
            ("OPNTERM_TUNNELS_PORTS", "21000-21002"),
            ("OPNTERM_TUNNELS_PUBLISHED_PORTS", "21100-21101"),
        ],
    );
    let host = kept_ssh_host(&s, &a, me);
    let put = |forwards: Value| {
        s.put_auth(
            &format!("/v1/server-sessions/tunnels/{host}"),
            &a,
            &json!({ "forwards": forwards }),
        )
    };
    let (st, v) = put(json!([{"to_host": "db", "to_port": 5432},
                             {"to_host": "web", "to_port": 80}]));
    assert_eq!(st, 200, "{v}");
    let port_of = |v: &Value, to: &str| {
        v["tunnels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["to_host"] == to)
            .map(|t| t["port"].as_u64().unwrap())
    };
    let web = port_of(&v, "web").unwrap();
    // The one that stays keeps its port.
    let (st, v) = put(json!([{"to_host": "web", "to_port": 80},
                             {"to_host": "cache", "to_port": 6379}]));
    assert_eq!(st, 200, "{v}");
    assert_eq!(port_of(&v, "web"), Some(web));
    assert_eq!(port_of(&v, "db"), None);
    // The range runs out.
    let (st, _) = put(
        json!([{"to_host": "a", "to_port": 1}, {"to_host": "b", "to_port": 2},
                             {"to_host": "c", "to_port": 3}, {"to_host": "d", "to_port": 4}]),
    );
    assert_eq!(st, 429);
    // Not to a shell command.
    let (st, _) = put(json!([{"to_host": "a;b", "to_port": 1}]));
    assert_eq!(st, 400);
    // An admin publishes one: it moves to the published range.
    let (st, v) = s.get_auth("/v1/admin/tunnels", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["published_ports"], json!([21100, 21101]));
    let web_id = v["tunnels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["to_host"] == "web")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (st, v) = s.put_auth(
        &format!("/v1/admin/tunnels/{web_id}/publish"),
        &a,
        &json!({"published": true}),
    );
    assert_eq!(st, 200, "{v}");
    let t = v["tunnels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == web_id.as_str())
        .unwrap()
        .clone();
    assert_eq!(
        (t["published"].as_bool(), t["port"].as_u64()),
        (Some(true), Some(21100))
    );
    assert!(t["email"].is_string());
    // The account sees it published, without emails.
    let (_, v) = s.get_auth("/v1/server-sessions/tunnels", &a);
    assert!(
        v["tunnels"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["email"].is_null())
    );
    // A host nothing answers on: the tunnels fail, with why.
    wait_for("the failure", 30, || {
        let (_, v) = s.get_auth("/v1/server-sessions/tunnels", &a);
        v["tunnels"][0]["state"] == "failed"
    });
}

#[test]
fn a_new_sessions_key_seals_again() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let (s, admin, a, me) = server_as(dir.path(), &secret, &[]);
    let host = kept_ssh_host(&s, &a, me);
    let (st, _) = schedule(&s, &a, host, 60);
    assert_eq!(st, 200);
    s.stop();
    let old = b64(&KEY);
    // The previous key needs the new one beside it.
    let (status, out) = run_expect_exit_with(
        dir.path(),
        &secret,
        &[
            ("OPNTERM_SESSIONS_KEY", ""),
            ("OPNTERM_SESSIONS_KEY_PREVIOUS", &old),
        ],
    );
    assert!(!status.success(), "{out}");
    let new = b64(&NEW_KEY);
    let s = Server::start_with(
        dir.path(),
        &secret,
        &[
            ("OPNTERM_SESSIONS_KEY", new.as_str()),
            ("OPNTERM_SESSIONS_KEY_PREVIOUS", old.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
        ],
    );
    assert!(
        s.output()
            .iter()
            .any(|l| l.contains("sealed 2 kept item(s) again")),
        "{:?}",
        s.output()
    );
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(st, 200, "{v}");
    let a = access(&v);
    assert_eq!(schedules(&s, &a)[0]["body"], SNIPPET);
    assert_eq!(kept(&s, &a).len(), 1);
}

// ----- With the SSH fixture -----

/// Keeps the fixture's credential (trusting the key it shows), returns the
/// host id.
fn kept_fixture(s: &Server, a: &str, me: Uuid, metrics: bool) -> Uuid {
    let host = Uuid::new_v4();
    // Learn its key from a level 1 start, which reports the key it saw.
    let h = {
        let b = bundle(
            &KEY,
            me,
            host,
            Level::PerSession,
            &target(Protocol::Ssh, 2222, vec![]),
        );
        let (st, v) = s.post_auth("/v1/server-sessions/handoff", a, &b);
        assert_eq!(st, 200, "{v}");
        v["handoff"].as_str().unwrap().to_string()
    };
    let (_, v) = s.post_auth(
        "/v1/server-sessions/start",
        a,
        &json!({"handoff": h, "kind": "terminal", "size": {"cols": 80, "rows": 24}}),
    );
    assert_eq!(v["status"], "host_key_unknown", "{v}");
    let key = KnownKey {
        host: v["host"].as_str().unwrap().into(),
        port: v["port"].as_u64().unwrap() as u16,
        algorithm: v["algorithm"].as_str().unwrap().into(),
        fingerprint_sha256: v["fingerprint"].as_str().unwrap().into(),
    };
    let (st, v) = keep(
        s,
        a,
        me,
        host,
        &target(Protocol::Ssh, 2222, vec![key]),
        metrics,
    );
    assert_eq!(st, 200, "{v}");
    host
}

#[test]
#[ignore = "needs docker"]
fn a_scheduled_snippet_runs_and_keeps_its_output_sealed() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let host = kept_fixture(&s, &a, me, false);
    let (_, v) = schedule(&s, &a, host, 60);
    let id = v["id"].as_str().unwrap().to_string();
    let (st, _) = s.post_auth(
        &format!("/v1/server-sessions/schedules/{id}/run"),
        &a,
        &json!({}),
    );
    assert_eq!(st, 200);
    let mut runs = Value::Null;
    wait_for("the run", 60, || {
        runs = s
            .get_auth(&format!("/v1/server-sessions/schedules/{id}/runs"), &a)
            .1;
        !runs["runs"].as_array().unwrap().is_empty()
    });
    let run = &runs["runs"][0];
    assert_eq!(run["exit"], 0, "{run}");
    let out = run["output"].as_str().unwrap();
    assert!(
        out.contains("snippet-42") && out.contains("Linux"),
        "{out:?}"
    );
    assert!(files_contain(dir.path(), b"snippet-42").is_empty());
    // The list across schedules has it too, without output (#108).
    let (st, all) = s.get_auth("/v1/server-sessions/runs", &a);
    assert_eq!(st, 200, "{all}");
    let one = &all["runs"][0];
    assert_eq!(one["schedule"], json!(id), "{all}");
    assert_eq!(one["host"], json!(host.to_string()));
    assert_eq!(one["id"], run["id"]);
    assert_eq!(one["exit"], 0);
    assert!(one.get("output").is_none(), "{one}");
}

#[test]
#[ignore = "needs docker"]
fn a_tunnel_runs_with_no_device_on() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server_with(
        dir.path(),
        &[
            ("OPNTERM_TUNNELS_PORTS", "21200-21201"),
            ("OPNTERM_TUNNELS_LOOPBACK_ONLY", "true"),
        ],
    );
    let host = kept_fixture(&s, &a, me, false);
    // To the fixture's own sshd, as it sees it.
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/tunnels/{host}"),
        &a,
        &json!({"forwards": [{"to_host": "127.0.0.1", "to_port": 2222}]}),
    );
    assert_eq!(st, 200, "{v}");
    let port = v["tunnels"][0]["port"].as_u64().unwrap() as u16;
    wait_for("the tunnel", 30, || {
        let (_, v) = s.get_auth("/v1/server-sessions/tunnels", &a);
        v["tunnels"][0]["state"] == "listening"
    });
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut banner = [0u8; 8];
    c.read_exact(&mut banner).unwrap();
    assert_eq!(&banner[..4], b"SSH-");
    let _ = c.write_all(b"SSH-2.0-test\r\n");
    // Forgetting the host stops them.
    let (st, _) = s.delete_auth(&format!("/v1/server-sessions/stored/{host}"), &a);
    assert_eq!(st, 200);
    wait_for("the port to close", 10, || {
        TcpStream::connect(("127.0.0.1", port)).is_err()
    });
}

#[test]
#[ignore = "needs docker"]
fn the_server_monitors_kept_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let host = kept_fixture(&s, &a, me, true);
    let mut v = Value::Null;
    wait_for("a sample", 30, || {
        v = s.get_auth("/v1/metrics", &a).1;
        v["hosts"]
            .as_array()
            .is_some_and(|h| h.iter().any(|h| h["latest"]["probe"].is_object()))
    });
    let h = &v["hosts"][0];
    assert_eq!(h["latest"]["host"], host.to_string());
    assert_eq!(h["latest"]["status"], "Up");
    assert_eq!(h["latest"]["source"], "Server");
    let (st, v) = s.get_auth(&format!("/v1/metrics/{host}?since=0"), &a);
    assert_eq!(st, 200, "{v}");
    assert!(!v["samples"].as_array().unwrap().is_empty());
}

/// Stores a sample of `host` with a full `/rom` and a 96 % `/data`.
fn store_disk_sample(dir: &std::path::Path, user: Uuid, host: Uuid) {
    use opnterm_metrics::probe::Disk;
    use opnterm_metrics::{HostSample, HostStatus, ProbeResult, SampleSource};
    let at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let disk = |mount: &str, used_kib: u64| Disk {
        mount: mount.into(),
        total_kib: 100,
        used_kib,
        fs_type: None,
    };
    let sample = HostSample {
        refused: false,
        host: opnterm_core::ids::HostId(host),
        at_ms,
        source: SampleSource::Server,
        status: HostStatus::Up,
        rtt_ms: Some(3),
        probe: Some(ProbeResult {
            disks: vec![disk("/rom", 100), disk("/data", 96)],
            ..Default::default()
        }),
        issue: None,
    };
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.execute(
        "INSERT INTO metrics_samples (user_id, host, at_ms, sample) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            user.to_string(),
            host.to_string(),
            at_ms,
            serde_json::to_string(&sample).unwrap()
        ],
    )
    .unwrap();
}

#[test]
fn ignored_mounts_raise_no_server_alert() {
    let dir = tempfile::tempdir().unwrap();
    // Nothing is probed (the relay rules refuse loopback): only the stored
    // sample counts.
    let (s, a, me) = server_with(dir.path(), &[("OPNTERM_RELAY_ALLOW", "10.0.0.0/8")]);
    let host = Uuid::new_v4();
    let t = target(Protocol::Ssh, 2222, vec![]);
    let put = |ignore: Option<Value>| {
        let mut body =
            json!({"bundle": bundle(&KEY, me, host, Level::Stored, &t), "metrics": true});
        if let Some(l) = ignore {
            body["ignore_mounts"] = l;
        }
        let (st, v) = s.put_auth(&format!("/v1/server-sessions/stored/{host}"), &a, &body);
        assert_eq!(st, 200, "{v}");
    };
    let mounts = |s: &Server| -> Vec<String> {
        s.get_auth("/v1/metrics", &a).1["hosts"][0]["attention"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["mount"].as_str().unwrap().to_string())
            .collect()
    };
    // An older app sends no list: both mounts alert.
    put(None);
    store_disk_sample(dir.path(), me, host);
    assert_eq!(mounts(&s), ["/rom", "/data"]);
    // With the list, only /data.
    put(Some(json!(["/rom/"])));
    assert_eq!(mounts(&s), ["/data"]);
    // An older app storing again keeps what the server has.
    put(None);
    assert_eq!(mounts(&s), ["/data"]);
    // An empty list clears it.
    put(Some(json!([])));
    assert_eq!(mounts(&s), ["/rom", "/data"]);
    // Storing a list over the limit is refused with a clear message.
    let (st, body) = s.put_auth(
        &format!("/v1/server-sessions/stored/{host}"),
        &a,
        &json!({
            "bundle": bundle(&KEY, me, host, Level::Stored, &t),
            "metrics": true,
            "ignore_mounts": vec!["/m"; 65],
        }),
    );
    assert_eq!(st, 400, "{body}");
    assert!(body.to_string().contains("more than 64 entries"), "{body}");
}

#[test]
fn the_scope_changes_without_the_credential() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server_with(dir.path(), &[("OPNTERM_RELAY_ALLOW", "10.0.0.0/8")]);
    let host = Uuid::new_v4();
    let t = target(Protocol::Ssh, 2222, vec![]);
    let (st, v) = keep(&s, &a, me, host, &t, true);
    assert_eq!(st, 200, "{v}");
    store_disk_sample(dir.path(), me, host);
    let mounts = || -> Vec<String> {
        s.get_auth("/v1/metrics", &a).1["hosts"][0]["attention"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["mount"].as_str().unwrap().to_string())
            .collect()
    };
    let scope = |body: Value| {
        s.put_auth(
            &format!("/v1/server-sessions/stored/{host}/scope"),
            &a,
            &body,
        )
    };
    assert_eq!(mounts(), ["/rom", "/data"]);
    // An ignore list alone; metrics stays on.
    assert_eq!(scope(json!({"ignore_mounts": ["/rom"]})).0, 200);
    assert_eq!(mounts(), ["/data"]);
    assert!(kept(&s, &a)[0]["metrics"].as_bool().unwrap());
    // Metrics off alone; the list stays.
    assert_eq!(scope(json!({"metrics": false})).0, 200);
    assert!(!kept(&s, &a)[0]["metrics"].as_bool().unwrap());
    // A list that is too long is refused, and the stored one stays.
    let (st, body) = scope(json!({"ignore_mounts": vec!["/m"; 65]}));
    assert_eq!(st, 400, "{body}");
    assert!(body.to_string().contains("64 entries"), "{body}");
    let (st, body) = scope(json!({"ignore_mounts": ["x".repeat(4097)]}));
    assert_eq!(st, 400, "{body}");
    assert!(body.to_string().contains("4096 bytes"), "{body}");
    assert_eq!(scope(json!({"ignore_mounts": vec!["/m"; 64]})).0, 200);
    assert_eq!(scope(json!({"ignore_mounts": ["/rom"]})).0, 200);
    // Nothing kept for another host: nothing to change, and no error (clients
    // send it on every host save).
    let other = Uuid::new_v4();
    let (st, _) = s.put_auth(
        &format!("/v1/server-sessions/stored/{other}/scope"),
        &a,
        &json!({"metrics": false}),
    );
    assert_eq!(st, 200);
    assert_eq!(kept(&s, &a).len(), 1);
}

fn store_container_sample(dir: &std::path::Path, user: Uuid, host: Uuid) {
    use opnterm_metrics::probe::{Container, ContainerState, DockerState};
    use opnterm_metrics::{HostSample, HostStatus, ProbeResult, SampleSource};
    let at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let sample = HostSample {
        refused: false,
        host: opnterm_core::ids::HostId(host),
        at_ms,
        source: SampleSource::Server,
        status: HostStatus::Up,
        rtt_ms: Some(3),
        probe: Some(ProbeResult {
            docker: DockerState::Containers(vec![Container {
                name: "db".into(),
                state: ContainerState::Unhealthy,
            }]),
            ..Default::default()
        }),
        issue: None,
    };
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.execute(
        "INSERT INTO metrics_samples (user_id, host, at_ms, sample) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            user.to_string(),
            host.to_string(),
            at_ms,
            serde_json::to_string(&sample).unwrap()
        ],
    )
    .unwrap();
}

#[test]
fn scope_request_old_body_ok() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server_with(dir.path(), &[("OPNTERM_RELAY_ALLOW", "10.0.0.0/8")]);
    let host = Uuid::new_v4();
    let (st, v) = keep(&s, &a, me, host, &target(Protocol::Ssh, 2222, vec![]), true);
    assert_eq!(st, 200, "{v}");
    store_container_sample(dir.path(), me, host);
    let kinds = || -> Vec<String> {
        s.get_auth("/v1/metrics", &a).1["hosts"][0]["attention"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["kind"].as_str().unwrap().to_string())
            .collect()
    };
    let scope = |body: Value| {
        s.put_auth(
            &format!("/v1/server-sessions/stored/{host}/scope"),
            &a,
            &body,
        )
        .0
    };
    assert_eq!(kinds(), ["container"]);
    // A body from before the Monitoring settings (and an empty one): fine,
    // and nothing it leaves out changes.
    assert_eq!(scope(json!({"metrics": true, "ignore_mounts": []})), 200);
    assert_eq!(scope(json!({})), 200);
    assert_eq!(kinds(), ["container"]);
    // Container alerts off: the server no longer reports them.
    assert_eq!(scope(json!({"containers": false})), 200);
    assert!(kinds().is_empty());
    // Other new fields alone leave it off; an old body still leaves it.
    assert_eq!(
        scope(json!({
            "main_mount": "/data",
            "watch_paths": ["/srv", "relative", "/ok"],
            "status_check_secs": 300
        })),
        200
    );
    assert_eq!(scope(json!({"metrics": true})), 200);
    assert!(kinds().is_empty());
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    let row: (Option<bool>, Option<String>, Option<String>, Option<u32>) = c
        .query_row(
            "SELECT containers, main_mount, watch_paths, status_secs FROM stored_credentials",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    // Relative paths are dropped; the interval is kept.
    assert_eq!(
        row,
        (
            Some(false),
            Some("/data".into()),
            Some(r#"["/srv","/ok"]"#.into()),
            Some(300)
        )
    );
    // Back on, and the interval clamps to what the server runs; 0 is off.
    assert_eq!(
        scope(json!({"containers": true, "status_check_secs": 5})),
        200
    );
    assert_eq!(kinds(), ["container"]);
    let secs = |c: &rusqlite::Connection| -> Option<u32> {
        c.query_row("SELECT status_secs FROM stored_credentials", [], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!(secs(&c), Some(30));
    assert_eq!(scope(json!({"status_check_secs": 0})), 200);
    assert_eq!(secs(&c), Some(0));
}

#[test]
fn the_metrics_say_why_a_host_is_not_checked() {
    let dir = tempfile::tempdir().unwrap();
    // The relay rules do not allow loopback, where the host is.
    let (s, a, me) = server_with(dir.path(), &[("OPNTERM_RELAY_ALLOW", "10.0.0.0/8")]);
    let host = Uuid::new_v4();
    let (st, v) = keep(&s, &a, me, host, &target(Protocol::Ssh, 2222, vec![]), true);
    assert_eq!(st, 200, "{v}");
    let mut v = Value::Null;
    wait_for("the refusal", 30, || {
        v = s.get_auth("/v1/metrics", &a).1;
        v["waiting"][0]["refused"].is_string()
    });
    assert_eq!(v["hosts"], json!([]), "{v}");
    assert_eq!(v["waiting"][0]["host"], host.to_string());
    assert!(v.get("not_checking").is_none(), "{v}");
    assert!(v.get("monitoring_off").is_none(), "{v}");
    // Monitoring turned off by an admin (#83): said apart, and in the
    // server's info; the other settings stay as they were.
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": true, "require_2fa": false, "monitoring": false}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["monitoring"], false, "{v}");
    assert_eq!(v["server_sessions"]["stored"], true, "{v}");
    let v = s.get_auth("/v1/metrics", &a).1;
    assert_eq!(v["monitoring_off"], true, "{v}");
    assert!(v.get("not_checking").is_none(), "{v}");
    assert_eq!(s.get("/v1/info").1["monitoring"], false);
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": true, "require_2fa": false, "monitoring": true}),
    );
    assert_eq!(st, 200, "{v}");
    assert!(
        s.get_auth("/v1/metrics", &a)
            .1
            .get("monitoring_off")
            .is_none()
    );
    // With the account not allowed, the server says so.
    let (st, v) = s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": false}),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.get_auth("/v1/metrics", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["not_checking"], "not_allowed", "{v}");
    // And with level 2 off for the server.
    set_level2(&s, &a, false);
    let v = s.get_auth("/v1/metrics", &a).1;
    assert_eq!(v["not_checking"], "kept_off", "{v}");
}
