// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the server does by itself for an account that handed its
//! workspaces over (#131): tunnels, Dashboard checks and scheduled
//! snippets, with the workspace's own hosts and logins. The hosts are
//! small SSH servers on 127.0.0.1 ([`ssh_host`]).
mod common;

use common::*;
use opnterm_core::ids::{FolderId, WorkspaceId};
use opnterm_core::model::{
    CredentialChoice, Folder, HostSettings, Inheritable, Protocol as CoreProtocol, SortMode,
};
use opnterm_core::order::OrderKey;
use opnterm_proto::server_sessions as ss;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use uuid::Uuid;

const KEY: [u8; 32] = [9u8; 32];

/// A server with server sessions on and the admin allowed; its access token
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
    switch(&s, &a, true);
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

/// The admin's "Server sessions" switch.
fn switch(s: &Server, a: &str, on: bool) {
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        a,
        &json!({"registration_open": true, "require_2fa": false,
                "server_sessions": {"on": on}}),
    );
    assert_eq!(st, 200, "{v}");
}

fn schedules(s: &Server, a: &str) -> Vec<Value> {
    let (st, v) = s.get_auth("/v1/server-sessions/schedules", a);
    assert_eq!(st, 200, "{v}");
    v["schedules"].as_array().unwrap().clone()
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

// ----- With the workspace's own hosts -----

type Runs = Vec<Value>;

fn make_schedule(s: &Server, a: &str, host: Uuid, snippet: Uuid, minutes: u32) -> (u16, Value) {
    s.post_auth(
        "/v1/server-sessions/schedules",
        a,
        &json!({"host": host, "snippet": snippet,
                "schedule": {"every": "interval", "minutes": minutes}, "enabled": true}),
    )
}

fn runs_of(s: &Server, a: &str, id: &str) -> Runs {
    let (st, v) = s.get_auth(&format!("/v1/server-sessions/schedules/{id}/runs"), a);
    assert_eq!(st, 200, "{v}");
    v["runs"].as_array().unwrap().clone()
}

fn run_now(s: &Server, a: &str, id: &str) {
    let path = format!("/v1/server-sessions/schedules/{id}/run");
    let (st, v) = s.post_auth(&path, a, &json!({}));
    assert_eq!(st, 200, "{v}");
}

fn titles(s: &Server, a: &str) -> Vec<String> {
    let (st, v) = s.get_auth("/v1/notices?after=0", a);
    assert_eq!(st, 200, "{v}");
    let all = v["notices"].as_array().unwrap();
    all.iter()
        .map(|n| n["title"].as_str().unwrap().to_string())
        .collect()
}

fn samples(s: &Server, a: &str, host: Uuid) -> usize {
    let (st, v) = s.get_auth(&format!("/v1/metrics/{host}?since=0"), a);
    assert_eq!(st, 200, "{v}");
    v["samples"].as_array().unwrap().len()
}

fn db(dir: &std::path::Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c
}

/// Three rounds of the server's loops, and a little.
fn three_ticks() {
    std::thread::sleep(Duration::from_millis(3500));
}

/// `plain` as the server keeps it at rest under the sessions key [`KEY`].
fn sealed_at_rest(context: &str, plain: &[u8]) -> Vec<u8> {
    use chacha20poly1305::aead::{Aead, Payload};
    use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
    let mut key = [0u8; 32];
    hkdf::Hkdf::<sha2::Sha256>::new(None, &KEY)
        .expand(b"opnterm server sessions data at rest v1", &mut key)
        .unwrap();
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut nonce).unwrap();
    let aad = context.as_bytes();
    let ct = XChaCha20Poly1305::new((&key).into())
        .encrypt(
            &XNonce::try_from(&nonce[..]).unwrap(),
            Payload { msg: plain, aad },
        )
        .unwrap();
    [&nonce[..], &ct].concat()
}

fn key_fp() -> String {
    ss::fingerprint(&ss::public_key(&KEY))
}

/// A schedule as an older server left it: its commands kept in the row.
fn old_schedule(dir: &std::path::Path, user: Uuid, host: Uuid, name: &str, body: &str) -> String {
    let id = Uuid::new_v4().to_string();
    let sealed = sealed_at_rest(&format!("snippet:{id}"), body.as_bytes());
    db(dir)
        .execute(
            "INSERT INTO scheduled_snippets (id, user_id, host, name, body, key_fp, schedule,
             enabled, next_run, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, '{\"every\":\"interval\",\"minutes\":60}', 1, ?7, 1)",
            rusqlite::params![
                id,
                user.to_string(),
                host.to_string(),
                name,
                sealed,
                key_fp(),
                now() + 3600
            ],
        )
        .unwrap();
    id
}

/// A TCP server that sends back what it gets.
fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut from = c.try_clone().unwrap();
                let mut to = c;
                let _ = std::io::copy(&mut from, &mut to);
            });
        }
    });
    port
}

fn echoes(port: u16) -> bool {
    let Ok(mut c) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut back = [0u8; 5];
    c.write_all(b"hello").is_ok() && c.read_exact(&mut back).is_ok() && &back == b"hello"
}

/// Answers the Dashboard's probe with an uptime.
fn probed() -> ssh_host::SshHost {
    ssh_host::SshHost::with_replies(|_| ("@@uptime\n100.0 1.0\n@@df\n@@end\n".into(), 0))
}

/// Answers `echo x` with x.
fn echoing() -> ssh_host::SshHost {
    ssh_host::SshHost::with_replies(|c| match c.strip_prefix("echo ") {
        Some(x) => (format!("{x}\n"), 0),
        None => (String::new(), 1),
    })
}

