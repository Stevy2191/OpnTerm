// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server sessions, phase S2: sessions the server runs, started from a
//! handoff, kept running with nobody attached, attached to from several
//! devices, listed, limited and ended.
//!
//! Most tests use Telnet to a small server in the test (no Docker); the
//! ones marked `needs docker` use the SSH fixtures (tests/fixtures).
mod common;

use common::*;
use opnterm_proto::server_sessions::{self as ss, KnownKey, Level, Protocol, Secret, Target};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};
use uuid::Uuid;
use zeroize::Zeroizing;

const KEY: [u8; 32] = [9u8; 32];
const PASSWORD: &str = "opnterm";

type Ws = WebSocket<TcpStream>;

/// A server with level 1 on and the admin allowed, its access token and
/// user id. Loopback is allowed, where the test hosts are.
fn server(dir: &std::path::Path, env: &[(&str, &str)]) -> (Server, String, Uuid) {
    let key = b64(&KEY);
    let mut all = vec![
        ("OPNTERM_SESSIONS_KEY", key.as_str()),
        ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
    ];
    all.extend_from_slice(env);
    let (s, _admin, reg) = with_admin_env(dir, &all);
    let a = access(&reg);
    let me = Uuid::parse_str(reg["user"]["id"].as_str().unwrap()).unwrap();
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": true, "require_2fa": false,
                "server_sessions": {"per_session": true, "stored": false}}),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": true}),
    );
    assert_eq!(st, 200, "{v}");
    (s, a, me)
}

/// A Telnet-ish host: says `ready`, then echoes printable input as
/// `> line` (option negotiation is ignored).
fn line_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { break };
            std::thread::spawn(move || {
                let _ = c.write_all(b"ready\r\n");
                let mut line = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    let n = match c.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    for &b in &buf[..n] {
                        if b == b'\r' {
                            let mut out = b"> ".to_vec();
                            out.extend_from_slice(&line);
                            out.extend_from_slice(b"\r\n");
                            line.clear();
                            if c.write_all(&out).is_err() {
                                return;
                            }
                        } else if (0x20..0x7f).contains(&b) {
                            line.push(b);
                        }
                    }
                }
            });
        }
    });
    port
}

fn telnet(port: u16) -> Target {
    Target {
        protocol: Protocol::Telnet,
        address: "127.0.0.1".into(),
        port,
        username: String::new(),
        secret: Secret::None,
        known_hosts: vec![],
        jump: None,
        algorithms: vec![],
    }
}

fn ssh(port: u16, known: Vec<KnownKey>) -> Target {
    Target {
        protocol: Protocol::Ssh,
        address: "127.0.0.1".into(),
        port,
        username: "opnterm".into(),
        secret: Secret::Password {
            password: Zeroizing::new(PASSWORD.into()),
        },
        known_hosts: known,
        jump: None,
        algorithms: vec![],
    }
}

/// Hands `target` over and returns the handoff id.
fn hand_off(s: &Server, a: &str, me: Uuid, host: Uuid, target: &Target) -> String {
    let b = ss::seal(
        &ss::public_key(&KEY),
        me,
        host,
        Level::PerSession,
        now(),
        target,
    )
    .unwrap();
    let (st, v) = s.post_auth(
        "/v1/server-sessions/handoff",
        a,
        &serde_json::to_value(b).unwrap(),
    );
    assert_eq!(st, 200, "{v}");
    v["handoff"].as_str().unwrap().to_string()
}

fn start(s: &Server, a: &str, handoff: &str, kind: &str) -> (u16, Value) {
    s.post_auth(
        "/v1/server-sessions/start",
        a,
        &json!({"handoff": handoff, "kind": kind, "size": {"cols": 80, "rows": 24}}),
    )
}

/// Hands over and starts a terminal; returns the session id.
fn started(s: &Server, a: &str, me: Uuid, target: &Target) -> String {
    let h = hand_off(s, a, me, Uuid::new_v4(), target);
    let (st, v) = start(s, a, &h, "terminal");
    assert_eq!((st, v["status"].as_str()), (200, Some("started")), "{v}");
    v["session"]["id"].as_str().unwrap().to_string()
}

fn running(s: &Server, a: &str) -> Value {
    let (st, v) = s.get_auth("/v1/server-sessions/running", a);
    assert_eq!(st, 200, "{v}");
    v
}

