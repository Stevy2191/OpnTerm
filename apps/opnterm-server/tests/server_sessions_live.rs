// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sessions the server runs on a host of a handed-over workspace, kept
//! running with nobody attached, attached to from several devices, listed,
//! limited and ended.
//!
//! Most tests use Telnet to a small server in the test (no Docker); the
//! ones marked `needs docker` use the SSH fixtures (tests/fixtures).
mod common;

use common::*;
use opnterm_core::model::{Inheritable, Protocol};
use opnterm_proto::server_sessions as ss;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};
use uuid::Uuid;

const KEY: [u8; 32] = [9u8; 32];
const PASSWORD: &str = "opnterm";

type Ws = WebSocket<TcpStream>;

/// A server with server sessions on and the admin allowed, its access token and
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

/// Starts a terminal on the Telnet host at `port`; returns the session id.
fn started(s: &Server, a: &str, m: &moved::Moved, port: u16) -> String {
    let host = m.telnet(s, a, port);
    let (st, v) = start_host(s, a, host, json!({}));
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
    let m = moved::Moved::new(&s, &a, me);
    let port = line_server();
    let id = started(&s, &a, &m, port);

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
        events.starts_with(&["ended".to_string(), "started".into()]),
        "{events:?}"
    );
    let (st, _) = ticket(&s, &a, &id, "terminal");
    assert_eq!(st, 404);
}

#[test]
fn starting_needs_an_allowed_address() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[("OPNTERM_RELAY_PORTS", "1-60000")]);
    let m = moved::Moved::new(&s, &a, me);

    // An address the relay's policy refuses (only loopback is allowed).
    let far = moved::host(m.ws, "far", Protocol::Telnet, "10.255.255.1", 23);
    let far = m.put_host(&s, &a, &far);
    let (st, v) = start_host(&s, &a, far, json!({}));
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );

    // A port the admin does not allow.
    let (st, v) = start_host(&s, &a, m.telnet(&s, &a, 60001), json!({}));
    assert_eq!(st, 403, "{v}");

    // Files need SSH.
    let host = m.telnet(&s, &a, line_server());
    let (st, v) = start_host(&s, &a, host, json!({"kind": "files"}));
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
    let (st, v) = start_host(&s, &a, m.telnet(&s, &a, port), json!({}));
    assert_eq!((st, v["status"].as_str()), (200, Some("failed")), "{v}");
    assert!(v["message"].as_str().unwrap().contains("refused"), "{v}");
    assert!(running(&s, &a)["sessions"].as_array().unwrap().is_empty());
    let events = log_events(&s, &a);
    assert!(events.contains(&"failed".to_string()), "{events:?}");
    assert!(events.contains(&"refused".to_string()), "{events:?}");
}

#[test]
fn limits_and_tickets() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[("OPNTERM_SESSIONS_MAX_PER_USER", "1")]);
    let m = moved::Moved::new(&s, &a, me);
    let port = line_server();
    let id = started(&s, &a, &m, port);

    // One per account here.
    let (st, v) = start_host(&s, &a, m.telnet(&s, &a, port), json!({}));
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
}

#[test]
fn another_account_cannot_see_or_attach() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let m = moved::Moved::new(&s, &a, me);
    let id = started(&s, &a, &m, line_server());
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