#[test]
fn monitoring_follows_the_hosts_setting() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::new(&s, &a, me);
    let at = probed();
    m.trust(&s, &a, at.port, &at.fingerprint);
    // On in its folder, off for the workspace's other hosts.
    let folder = Folder {
        id: FolderId::new(),
        workspace: WorkspaceId(m.ws),
        parent: None,
        name: "Watched".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings {
            metrics: Inheritable::Value(true),
            ..Default::default()
        },
    };
    m.put(&s, &a, folder.id.0, &moved::env(m.ws, "folder", &folder));
    let login = moved::ops_login(m.ws);
    m.put(&s, &a, login.id.0, &moved::env(m.ws, "credential", &login));
    let mut h = moved::host(m.ws, "web", CoreProtocol::Ssh, "127.0.0.1", at.port);
    h.folder = Some(folder.id);
    h.settings.credential = CredentialChoice::Saved(login.id);
    let id = m.put_host(&s, &a, &h);
    let mut v = Value::Null;
    wait_for("a check of the host", 10, || {
        v = s.get_auth("/v1/metrics", &a).1;
        !v["hosts"].as_array().unwrap().is_empty()
    });
    let latest = &v["hosts"][0]["latest"];
    assert_eq!(latest["host"], id.to_string(), "{v}");
    assert_eq!(
        (&latest["status"], &latest["source"]),
        (&json!("Up"), &json!("Server"))
    );
    assert!(latest["probe"].is_object(), "{v}");
    // Turned off for the host itself: no more checks, and not listed.
    h.settings.metrics = Inheritable::Value(false);
    m.put_over(&s, &a, id, 1, &moved::env(m.ws, "host", &h));
    std::thread::sleep(Duration::from_millis(1500));
    let had = samples(&s, &a, id);
    three_ticks();
    assert_eq!(samples(&s, &a, id), had, "still checked");
    let (_, v) = s.get_auth("/v1/metrics", &a);
    assert_eq!(
        (&v["hosts"], v["waiting"].as_array().map_or(0, Vec::len)),
        (&json!([]), 0),
        "{v}"
    );
}

#[test]
fn turning_metrics_off_ends_the_alert() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::new(&s, &a, me);
    let mut h = moved::host(
        m.ws,
        "web",
        CoreProtocol::Telnet,
        "127.0.0.1",
        closed_port(),
    );
    let id = m.put_host(&s, &a, &h);
    wait_for("the alert", 30, || titles(&s, &a).len() == 1);
    h.settings.metrics = Inheritable::Value(false);
    m.put_over(&s, &a, id, 1, &moved::env(m.ws, "host", &h));
    wait_for("the end of it", 15, || titles(&s, &a).len() == 2);
    let told = titles(&s, &a);
    assert!(
        told.iter().any(|t| t.contains("back to normal")),
        "{told:?}"
    );
}

#[test]
fn a_host_that_moved_is_checked_at_its_new_address() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::new(&s, &a, me);
    let (one, two) = (probed(), probed());
    m.trust(&s, &a, one.port, &one.fingerprint);
    m.trust(&s, &a, two.port, &two.fingerprint);
    let login = moved::ops_login(m.ws);
    m.put(&s, &a, login.id.0, &moved::env(m.ws, "credential", &login));
    let mut h = moved::host(m.ws, "web", CoreProtocol::Ssh, "127.0.0.1", one.port);
    h.settings.credential = CredentialChoice::Saved(login.id);
    let id = m.put_host(&s, &a, &h);
    let checks = |h: &ssh_host::SshHost| h.ran.lock().unwrap().len();
    wait_for("a check of the first", 10, || checks(&one) > 0);
    // The kept connection to the old address is not used again.
    h.port = Some(two.port);
    m.put_over(&s, &a, id, 1, &moved::env(m.ws, "host", &h));
    wait_for("a check of the second", 10, || checks(&two) > 0);
    let had = checks(&one);
    three_ticks();
    assert_eq!(checks(&one), had);
}

#[test]
fn a_tunnel_survives_the_move() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server_with(dir.path(), &[("OPNTERM_TUNNELS_LOOPBACK_ONLY", "true")]);
    let m = moved::Moved::moving(&s, &a, me);
    let at = ssh_host::SshHost::start();
    m.trust(&s, &a, at.port, &at.fingerprint);
    let host = m.ssh(&s, &a, at.port);
    let (to, port) = (echo_server(), closed_port());
    // From before: the row is all there is of it.
    db(dir.path())
        .execute(
            "INSERT INTO server_tunnels (id, user_id, host, to_host, to_port, port)
             VALUES (?1, ?2, ?3, '127.0.0.1', ?4, ?5)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                me.to_string(),
                host.to_string(),
                to,
                port
            ],
        )
        .unwrap();
    m.done(&s, &a);
    wait_for("the tunnel", 15, || echoes(port));
    // Its host deleted: it stops and says why, and stays in the list.
    m.delete(&s, &a, host, 1, "host");
    let mut v = Value::Null;
    wait_for("the tunnel to stop", 15, || {
        v = s.get_auth("/v1/server-sessions/tunnels", &a).1;
        v["tunnels"][0]["state"] == "failed"
    });
    assert_eq!(v["tunnels"][0]["error"], "Its host was deleted.", "{v}");
    assert!(!echoes(port), "still listening");
}