fn ticket(s: &Server, a: &str, id: &str, purpose: &str) -> (u16, Value) {
    s.post_auth(
        &format!("/v1/server-sessions/running/{id}/ticket"),
        a,
        &json!({"purpose": purpose, "size": {"cols": 80, "rows": 24}}),
    )
}

fn connect_ws(s: &Server, ticket: &str, origin: Option<&str>) -> Result<Ws, tungstenite::Error> {
    let url = format!(
        "{}/v1/server-sessions/attach?ticket={ticket}",
        s.base.replace("http://", "ws://")
    );
    let mut req = url.into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse().unwrap());
    }
    let tcp = TcpStream::connect(s.base.trim_start_matches("http://")).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    match tungstenite::client(req, tcp) {
        Ok((ws, _)) => Ok(ws),
        Err(tungstenite::HandshakeError::Failure(e)) => Err(e),
        Err(tungstenite::HandshakeError::Interrupted(_)) => panic!("interrupted handshake"),
    }
}

/// Attaches to the terminal; returns the socket, the `attached` notice and
/// the screen it sent.
fn attach(s: &Server, a: &str, id: &str) -> (Ws, Value, String) {
    let (st, v) = ticket(s, a, id, "terminal");
    assert_eq!(st, 200, "{v}");
    let mut ws = connect_ws(s, v["ticket"].as_str().unwrap(), None).unwrap();
    let hello = match next(&mut ws) {
        Message::Text(t) => serde_json::from_str::<Value>(&t).unwrap(),
        other => panic!("expected the attached notice, got {other:?}"),
    };
    assert_eq!(hello["type"], "attached", "{hello}");
    let screen = match next(&mut ws) {
        Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
        other => panic!("expected the screen, got {other:?}"),
    };
    (ws, hello, screen)
}

fn next(ws: &mut Ws) -> Message {
    loop {
        match ws.read() {
            Ok(Message::Ping(_) | Message::Pong(_)) => continue,
            Ok(m) => return m,
            Err(e) => panic!("read: {e}"),
        }
    }
}

/// Reads output until it holds `want`; returns what was read.
fn read_until(ws: &mut Ws, want: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = String::new();
    while Instant::now() < deadline {
        match next(ws) {
            Message::Binary(b) => seen.push_str(&String::from_utf8_lossy(&b)),
            Message::Text(t) => seen.push_str(&t),
            other => panic!("waiting for {want:?}, got {other:?} after {seen:?}"),
        }
        if seen.contains(want) {
            return seen;
        }
    }
    panic!("no {want:?} in {seen:?}");
}

fn type_line(ws: &mut Ws, line: &str) {
    ws.send(Message::Binary(format!("{line}\r").into_bytes().into()))
        .unwrap();
}

/// Reads until the socket closes; returns the `ended` notice's reason (if
/// one came) and the close.
fn until_closed(ws: &mut Ws) -> (Option<String>, (u16, String)) {
    let mut ended = None;
    loop {
        match next(ws) {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "ended" {
                    ended = v["reason"].as_str().map(String::from);
                }
            }
            Message::Binary(_) => {}
            Message::Close(Some(f)) => return (ended, (u16::from(f.code), f.reason.to_string())),
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}");
}