/// Starts an SSH session to the fixture, trusting the key it shows; with
/// `jump`, through the fixture as a jump host too.
fn ssh_session(s: &Server, a: &str, m: &moved::Moved, kind: &str, jump: bool) -> Value {
    let login = moved::login(m.ws, "opnterm", PASSWORD);
    let mut host = m.ssh_as(s, a, 2222, &login);
    if jump {
        let mut far = moved::host(m.ws, "far", Protocol::Ssh, "127.0.0.1", 2222);
        far.settings.credential = opnterm_core::model::CredentialChoice::Saved(login.id);
        far.settings.jump_host = Inheritable::Value(Some(opnterm_core::ids::HostId(host)));
        host = m.put_host(s, a, &far);
    }
    let go = || {
        let (st, v) = start_host(s, a, host, json!({"kind": kind}));
        assert_eq!(st, 200, "{v}");
        v
    };
    // The server trusts no key the workspace does not: it reports the one
    // it saw.
    let v = go();
    assert_eq!(v["status"], "host_key_unknown", "{v}");
    let shown = v["fingerprint"].as_str().unwrap();
    // A wrong key is a mismatch.
    let id = m.trust(
        s,
        a,
        2222,
        "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    );
    let v = go();
    assert_eq!(v["status"], "host_key_changed", "{v}");
    let right = moved::env(m.ws, "known_host", moved::known(2222, shown));
    m.put_over(s, a, id, 1, &right);
    let v = go();
    assert_eq!(v["status"], "started", "{v}");
    v["session"].clone()
}

#[test]
#[ignore = "needs docker"]
fn an_ssh_session_runs_on_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let m = moved::Moved::new(&s, &a, me);
    let session = ssh_session(&s, &a, &m, "terminal", false);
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
    // The shell exiting ends the session, and says with what status: "When
    // the shell exits" goes by it.
    ws.send(Message::Binary(b"exit 3\r".to_vec().into()))
        .unwrap();
    let how = loop {
        if let Message::Text(t) = next(&mut ws) {
            break serde_json::from_str::<Value>(&t).unwrap();
        }
    };
    assert_eq!((&how["type"], &how["status"]), (&json!("ended"), &json!(3)));
    assert!(how["reason"].as_str().unwrap().contains("exited"));
    let (_, (code, _)) = until_closed(&mut ws);
    assert_eq!(code, ss::close::ENDED);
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
    let m = moved::Moved::new(&s, &a, me);
    // Through the fixture as a jump host, to its own sshd as it sees it.
    let session = ssh_session(&s, &a, &m, "files", true);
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
    // A host the server never got: the next sync brings it.
    let (st, v) = start_host(&s, &a, Uuid::new_v4(), json!({}));
    assert_eq!((st, v["code"].as_str()), (404, Some("not_found")), "{v}");
}

#[test]
fn a_powershell_certificate_comes_back_to_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let win = windows::Windows::start();
    let m = moved::Moved::new(&s, &a, me);
    let host = m.windows(&s, &a, win.port, None);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["status"].as_str()),
        (200, Some("host_key_unknown")),
        "{v}"
    );
    assert_eq!(v["algorithm"], "x509-sha256");
    assert_eq!(
        (&v["host"], &v["port"], &v["fingerprint"]),
        (
            &json!("127.0.0.1"),
            &json!(win.port),
            &json!(win.fingerprint)
        )
    );
    // Nothing of the user went to it.
    assert_eq!(win.requests(), 0);
    // Trusted: it gets as far as signing in, which this host can't do.
    m.trust_certificate(&s, &a, win.port, &win.fingerprint);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!((st, v["status"].as_str()), (200, Some("failed")), "{v}");
    assert!(!v.to_string().contains("pw-made-up-2"), "{v}");
    assert!(win.requests() > 0);

    // No files there.
    let (st, v) = start_host(&s, &a, host, json!({"kind": "files"}));
    assert_eq!(st, 400, "{v}");
    assert!(
        v.to_string()
            .contains("Files are not available on PowerShell hosts."),
        "{v}"
    );
}

/// More tries could lock the account: the app is told to stop.
#[test]
fn a_login_windows_refuses_is_tried_once() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let win = windows::Windows::refusing();
    let m = moved::Moved::new(&s, &a, me);
    let host = m.windows(&s, &a, win.port, None);
    m.trust_certificate(&s, &a, win.port, &win.fingerprint);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["status"].as_str()),
        (200, Some("sign_in_refused")),
        "{v}"
    );
    assert_eq!(win.refused(), 1);
}