#[test]
fn a_tunnel_goes_where_its_host_went() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server_with(
        dir.path(),
        &[
            ("OPNTERM_TUNNELS_LOOPBACK_ONLY", "true"),
            ("OPNTERM_TUNNELS_PORTS", "21300-21301"),
        ],
    );
    let m = moved::Moved::new(&s, &a, me);
    let gone = ssh_host::SshHost::start();
    let at = ssh_host::SshHost::start();
    m.trust(&s, &a, gone.port, &gone.fingerprint);
    let login = moved::ops_login(m.ws);
    m.put(&s, &a, login.id.0, &moved::env(m.ws, "credential", &login));
    let mut h = moved::host(m.ws, "web", CoreProtocol::Ssh, "127.0.0.1", gone.port);
    h.settings.credential = CredentialChoice::Saved(login.id);
    let id = m.put_host(&s, &a, &h);
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/tunnels/{id}"),
        &a,
        &json!({"forwards": [{"to_host": "127.0.0.1", "to_port": echo_server()}]}),
    );
    assert_eq!(st, 200, "{v}");
    let port = v["tunnels"][0]["port"].as_u64().unwrap() as u16;
    wait_for("the tunnel", 15, || echoes(port));
    // Moved to a host whose key nobody trusted yet: it stops.
    h.port = Some(at.port);
    m.put_over(&s, &a, id, 1, &moved::env(m.ws, "host", &h));
    wait_for("the tunnel to stop", 15, || !echoes(port));
    // Trusted: it runs again by itself.
    m.trust(&s, &a, at.port, &at.fingerprint);
    wait_for("the tunnel again", 15, || echoes(port));
}

#[test]
fn an_old_schedule_finds_its_snippet() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::moving(&s, &a, me);
    let host = m.telnet(&s, &a, closed_port());
    m.snippet(&s, &a, "Disk", "df");
    let disk = m.snippet(&s, &a, "Disk", "df -h");
    let id = old_schedule(dir.path(), me, host, "Disk", "df -h");
    m.done(&s, &a);
    let all = schedules(&s, &a);
    assert_eq!(all.len(), 1);
    assert_eq!(
        (&all[0]["id"], &all[0]["snippet"]),
        (&json!(id), &json!(disk)),
        "{all:?}"
    );
    assert_eq!(
        (&all[0]["enabled"], &all[0]["name"]),
        (&json!(true), &json!("Disk"))
    );
    assert!(all[0].get("off_reason").is_none(), "{all:?}");
    // What it was is the snippet's now, and no longer kept beside it.
    let (name, body): (String, Vec<u8>) = db(dir.path())
        .query_row("SELECT name, body FROM scheduled_snippets", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((name.as_str(), body.len()), ("", 0));
}

#[test]
fn an_old_schedule_without_its_snippet_turns_off() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::moving(&s, &a, me);
    let host = m.telnet(&s, &a, closed_port());
    m.snippet(&s, &a, "Disk", "df");
    old_schedule(dir.path(), me, host, "Disk", "df -h");
    m.done(&s, &a);
    let all = schedules(&s, &a);
    assert_eq!(all[0]["enabled"], false, "{all:?}");
    assert_eq!(
        all[0]["off_reason"],
        "Pick its snippet again to turn it on."
    );
    assert!(all[0].get("snippet").is_none(), "{all:?}");
    // What it ran is still shown, to find or make the snippet by.
    assert_eq!(
        (&all[0]["name"], &all[0]["body"]),
        (&json!("Disk"), &json!("df -h"))
    );
    // Told, not only shown in the list.
    let told =
        "Scheduled snippet \u{201c}Disk\u{201d} is off. Pick its snippet again to turn it on.";
    assert!(
        titles(&s, &a).iter().any(|t| t == told),
        "{:?}",
        titles(&s, &a)
    );
}

/// Its time passed while the account had not switched over: it waits for the
/// next one, not run at whatever hour the person unlocks.
#[test]
fn an_overdue_old_schedule_waits_for_its_next_time() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::moving(&s, &a, me);
    let host = m.telnet(&s, &a, closed_port());
    m.snippet(&s, &a, "Disk", "df -h");
    let id = old_schedule(dir.path(), me, host, "Disk", "df -h");
    db(dir.path())
        .execute(
            "UPDATE scheduled_snippets SET next_run = ?1",
            [now() - 5 * 3600],
        )
        .unwrap();
    m.done(&s, &a);
    three_ticks();
    assert_eq!(runs_of(&s, &a, &id), Runs::new());
    let all = schedules(&s, &a);
    assert_eq!(all[0]["enabled"], true, "{all:?}");
    let next = all[0]["next_run"].as_i64().unwrap();
    assert!(next > now() + 3000, "{next}");
}

/// The account moved, but the server stopped before it linked the schedule.
#[test]
fn a_schedule_left_unlinked_is_linked_not_turned_off() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::new(&s, &a, me);
    let host = m.telnet(&s, &a, closed_port());
    let disk = m.snippet(&s, &a, "Disk", "df -h");
    old_schedule(dir.path(), me, host, "Disk", "df -h");
    db(dir.path())
        .execute("UPDATE scheduled_snippets SET next_run = ?1", [now() - 60])
        .unwrap();
    three_ticks();
    let all = schedules(&s, &a);
    assert_eq!(
        (&all[0]["enabled"], &all[0]["snippet"]),
        (&json!(true), &json!(disk)),
        "{all:?}"
    );
}