fn log_events(s: &Server, a: &str) -> Vec<String> {
    let (st, v) = s.get_auth("/v1/admin/server-sessions-log", a);
    assert_eq!(st, 200, "{v}");
    v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_terminal_keeps_running_and_shows_its_screen_to_each_device() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let port = line_server();
    let id = started(&s, &a, me, &telnet(port));

    // Listed, with nobody attached.
    let list = running(&s, &a);
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1, "{list}");
    let r = &list["sessions"][0];
    assert_eq!(
        (r["id"].as_str(), r["kind"].as_str(), r["protocol"].as_str()),
        (Some(id.as_str()), Some("terminal"), Some("telnet"))
    );
    assert_eq!(
        (r["address"].as_str(), r["port"].as_u64()),
        (Some("127.0.0.1"), Some(port as u64))
    );
    assert_eq!(r["viewers"], 0);
    // The defaults (#116).
    assert_eq!(list["max_per_user"], 20);
    assert_eq!(list["idle_secs"], 8 * 3600);
    assert_eq!(list["idle_tmux_secs"], 24 * 3600);

    // The first device types; what the host said before it attached is in
    // the screen it gets.
    let (mut one, hello, screen) = attach(&s, &a, &id);
    assert_eq!(hello["session"]["id"].as_str(), Some(id.as_str()));
    assert!(screen.contains("ready"), "{screen:?}");
    type_line(&mut one, "first");
    read_until(&mut one, "> first");

    // A second device sees the same screen, and both see new output.
    let (mut two, _, screen) = attach(&s, &a, &id);
    assert!(screen.contains("> first"), "{screen:?}");
    assert_eq!(running(&s, &a)["sessions"][0]["viewers"], 2);
    type_line(&mut two, "second");
    read_until(&mut one, "> second");
    read_until(&mut two, "> second");

    // Both leave: the session keeps running, and its output is kept.
    one.close(None).unwrap();
    two.close(None).unwrap();
    wait_for("both viewers gone", || {
        running(&s, &a)["sessions"][0]["viewers"] == 0
    });
    let (mut three, _, screen) = attach(&s, &a, &id);
    assert!(
        screen.contains("ready") && screen.contains("> first") && screen.contains("> second"),
        "{screen:?}"
    );

    // Ended from a device: the viewer is told why.
    let (st, v) = s.delete_auth(&format!("/v1/server-sessions/running/{id}"), &a);
    assert_eq!(st, 200, "{v}");
    let (ended, (code, _)) = until_closed(&mut three);
    assert_eq!(code, ss::close::ENDED);
    assert_eq!(ended.as_deref(), Some("ended from a device"));
    wait_for("the session to go", || {
        running(&s, &a)["sessions"].as_array().unwrap().is_empty()
    });
    // Metadata only in the log.
    let events = log_events(&s, &a);
    assert!(
        events.starts_with(&["ended".to_string(), "started".into(), "handoff".into()]),
        "{events:?}"
    );
    let (st, _) = ticket(&s, &a, &id, "terminal");
    assert_eq!(st, 404);
}

#[test]
fn starting_needs_a_handoff_and_an_allowed_address() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[("OPNTERM_RELAY_PORTS", "1-60000")]);

    // An unknown handoff.
    let (st, v) = start(&s, &a, &Uuid::new_v4().to_string(), "terminal");
    assert_eq!((st, v["code"].as_str()), (404, Some("not_found")), "{v}");

    // An address the relay's policy refuses (only loopback is allowed).
    let mut far = telnet(23);
    far.address = "10.255.255.1".into();
    let h = hand_off(&s, &a, me, Uuid::new_v4(), &far);
    let (st, v) = start(&s, &a, &h, "terminal");
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );
    // The handoff was used up by the attempt.
    let (st, _) = start(&s, &a, &h, "terminal");
    assert_eq!(st, 404);

    // A port the admin does not allow.
    let h = hand_off(&s, &a, me, Uuid::new_v4(), &telnet(60001));
    let (st, v) = start(&s, &a, &h, "terminal");
    assert_eq!(st, 403, "{v}");

    // Files need SSH.
    let h = hand_off(&s, &a, me, Uuid::new_v4(), &telnet(line_server()));
    let (st, v) = start(&s, &a, &h, "files");
    assert_eq!(st, 400, "{v}");

    // A host that is not listening: a failed outcome, not an API error.
    // The port must be one the admin allows (1-60000), or the relay
    // refuses before connecting; macOS hands out ports up to 65535.
    let port = loop {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        if port <= 60000 {
            break port;
        }
    };
    let h = hand_off(&s, &a, me, Uuid::new_v4(), &telnet(port));
    let (st, v) = start(&s, &a, &h, "terminal");
    assert_eq!((st, v["status"].as_str()), (200, Some("failed")), "{v}");
    assert!(v["message"].as_str().unwrap().contains("refused"), "{v}");
    assert!(running(&s, &a)["sessions"].as_array().unwrap().is_empty());
    let events = log_events(&s, &a);
    assert!(events.contains(&"failed".to_string()), "{events:?}");
    assert!(events.contains(&"refused".to_string()), "{events:?}");
}