#[test]
fn a_changed_powershell_certificate_gets_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let win = windows::Windows::start();
    let m = moved::Moved::new(&s, &a, me);
    let host = m.windows(&s, &a, win.port, None);
    m.trust_certificate(&s, &a, win.port, &"00".repeat(32));
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["status"].as_str()),
        (200, Some("host_key_changed")),
        "{v}"
    );
    assert_eq!(v["expected"], json!("00".repeat(32)));
    assert_eq!(v["got"], json!(win.fingerprint));
    assert_eq!(win.requests(), 0);
}

#[test]
fn a_powershell_host_behind_a_jump_host() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let win = windows::Windows::start();
    let sshd = ssh_host::SshHost::start();
    let m = moved::Moved::new(&s, &a, me);
    let jump = m.ssh(&s, &a, sshd.port);
    m.trust(&s, &a, sshd.port, &sshd.fingerprint);
    let host = m.windows(&s, &a, win.port, Some(jump));
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["status"].as_str(), &v["fingerprint"]),
        (200, Some("host_key_unknown"), &json!(win.fingerprint)),
        "{v}"
    );
    // The certificate's connection and the session's own ones.
    m.trust_certificate(&s, &a, win.port, &win.fingerprint);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!((st, v["status"].as_str()), (200, Some("failed")), "{v}");
    assert!(win.requests() > 0);
}

#[test]
fn powershell_hosts_follow_the_servers_rules() {
    let win = windows::Windows::start();
    // A port the admin did not allow.
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[("OPNTERM_RELAY_PORTS", "22")]);
    let m = moved::Moved::new(&s, &a, me);
    let host = m.windows(&s, &a, win.port, None);
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );

    // Opening a terminal waits for an approval.
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let m = moved::Moved::new(&s, &a, me);
    let host = m.windows(&s, &a, win.port, None);
    let rule = Uuid::new_v4();
    let (st, v) = s.put_auth(
        &format!("/v1/approvals/rules/{rule}"),
        &a,
        &json!({"id": rule, "name": "Prod", "on": true, "kinds": ["terminal"],
                "scope": {"on": "all"}, "approvers": {"admins": true},
                "count": 1, "wait_secs": 3600}),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("approval_needed")),
        "{v}"
    );
}

fn run_script(s: &Server, a: &str, host: Uuid, more: Value) -> (u16, Value) {
    let mut body = json!({
        "host": host,
        "body": "param($Name) 'body-made-up'",
        "values": {"Name": "value-made-up"},
    });
    body.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    s.post_auth("/v1/server-sessions/script", a, &body)
}