#[test]
fn editing_the_snippet_changes_what_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::new(&s, &a, me);
    let at = echoing();
    m.trust(&s, &a, at.port, &at.fingerprint);
    let host = m.ssh(&s, &a, at.port);
    let mut say = moved::snippet(m.ws, "Say", "echo one-1");
    m.put(&s, &a, say.id.0, &moved::env(m.ws, "snippet", &say));
    let (st, v) = make_schedule(&s, &a, host, say.id.0, 60);
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        (&v["name"], &v["body"]),
        (&json!("Say"), &json!("echo one-1"))
    );
    assert!(v["next_run"].as_i64().unwrap() > now());
    let id = v["id"].as_str().unwrap().to_string();
    run_now(&s, &a, &id);
    wait_for("the first run", 15, || runs_of(&s, &a, &id).len() == 1);
    let run = &runs_of(&s, &a, &id)[0];
    assert_eq!(
        (&run["output"], &run["exit"]),
        (&json!("one-1\n"), &json!(0)),
        "{run}"
    );
    say.body = "echo two-2".into();
    m.put_over(&s, &a, say.id.0, 1, &moved::env(m.ws, "snippet", &say));
    std::thread::sleep(Duration::from_millis(1100)); // runs are listed by the second
    run_now(&s, &a, &id);
    wait_for("the second run", 15, || runs_of(&s, &a, &id).len() == 2);
    assert_eq!(runs_of(&s, &a, &id)[0]["output"], "two-2\n");
    // Neither the commands nor the output are readable on disk.
    for text in ["echo two-2", "two-2\n", "one-1"] {
        assert_eq!(
            files_contain(dir.path(), text.as_bytes()),
            Vec::<String>::new(),
            "{text}"
        );
    }
    // The list across schedules names the snippet, without output (#108).
    let (st, all) = s.get_auth("/v1/server-sessions/runs", &a);
    assert_eq!(st, 200, "{all}");
    assert_eq!(all["runs"].as_array().unwrap().len(), 2);
    let one = &all["runs"][0];
    assert_eq!(
        (&one["name"], &one["host"]),
        (&json!("Say"), &json!(host)),
        "{all}"
    );
    assert!(one.get("output").is_none(), "{one}");
}

#[test]
fn what_a_schedule_takes() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::new(&s, &a, me);
    let host = m.ssh(&s, &a, closed_port());
    let up = m.snippet(&s, &a, "Up", "uptime");
    // Not more often than every 5 minutes.
    assert_eq!(make_schedule(&s, &a, host, up, 1).0, 400);
    // Not on Telnet, on a host or with a snippet that is not there.
    let telnet = m.telnet(&s, &a, 23);
    assert_eq!(make_schedule(&s, &a, telnet, up, 60).0, 400);
    assert_eq!(make_schedule(&s, &a, Uuid::new_v4(), up, 60).0, 404);
    assert_eq!(make_schedule(&s, &a, host, Uuid::new_v4(), 60).0, 404);
    // Nobody is there to fill in a value.
    let asks = m.snippet(&s, &a, "Restart", "systemctl restart {service}");
    let (st, v) = make_schedule(&s, &a, host, asks, 60);
    assert_eq!(st, 400, "{v}");
    assert!(v["message"].as_str().unwrap().contains("{service}"), "{v}");
    let (st, v) = make_schedule(&s, &a, host, up, 60);
    assert_eq!(st, 200, "{v}");
    // Changed, then deleted.
    let id = v["id"].as_str().unwrap().to_string();
    let path = format!("/v1/server-sessions/schedules/{id}");
    let (st, v) = s.put_auth(
        &path,
        &a,
        &json!({"host": host, "snippet": up, "enabled": false,
                "schedule": {"every": "daily", "hour": 3, "minute": 30, "utc_offset_minutes": 60}}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        (&v["enabled"], v.get("next_run")),
        (&json!(false), None),
        "{v}"
    );
    // A run that can't connect says so.
    run_now(&s, &a, &id);
    wait_for("the failed run", 15, || !runs_of(&s, &a, &id).is_empty());
    let run = &runs_of(&s, &a, &id)[0];
    assert!(run["exit"].is_null(), "{run}");
    assert!(run["error"].as_str().unwrap().contains("connect"), "{run}");
    assert_eq!(s.delete_auth(&path, &a).0, 200);
    assert!(schedules(&s, &a).is_empty());
}

#[test]
fn a_deleted_host_turns_its_schedule_off() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::new(&s, &a, me);
    let (one, two) = (m.ssh(&s, &a, closed_port()), m.ssh(&s, &a, closed_port()));
    let up = m.snippet(&s, &a, "Up", "uptime");
    let off = m.snippet(&s, &a, "Off", "poweroff");
    for (host, snippet) in [(one, up), (two, off)] {
        assert_eq!(make_schedule(&s, &a, host, snippet, 60).0, 200);
    }
    m.delete(&s, &a, one, 1, "host");
    m.delete(&s, &a, off, 1, "snippet");
    db(dir.path())
        .execute("UPDATE scheduled_snippets SET next_run = 1", [])
        .unwrap();
    wait_for("both to turn off", 15, || {
        schedules(&s, &a).iter().all(|x| x["enabled"] == false)
    });
    let all = schedules(&s, &a);
    assert_eq!(all.len(), 2, "a schedule went away");
    assert_eq!(all[0]["off_reason"], "Its host was deleted.", "{all:?}");
    assert_eq!(all[1]["off_reason"], "Its snippet was deleted.", "{all:?}");
    assert!(
        all.iter()
            .all(|x| x.get("next_run").is_none() && x.get("last").is_none())
    );
    // One notice each.
    three_ticks();
    let told = titles(&s, &a);
    for why in ["Its host was deleted.", "Its snippet was deleted."] {
        assert_eq!(
            told.iter().filter(|t| t.contains(why)).count(),
            1,
            "{told:?}"
        );
    }
    // Pointed at a host that is there, it is on again.
    let id = all[0]["id"].as_str().unwrap();
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/schedules/{id}"),
        &a,
        &json!({"host": two, "snippet": up, "enabled": true,
                "schedule": {"every": "interval", "minutes": 60}}),
    );
    assert_eq!((st, &v["enabled"]), (200, &json!(true)), "{v}");
    assert!(v.get("off_reason").is_none(), "{v}");
}