#[test]
fn limits_and_the_admin_end_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[("OPNTERM_SESSIONS_MAX_PER_USER", "1")]);
    let port = line_server();
    let id = started(&s, &a, me, &telnet(port));

    // One per account here.
    let h = hand_off(&s, &a, me, Uuid::new_v4(), &telnet(port));
    let (st, v) = start(&s, &a, &h, "terminal");
    assert_eq!(
        (st, v["code"].as_str()),
        (429, Some("server_sessions_busy")),
        "{v}"
    );

    // No SFTP on a Telnet session, and the browser's origin is checked.
    let (st, _) = ticket(&s, &a, &id, "sftp");
    assert_eq!(st, 400);
    let (_, v) = ticket(&s, &a, &id, "terminal");
    let err = connect_ws(
        &s,
        v["ticket"].as_str().unwrap(),
        Some("https://evil.example"),
    )
    .expect_err("refused");
    assert!(
        matches!(err, tungstenite::Error::Http(ref r) if r.status() == 403),
        "{err:?}"
    );
    // A ticket works once.
    let (_, v) = ticket(&s, &a, &id, "terminal");
    let t = v["ticket"].as_str().unwrap().to_string();
    let mut ws = connect_ws(&s, &t, None).unwrap();
    next(&mut ws);
    let mut again = connect_ws(&s, &t, None).unwrap();
    let (_, (code, _)) = until_closed(&mut again);
    assert_eq!(code, opnterm_proto::relay::CLOSE_REFUSED);

    // Taking server sessions away from the account ends its sessions.
    let (st, _) = s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": false}),
    );
    assert_eq!(st, 200);
    let (ended, (code, _)) = until_closed(&mut ws);
    assert_eq!(code, ss::close::ENDED);
    assert_eq!(
        ended.as_deref(),
        Some("an admin took server sessions away from your account")
    );

    // Turning the level off ends them too.
    s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": true}),
    );
    wait_for("the first session to go", || {
        running(&s, &a)["sessions"].as_array().unwrap().is_empty()
    });
    let id = started(&s, &a, me, &telnet(port));
    let (mut ws, _, _) = attach(&s, &a, &id);
    s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": true, "require_2fa": false,
                "server_sessions": {"per_session": false, "stored": false}}),
    );
    let (ended, _) = until_closed(&mut ws);
    assert_eq!(
        ended.as_deref(),
        Some("an admin turned server sessions off")
    );
}

#[test]
fn another_account_cannot_see_or_attach() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let id = started(&s, &a, me, &telnet(line_server()));
    let (st, v) = s.post_auth("/v1/admin/invites", &a, &json!({}));
    assert_eq!(st, 200, "{v}");
    let invite = v["token"].as_str().unwrap().to_string();
    let other = Account::new("other@example.com");
    let (st, reg) = s.post("/v1/register", &other.register_body(None, Some(&invite)));
    assert_eq!(st, 200, "{reg}");
    let b = access(&reg);
    assert!(running(&s, &b)["sessions"].as_array().unwrap().is_empty());
    let (st, _) = ticket(&s, &b, &id, "terminal");
    assert_eq!(st, 404);
    let (st, _) = s.delete_auth(&format!("/v1/server-sessions/running/{id}"), &b);
    assert_eq!(st, 404);
    assert_eq!(running(&s, &a)["sessions"].as_array().unwrap().len(), 1);
}

/// Starts an SSH session to the fixture, trusting the key it shows.
fn ssh_session(
    s: &Server,
    a: &str,
    me: Uuid,
    kind: &str,
    target: impl Fn(Vec<KnownKey>) -> Target,
) -> Value {
    let host = Uuid::new_v4();
    // The server trusts no key it was not given: it reports the one it saw.
    let h = hand_off(s, a, me, host, &target(vec![]));
    let (st, v) = start(s, a, &h, kind);
    assert_eq!(
        (st, v["status"].as_str()),
        (200, Some("host_key_unknown")),
        "{v}"
    );
    let key = KnownKey {
        host: v["host"].as_str().unwrap().into(),
        port: v["port"].as_u64().unwrap() as u16,
        algorithm: v["algorithm"].as_str().unwrap().into(),
        fingerprint_sha256: v["fingerprint"].as_str().unwrap().into(),
    };
    // A wrong key is a mismatch.
    let mut wrong = key.clone();
    wrong.fingerprint_sha256 = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into();
    let h = hand_off(s, a, me, host, &target(vec![wrong]));
    let (_, v) = start(s, a, &h, kind);
    assert_eq!(v["status"], "host_key_changed", "{v}");
    let h = hand_off(s, a, me, host, &target(vec![key]));
    let (st, v) = start(s, a, &h, kind);
    assert_eq!((st, v["status"].as_str()), (200, Some("started")), "{v}");
    v["session"].clone()
}