#[test]
fn a_script_is_checked_like_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[("RUST_LOG", "debug")]);
    let win = windows::Windows::start();
    let m = moved::Moved::new(&s, &a, me);
    let host = m.windows(&s, &a, win.port, None);

    // A certificate nobody has trusted yet comes back, as for a session.
    let (st, v) = run_script(&s, &a, host, json!({}));
    assert_eq!(st, 200, "{v}");
    let refused = &v["refused"];
    assert_eq!(
        (&refused["status"], &refused["fingerprint"]),
        (&json!("host_key_unknown"), &json!(win.fingerprint)),
        "{v}"
    );
    assert_eq!(win.requests(), 0);
    // Trusted: it gets as far as signing in, which this host can't do.
    m.trust_certificate(&s, &a, win.port, &win.fingerprint);
    let (st, v) = run_script(&s, &a, host, json!({}));
    assert_eq!(st, 200, "{v}");
    let why = v["end"]["error"].as_str().unwrap();
    assert!(!why.is_empty() && !why.contains("made-up"), "{why}");
    assert!(win.requests() > 0);

    // Larger than it takes.
    let long = "x".repeat(ss::SCRIPT_MAX + 1);
    let (st, v) = run_script(&s, &a, host, json!({ "body": long }));
    assert_eq!(st, 400, "{v}");
    assert!(v.to_string().contains("256 KiB"), "{v}");
    let (st, v) = run_script(&s, &a, host, json!({ "values": {"Name": long} }));
    assert_eq!(st, 400, "{v}");
    // Only PowerShell hosts.
    let telnet = m.telnet(&s, &a, 23);
    let (st, v) = run_script(&s, &a, telnet, json!({}));
    assert_eq!(st, 400, "{v}");
    // Nobody's host.
    let nobodys = run_script(&s, &a, Uuid::new_v4(), json!({}));
    assert_eq!(nobodys.0, 404, "{nobodys:?}");

    // Another account: the host might as well not exist.
    let (st, v) = s.post_auth("/v1/admin/invites", &a, &json!({}));
    assert_eq!(st, 200, "{v}");
    let invite = v["token"].as_str().unwrap().to_string();
    let other = Account::new("other@example.com");
    let (st, reg) = s.post("/v1/register", &other.register_body(None, Some(&invite)));
    assert_eq!(st, 200, "{reg}");
    let ben = access(&reg);
    let ben_id = Uuid::parse_str(reg["user"]["id"].as_str().unwrap()).unwrap();
    moved::Moved::new(&s, &ben, ben_id);
    assert_eq!(run_script(&s, &ben, host, json!({})), nobodys);

    // Held by an approval rule.
    let rule = Uuid::new_v4();
    let (st, v) = s.put_auth(
        &format!("/v1/approvals/rules/{rule}"),
        &a,
        &json!({"id": rule, "name": "Prod", "on": true, "kinds": ["snippet"],
                "scope": {"on": "all"}, "approvers": {"admins": true},
                "count": 1, "wait_secs": 3600}),
    );
    assert_eq!(st, 200, "{v}");
    let before = win.requests();
    let (st, v) = run_script(&s, &a, host, json!({}));
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("approval_needed")),
        "{v}"
    );
    assert_eq!(win.requests(), before);

    // Neither the script, its values nor the password is in the log, the
    // admin's list or the database.
    let (st, listed) = s.get_auth("/v1/admin/server-sessions-log", &a);
    assert_eq!(st, 200);
    assert!(listed.to_string().contains("script, failed"), "{listed}");
    assert!(!listed.to_string().contains("made-up"), "{listed}");
    let said = s.output().join("\n");
    assert!(said.contains("/v1/server-sessions/script"), "{said}");
    assert!(!said.contains("made-up"), "{said}");
    s.stop();
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let p = entry.unwrap().path();
        if p.is_file() {
            let bytes = std::fs::read(&p).unwrap();
            for secret in [&b"body-made-up"[..], b"value-made-up"] {
                assert!(!bytes.windows(secret.len()).any(|w| w == secret));
            }
        }
    }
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
    use opnterm_core::model::CredentialChoice;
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
fn an_old_apps_off_switch_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me) = server(dir.path(), &[]);
    let m = moved::Moved::new(&s, &a, me);
    let host = m.telnet(&s, &a, line_server());
    let switch = |on: bool| {
        let (st, v) = s.put_auth(
            "/v1/admin/settings",
            &a,
            &json!({"registration_open": true, "require_2fa": false,
                    "server_sessions": {"on": on}}),
        );
        assert_eq!(st, 200, "{v}");
    };
    let count = || running(&s, &a)["sessions"].as_array().unwrap().len();
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!((st, v["status"].as_str()), (200, Some("started")), "{v}");
    // Everyone may use everything (0.7.3): an older app can still send the
    // switch, and it does nothing.
    switch(false);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count(), 1, "still running");
    let (st, v) = start_host(&s, &a, host, json!({}));
    assert_eq!((st, v["status"].as_str()), (200, Some("started")), "{v}");
}

#[test]
fn an_account_that_did_not_switch_over_is_told_to() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, _) = server(dir.path(), &[]);
    let (st, v) = start_host(&s, &a, Uuid::new_v4(), json!({}));
    assert_eq!((st, v["code"].as_str()), (403, Some("not_moved")), "{v}");
    assert_eq!(v["message"], opnterm_proto::hub::NOT_MOVED);
}