#[test]
fn an_unknown_host_key_stops_and_notifies() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::new(&s, &a, me);
    let at = echoing();
    // Checked, tunnelled and scheduled: still one notice.
    let host = m.ssh(&s, &a, at.port);
    let say = m.snippet(&s, &a, "Say", "echo one");
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/tunnels/{host}"),
        &a,
        &json!({"forwards": [{"to_host": "127.0.0.1", "to_port": 9}]}),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = make_schedule(&s, &a, host, say, 60);
    assert_eq!(st, 200, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    run_now(&s, &a, &id);
    three_ticks();
    let about = |t: &String| t.contains("the host key is new or changed");
    let told = titles(&s, &a);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(
        told[0],
        "web: the host key is new or changed. Connect once from an app to check it."
    );
    assert_eq!(runs_of(&s, &a, &id), Runs::new());
    assert!(at.ran.lock().unwrap().is_empty(), "it signed in");
    // Trusted: everything goes on, and the next change is told again.
    let known = m.trust(&s, &a, at.port, &at.fingerprint);
    wait_for("the check", 15, || !at.ran.lock().unwrap().is_empty());
    wait_for("the end of it", 15, || {
        titles(&s, &a).iter().any(|t| t.contains("back to normal"))
    });
    m.delete(&s, &a, known, 1, "known_host");
    wait_for("the second notice", 15, || {
        titles(&s, &a).iter().filter(|t| about(t)).count() == 2
    });
}

#[test]
fn an_unmoved_account_runs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path());
    let m = moved::Moved::moving(&s, &a, me);
    let at = probed();
    m.trust(&s, &a, at.port, &at.fingerprint);
    let host = m.ssh(&s, &a, at.port);
    let id = old_schedule(dir.path(), me, host, "Disk", "df -h");
    db(dir.path())
        .execute("UPDATE scheduled_snippets SET next_run = 1", [])
        .unwrap();
    three_ticks();
    assert!(at.ran.lock().unwrap().is_empty(), "something ran");
    assert_eq!(count(dir.path(), "metrics_samples"), 0);
    assert_eq!(count(dir.path(), "snippet_runs"), 0);
    let refused = |(st, v): (u16, Value), what: &str| {
        assert_eq!(
            (st, v["code"].as_str()),
            (403, Some("not_moved")),
            "{what}: {v}"
        );
        assert_eq!(v["message"], opnterm_proto::hub::NOT_MOVED, "{what}");
    };
    for path in [
        "/v1/server-sessions/schedules".to_string(),
        format!("/v1/server-sessions/schedules/{id}/runs"),
        "/v1/server-sessions/runs".into(),
        "/v1/server-sessions/tunnels".into(),
        format!("/v1/metrics/{host}?since=0"),
    ] {
        refused(s.get_auth(&path, &a), &path);
    }
    // The Dashboard asks this every minute: a reason, not an error.
    let (st, v) = s.get_auth("/v1/metrics", &a);
    assert_eq!((st, &v["not_checking"]), (200, &json!("not_moved")), "{v}");
    assert_eq!(v["hosts"], json!([]));
    let body = json!({"host": host, "snippet": host, "enabled": true,
                      "schedule": {"every": "interval", "minutes": 60}});
    let one = format!("/v1/server-sessions/schedules/{id}");
    refused(
        s.post_auth("/v1/server-sessions/schedules", &a, &body),
        "add",
    );
    refused(s.put_auth(&one, &a, &body), "change");
    refused(s.delete_auth(&one, &a), "delete");
    refused(s.post_auth(&format!("{one}/run"), &a, &json!({})), "run");
    let tunnels = format!("/v1/server-sessions/tunnels/{host}");
    refused(
        s.put_auth(&tunnels, &a, &json!({"forwards": []})),
        "tunnels",
    );
}

/// The credentials servers kept before migration 27.
const KEPT: &str = "
    CREATE TABLE stored_credentials (
        user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, host TEXT NOT NULL,
        bundle TEXT NOT NULL, key_fp TEXT NOT NULL, protocol TEXT NOT NULL,
        address TEXT NOT NULL, port INTEGER NOT NULL, metrics INTEGER NOT NULL DEFAULT 0,
        created INTEGER NOT NULL, updated INTEGER NOT NULL, ignore_mounts TEXT,
        containers INTEGER, main_mount TEXT, watch_paths TEXT, status_secs INTEGER,
        job_alerts INTEGER, PRIMARY KEY (user_id, host));";

/// The three tables as migration 7 made them, with a kept credential to
/// hang off, and the version before they were freed from it.
const BEFORE: &str = "
    DROP TABLE metrics_samples; DROP TABLE snippet_runs; DROP TABLE scheduled_snippets;
    DROP TABLE server_tunnels;
    CREATE TABLE server_tunnels (
        id TEXT PRIMARY KEY, user_id TEXT NOT NULL, host TEXT NOT NULL,
        to_host TEXT NOT NULL, to_port INTEGER NOT NULL, port INTEGER NOT NULL UNIQUE,
        published INTEGER NOT NULL DEFAULT 0,
        FOREIGN KEY (user_id, host) REFERENCES stored_credentials(user_id, host)
            ON DELETE CASCADE);
    CREATE INDEX server_tunnels_host ON server_tunnels(user_id, host);
    CREATE TABLE scheduled_snippets (
        id TEXT PRIMARY KEY, user_id TEXT NOT NULL, host TEXT NOT NULL, name TEXT NOT NULL,
        body BLOB NOT NULL, key_fp TEXT NOT NULL, schedule TEXT NOT NULL,
        enabled INTEGER NOT NULL, next_run INTEGER, created INTEGER NOT NULL,
        FOREIGN KEY (user_id, host) REFERENCES stored_credentials(user_id, host)
            ON DELETE CASCADE);
    CREATE INDEX scheduled_snippets_due ON scheduled_snippets(enabled, next_run);
    CREATE TABLE snippet_runs (
        id TEXT PRIMARY KEY,
        schedule_id TEXT NOT NULL REFERENCES scheduled_snippets(id) ON DELETE CASCADE,
        at INTEGER NOT NULL, duration_ms INTEGER NOT NULL, exit INTEGER, error TEXT,
        output BLOB NOT NULL, key_fp TEXT NOT NULL, truncated INTEGER NOT NULL DEFAULT 0);
    CREATE INDEX snippet_runs_schedule ON snippet_runs(schedule_id, at);
    CREATE TABLE metrics_samples (
        user_id TEXT NOT NULL, host TEXT NOT NULL, at_ms INTEGER NOT NULL, sample TEXT NOT NULL,
        FOREIGN KEY (user_id, host) REFERENCES stored_credentials(user_id, host)
            ON DELETE CASCADE);
    CREATE INDEX metrics_samples_host ON metrics_samples(user_id, host, at_ms);
    PRAGMA user_version = 25;";