#[test]
#[ignore = "needs docker"]
fn an_ssh_session_runs_on_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let session = ssh_session(&s, &a, me, "terminal", |k| ssh(2222, k));
    let id = session["id"].as_str().unwrap();
    let (mut ws, _, _) = attach(&s, &a, id);
    ws.send(Message::Binary(b"echo server-$((40+2))\r".to_vec().into()))
        .unwrap();
    read_until(&mut ws, "server-42");
    // Resizing reaches the host.
    ws.send(Message::Text(
        r#"{"type":"resize","cols":101,"rows":31}"#.into(),
    ))
    .unwrap();
    ws.send(Message::Binary(b"stty size\r".to_vec().into()))
        .unwrap();
    read_until(&mut ws, "31 101");
    ws.close(None).unwrap();
    // Reattached: the earlier output is still there.
    let (mut ws, _, screen) = attach(&s, &a, id);
    assert!(screen.contains("server-42"), "{screen:?}");
    // The shell exiting ends the session.
    ws.send(Message::Binary(b"exit\r".to_vec().into())).unwrap();
    let (ended, (code, _)) = until_closed(&mut ws);
    assert_eq!(code, ss::close::ENDED);
    assert!(ended.unwrap().contains("exited"));
    // The password was never written to disk.
    s.stop();
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let p = entry.unwrap().path();
        if p.is_file() {
            let bytes = std::fs::read(&p).unwrap();
            assert!(
                !bytes
                    .windows(PASSWORD.len() + 2)
                    .any(|w| w == b"\"opnterm\""),
                "{}",
                p.display()
            );
        }
    }
}

#[test]
#[ignore = "needs docker"]
fn files_sessions_carry_sftp_and_jump_hosts_work() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    // Through the fixture as a jump host, to its own sshd as it sees it.
    let session = ssh_session(&s, &a, me, "files", |k| {
        let mut t = ssh(2222, k.clone());
        t.jump = Some(Box::new(ssh(2222, k)));
        t
    });
    let id = session["id"].as_str().unwrap();
    assert_eq!(session["kind"], "files");
    let (st, _) = ticket(&s, &a, id, "terminal");
    assert_eq!(st, 400);
    let (st, v) = ticket(&s, &a, id, "sftp");
    assert_eq!(st, 200, "{v}");
    let mut ws = connect_ws(&s, v["ticket"].as_str().unwrap(), None).unwrap();
    // SSH_FXP_INIT, version 3: the host answers SSH_FXP_VERSION.
    ws.send(Message::Binary(vec![0, 0, 0, 5, 1, 0, 0, 0, 3].into()))
        .unwrap();
    match next(&mut ws) {
        Message::Binary(b) => assert_eq!(b[4], 2, "SSH_FXP_VERSION, got {b:?}"),
        other => panic!("{other:?}"),
    }
    ws.close(None).unwrap();
    // Unused, it ends by itself a minute later (checked every 30 seconds).
    assert_eq!(running(&s, &a)["sessions"].as_array().unwrap().len(), 1);
}

/// Starts a terminal on a moved workspace's host.
fn start_host(s: &Server, a: &str, host: Uuid, more: Value) -> (u16, Value) {
    let mut body = json!({"host": host, "kind": "terminal", "size": {"cols": 80, "rows": 24}});
    body.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    s.post_auth("/v1/server-sessions/start", a, &body)
}

#[test]
fn a_session_starts_by_host_id() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let sshd = ssh_host::SshHost::start();
    let m = moved::Moved::new(&s, &a, me);
    let host = m.ssh(&s, &a, sshd.port);
    m.trust(&s, &a, sshd.port, &sshd.fingerprint);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!((st, v["status"].as_str()), (200, Some("started")), "{v}");
    assert_eq!(v["session"]["address"], "127.0.0.1");
    assert_eq!(v["session"]["host"], json!(host));
    let id = v["session"]["id"].as_str().unwrap();
    let (mut ws, _, _) = attach(&s, &a, id);
    type_line(&mut ws, "hello");
    read_until(&mut ws, "> hello");
    // Only one of the ways to start at once.
    let (st, _) = start_host(&s, &a, host, json!({"stored": host}));
    assert_eq!(st, 400);
    // A host the server never got: the next sync brings it.
    let (st, v) = start_host(&s, &a, Uuid::new_v4(), json!({}));
    assert_eq!((st, v["code"].as_str()), (404, Some("not_found")), "{v}");
}