/// A credential as an older server kept it, for `host`.
fn keep_a_credential(dir: &std::path::Path, user: Uuid, host: Uuid) {
    let c = db(dir);
    c.execute_batch(KEPT).unwrap();
    c.execute(
        "INSERT INTO stored_credentials (user_id, host, bundle, key_fp, protocol, address,
         port, created, updated) VALUES (?1, ?2, '{}', 'x', 'ssh', '192.0.2.7', 22, 1, 1)",
        [user.to_string(), host.to_string()],
    )
    .unwrap();
}

#[test]
fn upgrading_drops_kept_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let (s, _, _, me) = server_as(dir.path(), &secret, &[]);
    s.stop();
    let host = Uuid::new_v4();
    keep_a_credential(dir.path(), me, host);
    let c = db(dir.path());
    c.execute(
        "INSERT INTO server_tunnels (id, user_id, host, to_host, to_port, port)
         VALUES ('t', ?1, ?2, 'db', 5432, 20005)",
        [me.to_string(), host.to_string()],
    )
    .unwrap();
    // Only the level that went was on: what ran keeps running.
    c.execute_batch(
        "INSERT OR REPLACE INTO settings (key, value) VALUES
             ('server_sessions_stored', 'true'), ('server_sessions_per_session', 'false');
         PRAGMA user_version = 26;",
    )
    .unwrap();
    drop(c);
    Server::start(dir.path(), &secret).stop();
    let c = db(dir.path());
    let one = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(
        one("SELECT COUNT(*) FROM sqlite_master WHERE name = 'stored_credentials'"),
        0
    );
    assert_eq!(count(dir.path(), "server_tunnels"), 1);
    assert_eq!(
        one("SELECT COUNT(*) FROM settings WHERE key = 'server_sessions_stored'"),
        0
    );
    let on: String = c
        .query_row(
            "SELECT value FROM settings WHERE key = 'server_sessions_per_session'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(on, "true");
}

#[test]
fn a_server_with_server_sessions_off_keeps_them_off() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let (s, admin, a, _) = server_as(dir.path(), &secret, &[]);
    switch(&s, &a, false);
    s.stop();
    db(dir.path())
        .execute_batch(&format!(
            "{KEPT}
             INSERT INTO settings (key, value) VALUES ('server_sessions_stored', 'false');
             PRAGMA user_version = 26;"
        ))
        .unwrap();
    let s = Server::start(dir.path(), &secret);
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(st, 200, "{v}");
    let (_, v) = s.get_auth("/v1/admin/settings", &access(&v));
    assert_eq!(v["server_sessions"], json!({"on": false}));
}

#[test]
fn the_migration_keeps_runs() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let (s, admin, a, me) = server_as(dir.path(), &secret, &[]);
    let m = moved::Moved::new(&s, &a, me);
    let host = m.telnet(&s, &a, closed_port());
    let disk = m.snippet(&s, &a, "Disk", "df -h");
    s.stop();
    keep_a_credential(dir.path(), me, host);
    db(dir.path()).execute_batch(BEFORE).unwrap();
    let id = old_schedule(dir.path(), me, host, "Disk", "df -h");
    for (n, out) in ["first out", "second out"].iter().enumerate() {
        let run = Uuid::new_v4();
        db(dir.path())
            .execute(
                "INSERT INTO snippet_runs (id, schedule_id, at, duration_ms, exit, output, key_fp)
                 VALUES (?1, ?2, ?3, 5, 0, ?4, ?5)",
                rusqlite::params![
                    run.to_string(),
                    id,
                    now() - 100 + n as i64,
                    sealed_at_rest(&format!("run:{run}"), out.as_bytes()),
                    key_fp()
                ],
            )
            .unwrap();
    }
    db(dir.path())
        .execute(
            "INSERT INTO server_tunnels (id, user_id, host, to_host, to_port, port)
             VALUES (?1, ?2, ?3, 'db', 5432, 20005)",
            [Uuid::new_v4().to_string(), me.to_string(), host.to_string()],
        )
        .unwrap();
    store_disk_sample(dir.path(), me, host);

    let key = b64(&KEY);
    let s = Server::start_with(dir.path(), &secret, &env_with(&key, &[]));
    let (st, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(st, 200, "{v}");
    let a = access(&v);
    let out: Vec<Value> = runs_of(&s, &a, &id)
        .iter()
        .map(|r| r["output"].clone())
        .collect();
    assert_eq!(out, ["second out", "first out"]);
    // The account moved before the server knew how to link: done at start.
    assert_eq!(schedules(&s, &a)[0]["snippet"], json!(disk));
    let (_, v) = s.get_auth("/v1/server-sessions/tunnels", &a);
    assert_eq!(
        (&v["tunnels"][0]["to_host"], &v["tunnels"][0]["port"]),
        (&json!("db"), &json!(20005))
    );
    assert!(samples(&s, &a, host) >= 1);
    // They still go with the account.
    let c = db(dir.path());
    c.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(count(dir.path(), "scheduled_snippets"), 1);
    c.execute("DELETE FROM users WHERE id = ?1", [me.to_string()])
        .unwrap();
    for t in [
        "scheduled_snippets",
        "snippet_runs",
        "server_tunnels",
        "metrics_samples",
    ] {
        assert_eq!(count(dir.path(), t), 0, "{t}");
    }
}

#[test]
fn turning_server_sessions_off_stops_the_work_and_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server_with(
        dir.path(),
        &[
            ("OPNTERM_TUNNELS_LOOPBACK_ONLY", "true"),
            ("OPNTERM_TUNNELS_PORTS", "21310-21311"),
        ],
    );
    let m = moved::Moved::new(&s, &a, me);
    let at = probed();
    m.trust(&s, &a, at.port, &at.fingerprint);
    let host = m.ssh(&s, &a, at.port);
    let up = m.snippet(&s, &a, "Up", "uptime");
    assert_eq!(make_schedule(&s, &a, host, up, 60).0, 200);
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/tunnels/{host}"),
        &a,
        &json!({"forwards": [{"to_host": "127.0.0.1", "to_port": echo_server()}]}),
    );
    assert_eq!(st, 200, "{v}");
    let port = v["tunnels"][0]["port"].as_u64().unwrap() as u16;
    wait_for("the tunnel", 15, || echoes(port));
    wait_for("a check", 15, || samples(&s, &a, host) > 0);
    let allow = |on: bool| {
        let path = format!("/v1/admin/users/{me}/server-sessions");
        assert_eq!(s.put_auth(&path, &a, &json!({"allowed": on})).0, 200);
    };
    allow(false);
    wait_for("the tunnel to stop", 15, || !echoes(port));
    std::thread::sleep(Duration::from_millis(1000));
    let had = samples(&s, &a, host);
    db(dir.path())
        .execute("UPDATE scheduled_snippets SET next_run = 1", [])
        .unwrap();
    three_ticks();
    assert_eq!(samples(&s, &a, host), had);
    assert_eq!(count(dir.path(), "snippet_runs"), 0);
    // Nothing was lost: given back, it all goes on.
    allow(true);
    wait_for("the tunnel again", 15, || echoes(port));
    wait_for("a check again", 15, || samples(&s, &a, host) > had);
    assert_eq!(schedules(&s, &a).len(), 1);
}

#[test]
fn the_admin_switch_turns_everything_off() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server_with(
        dir.path(),
        &[
            ("OPNTERM_TUNNELS_LOOPBACK_ONLY", "true"),
            ("OPNTERM_TUNNELS_PORTS", "21314-21315"),
        ],
    );
    let m = moved::Moved::new(&s, &a, me);
    let at = probed();
    m.trust(&s, &a, at.port, &at.fingerprint);
    let host = m.ssh(&s, &a, at.port);
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/tunnels/{host}"),
        &a,
        &json!({"forwards": [{"to_host": "127.0.0.1", "to_port": echo_server()}]}),
    );
    assert_eq!(st, 200, "{v}");
    let port = v["tunnels"][0]["port"].as_u64().unwrap() as u16;
    wait_for("the tunnel", 15, || echoes(port));
    wait_for("a check", 15, || samples(&s, &a, host) > 0);
    let up = m.snippet(&s, &a, "Up", "uptime");
    assert_eq!(make_schedule(&s, &a, host, up, 60).0, 200);
    switch(&s, &a, false);
    let off = |(st, v): (u16, Value), what: &str| {
        let got = (st, v["code"].as_str());
        assert_eq!(got, (403, Some("server_sessions_off")), "{what}: {v}");
    };
    off(
        s.post_auth(
            "/v1/server-sessions/start",
            &a,
            &json!({"host": host, "kind": "files"}),
        ),
        "start",
    );
    off(make_schedule(&s, &a, host, up, 60), "a new schedule");
    // What is set up stays listed, so it can still be seen and removed.
    assert_eq!(schedules(&s, &a).len(), 1);
    wait_for("the tunnel to stop", 15, || !echoes(port));
    // A check under way may still store its sample.
    std::thread::sleep(Duration::from_millis(1000));
    let had = count(dir.path(), "metrics_samples");
    three_ticks();
    assert_eq!(count(dir.path(), "metrics_samples"), had);
    // On again: it all goes on.
    switch(&s, &a, true);
    wait_for("the tunnel again", 15, || echoes(port));
}