#[test]
fn a_new_host_key_comes_back_to_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let sshd = ssh_host::SshHost::start();
    let m = moved::Moved::new(&s, &a, me);
    let host = m.ssh(&s, &a, sshd.port);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["status"].as_str()),
        (200, Some("host_key_unknown")),
        "{v}"
    );
    assert_eq!(v["host"], "127.0.0.1");
    assert_eq!(v["port"], json!(sshd.port));
    assert_eq!(v["fingerprint"], json!(sshd.fingerprint));
    // The app asked, and its sync brought the answer.
    m.trust(&s, &a, sshd.port, v["fingerprint"].as_str().unwrap());
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!((st, v["status"].as_str()), (200, Some("started")), "{v}");
}

#[test]
fn a_changed_host_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let sshd = ssh_host::SshHost::start();
    let m = moved::Moved::new(&s, &a, me);
    let host = m.ssh(&s, &a, sshd.port);
    let old = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    m.trust(&s, &a, sshd.port, old);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["status"].as_str()),
        (200, Some("host_key_changed")),
        "{v}"
    );
    assert_eq!(v["expected"], old);
    assert_eq!(v["got"], json!(sshd.fingerprint));
    assert_eq!(running(&s, &a)["sessions"], json!([]));
}

#[test]
fn port_forwards_keep_a_tab_on_the_device_that_runs_them() {
    use opnterm_core::forward::PortForward;
    use opnterm_core::model::{CredentialChoice, Protocol};
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let sshd = ssh_host::SshHost::start();
    let m = moved::Moved::new(&s, &a, me);
    m.trust(&s, &a, sshd.port, &sshd.fingerprint);
    let login = moved::ops_login(m.ws);
    m.put(&s, &a, login.id.0, &moved::env(m.ws, "credential", &login));
    let mut h = moved::host(m.ws, "web", Protocol::Ssh, "127.0.0.1", sshd.port);
    h.settings.credential = CredentialChoice::Saved(login.id);
    h.settings.forwards = vec![PortForward::local(8080, "127.0.0.1", 80)];
    let host = m.put_host(&s, &a, &h);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!((st, v["code"].as_str()), (403, Some("forbidden")), "{v}");
    assert_eq!(
        v["message"],
        "web has port forwards, which run on this computer"
    );
    // A phone or a browser runs none of them, so nothing is lost there.
    let (st, v) = start_host(&s, &a, host, json!({"no_forwards": true}));
    assert_eq!((st, v["status"].as_str()), (200, Some("started")), "{v}");
}

#[test]
fn the_admins_switches_hold_sessions_by_host_id() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let m = moved::Moved::new(&s, &a, me);
    let host = m.telnet(&s, &a, line_server());
    let switch = |on: bool| {
        let (st, v) = s.put_auth(
            "/v1/admin/settings",
            &a,
            &json!({"registration_open": true, "require_2fa": false,
                    "server_sessions": {"per_session": on, "stored": false}}),
        );
        assert_eq!(st, 200, "{v}");
    };
    let count = || running(&s, &a)["sessions"].as_array().unwrap().len();
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!((st, v["status"].as_str()), (200, Some("started")), "{v}");
    // Turning only the old level 2 off ends none of these.
    switch(true);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count(), 1, "still on");
    switch(false);
    wait_for("the session to end", || count() == 0);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("server_sessions_off")),
        "{v}"
    );
}

#[test]
fn an_account_that_did_not_switch_over_is_told_to() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, _) = server(dir.path(), &[]);
    let (st, v) = start_host(&s, &a, Uuid::new_v4(), json!({}));
    assert_eq!((st, v["code"].as_str()), (403, Some("not_moved")), "{v}");
    assert_eq!(v["message"], opnterm_proto::hub::NOT_MOVED);
}