#[test]
fn disabling_an_account_stops_its_work() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, _) = server_with(
        dir.path(),
        &[
            ("OPNTERM_TUNNELS_LOOPBACK_ONLY", "true"),
            ("OPNTERM_TUNNELS_PORTS", "21316-21317"),
        ],
    );
    let (_, v) = s.post_auth("/v1/admin/invites", &a, &json!({}));
    let other = Account::new("other@example.com");
    let (st, reg) = s.post(
        "/v1/register",
        &other.register_body(None, Some(v["token"].as_str().unwrap())),
    );
    assert_eq!(st, 200, "{reg}");
    let b = access(&reg);
    let id = Uuid::parse_str(reg["user"]["id"].as_str().unwrap()).unwrap();
    let m = moved::Moved::new(&s, &b, id);
    let at = probed();
    m.trust(&s, &b, at.port, &at.fingerprint);
    let host = m.ssh(&s, &b, at.port);
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/tunnels/{host}"),
        &b,
        &json!({"forwards": [{"to_host": "127.0.0.1", "to_port": echo_server()}]}),
    );
    assert_eq!(st, 200, "{v}");
    let port = v["tunnels"][0]["port"].as_u64().unwrap() as u16;
    wait_for("the tunnel", 15, || echoes(port));
    let disable = |on: bool| {
        let path = format!("/v1/admin/users/{id}/disable");
        assert_eq!(s.post_auth(&path, &a, &json!({"disabled": on})).0, 200);
    };
    disable(true);
    wait_for("the tunnel to stop", 15, || !echoes(port));
    disable(false);
    wait_for("the tunnel again", 15, || echoes(port));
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
    let m = moved::Moved::new(&s, &a, me);
    let host = m.ssh(&s, &a, closed_port());
    let put = |host: Uuid, forwards: Value| {
        let path = format!("/v1/server-sessions/tunnels/{host}");
        s.put_auth(&path, &a, &json!({ "forwards": forwards }))
    };
    let (st, v) = put(
        host,
        json!([{"to_host": "db", "to_port": 5432}, {"to_host": "web", "to_port": 80}]),
    );
    assert_eq!(st, 200, "{v}");
    let one = |v: &Value, to: &str| -> Option<Value> {
        let all = v["tunnels"].as_array().unwrap();
        all.iter().find(|t| t["to_host"] == to).cloned()
    };
    let web = one(&v, "web").unwrap()["port"].clone();
    // The one that stays keeps its port.
    let (st, v) = put(
        host,
        json!([{"to_host": "web", "to_port": 80}, {"to_host": "cache", "to_port": 6379}]),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(one(&v, "web").unwrap()["port"], web);
    assert_eq!(one(&v, "db"), None);
    // The range runs out.
    let many: Vec<Value> = (1..5)
        .map(|n| json!({"to_host": format!("h{n}"), "to_port": n}))
        .collect();
    assert_eq!(put(host, json!(many)).0, 429);
    // Not to a shell command, for a host that is not there, or on Telnet.
    assert_eq!(put(host, json!([{"to_host": "a;b", "to_port": 1}])).0, 400);
    let db = json!([{"to_host": "db", "to_port": 5432}]);
    assert_eq!(put(Uuid::new_v4(), db.clone()).0, 404);
    let telnet = m.telnet(&s, &a, 23);
    assert_eq!(put(telnet, db).0, 400);
    // An admin publishes one: it moves to the published range.
    let (st, v) = s.get_auth("/v1/admin/tunnels", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["published_ports"], json!([21100, 21101]));
    let id = one(&v, "web").unwrap()["id"].as_str().unwrap().to_string();
    let (st, v) = s.put_auth(
        &format!("/v1/admin/tunnels/{id}/publish"),
        &a,
        &json!({"published": true}),
    );
    assert_eq!(st, 200, "{v}");
    let t = one(&v, "web").unwrap();
    assert_eq!((&t["published"], &t["port"]), (&json!(true), &json!(21100)));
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
    wait_for("the failure", 15, || {
        let (_, v) = s.get_auth("/v1/server-sessions/tunnels", &a);
        v["tunnels"][0]["state"] == "failed"
    });
    // A deleted host's tunnels can still be removed.
    m.delete(&s, &a, host, 1, "host");
    let (st, v) = put(host, json!([]));
    assert_eq!((st, &v["tunnels"]), (200, &json!([])), "{v}");
}

#[test]
fn ignored_mounts_raise_no_server_alert() {
    let dir = tempfile::tempdir().unwrap();
    // Nothing is probed (the relay rules refuse loopback): only the stored
    // sample counts.
    let (s, a, me) = server_with(dir.path(), &[("OPNTERM_RELAY_ALLOW", "10.0.0.0/8")]);
    let m = moved::Moved::new(&s, &a, me);
    let mut h = moved::host(m.ws, "switch", CoreProtocol::Telnet, "127.0.0.1", 23);
    m.put_host(&s, &a, &h);
    store_disk_sample(dir.path(), me, h.id.0);
    let mounts = || -> Vec<String> {
        let (_, v) = s.get_auth("/v1/metrics", &a);
        let all = v["hosts"][0]["attention"].as_array().unwrap();
        all.iter()
            .map(|x| x["mount"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(mounts(), ["/rom", "/data"]);
    h.settings.ignore_mounts = Inheritable::Value(vec!["/rom/".into()]);
    m.put_over(&s, &a, h.id.0, 1, &moved::env(m.ws, "host", &h));
    assert_eq!(mounts(), ["/data"]);
}

#[test]
fn the_metrics_say_why_a_host_is_not_checked() {
    let dir = tempfile::tempdir().unwrap();
    // The relay rules do not allow loopback, where the host is.
    let (s, a, me) = server_with(dir.path(), &[("OPNTERM_RELAY_ALLOW", "10.0.0.0/8")]);
    let m = moved::Moved::new(&s, &a, me);
    let host = m.ssh(&s, &a, 2222);
    let mut v = Value::Null;
    wait_for("the refusal", 15, || {
        v = s.get_auth("/v1/metrics", &a).1;
        v["waiting"][0]["refused"].is_string()
    });
    assert_eq!(
        (&v["hosts"], &v["waiting"][0]["host"]),
        (&json!([]), &json!(host)),
        "{v}"
    );
    assert!(
        v.get("not_checking").is_none() && v.get("monitoring_off").is_none(),
        "{v}"
    );
    // Monitoring turned off by an admin (#83): said apart, and in the
    // server's info; the other settings stay as they were.
    let monitoring = |on: bool| {
        let (st, v) = s.put_auth(
            "/v1/admin/settings",
            &a,
            &json!({"registration_open": true, "require_2fa": false, "monitoring": on}),
        );
        assert_eq!((st, &v["monitoring"]), (200, &json!(on)), "{v}");
        s.get_auth("/v1/metrics", &a).1
    };
    let v = monitoring(false);
    assert_eq!(v["monitoring_off"], true, "{v}");
    assert!(v.get("not_checking").is_none(), "{v}");
    assert_eq!(s.get("/v1/info").1["monitoring"], false);
    assert!(monitoring(true).get("monitoring_off").is_none());
    // With the account not allowed, the server says so.
    let path = format!("/v1/admin/users/{me}/server-sessions");
    assert_eq!(s.put_auth(&path, &a, &json!({"allowed": false})).0, 200);
    let (st, v) = s.get_auth("/v1/metrics", &a);
    assert_eq!(
        (st, &v["not_checking"]),
        (200, &json!("not_allowed")),
        "{v}"
    );
}
