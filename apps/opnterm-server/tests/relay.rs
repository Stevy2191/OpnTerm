// SPDX-License-Identifier: AGPL-3.0-or-later
//! The web client's connection relay: tickets, address rules, limits, the
//! WebSocket pipe and the admin's log.
mod common;

use common::*;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const TICKET: &str = "/v1/relay/ticket";

fn bundle(dir: &std::path::Path) {
    std::fs::write(dir.join("index.html"), "<!doctype html><title>t</title>").unwrap();
}

/// A server with the web client on, and the admin's access token.
fn server(dir: &std::path::Path, web: &std::path::Path, env: &[(&str, &str)]) -> (Server, String) {
    bundle(web);
    let mut all = vec![("OPNTERM_WEB_DIR", web.to_str().unwrap())];
    all.extend_from_slice(env);
    let (s, _admin, reg) = with_admin_env(dir, &all);
    let a = access(&reg);
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": true, "require_2fa": false, "web_client": true}),
    );
    assert_eq!(st, 200, "{v}");
    (s, a)
}

/// Echoes every byte back, for each connection, until it closes.
fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { break };
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match c.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if c.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    port
}

fn ticket(s: &Server, a: &str, host: &str, port: u16, protocol: &str) -> (u16, Value) {
    s.post_auth(
        TICKET,
        a,
        &json!({"host": host, "port": port, "protocol": protocol}),
    )
}

type Ws = WebSocket<TcpStream>;

fn open_ws(s: &Server, ticket: &str, origin: Option<&str>) -> Result<Ws, tungstenite::Error> {
    let url = format!(
        "{}/v1/relay?ticket={ticket}",
        s.base.replace("http://", "ws://")
    );
    let mut req = url.into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse().unwrap());
    }
    let addr = s.base.trim_start_matches("http://").to_string();
    let tcp = TcpStream::connect(addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    match tungstenite::client(req, tcp) {
        Ok((ws, _)) => Ok(ws),
        Err(tungstenite::HandshakeError::Failure(e)) => Err(e),
        Err(tungstenite::HandshakeError::Interrupted(_)) => panic!("interrupted handshake"),
    }
}

/// The next message that is not a ping or pong.
fn next(ws: &mut Ws) -> Message {
    loop {
        match ws.read() {
            Ok(Message::Ping(_) | Message::Pong(_)) => continue,
            Ok(m) => return m,
            Err(e) => panic!("read: {e}"),
        }
    }
}

fn close_of(m: Message) -> (u16, String) {
    match m {
        Message::Close(Some(f)) => (u16::from(f.code), f.reason.to_string()),
        other => panic!("expected a close, got {other:?}"),
    }
}

#[test]
fn tickets_need_the_web_client_a_session_and_an_allowed_target() {
    let dir = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    bundle(web.path());
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[("OPNTERM_WEB_DIR", web.path().to_str().unwrap())],
    );
    let a = access(&reg);

    // Signed out.
    let (st, v) = s.post(
        TICKET,
        &json!({"host": "10.0.0.1", "port": 22, "protocol": "ssh"}),
    );
    assert_eq!(st, 401, "{v}");
    // The web client is on for a new server; turned off, no tickets.
    let (st, _) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false, "web_client": false}),
    );
    assert_eq!(st, 200);
    let (st, v) = ticket(&s, &a, "10.0.0.1", 22, "ssh");
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );
    let (st, _) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false, "web_client": true}),
    );
    assert_eq!(st, 200);

    // Built-in refusals: the server itself, link-local metadata.
    for host in [
        "127.0.0.1",
        "localhost",
        "169.254.169.254",
        "::1",
        "[::ffff:127.0.0.1]",
    ] {
        let (st, v) = ticket(&s, &a, host, 22, "ssh");
        assert_eq!(
            (st, v["code"].as_str()),
            (403, Some("relay_refused")),
            "{host}: {v}"
        );
    }
    let (_, v) = ticket(&s, &a, "127.0.0.1", 22, "ssh");
    assert!(
        v["message"].as_str().unwrap().contains("the server itself"),
        "{v}"
    );
    // Nonsense.
    for (host, port, proto) in [("a b", 22, "ssh"), ("", 22, "ssh")] {
        let (st, _) = ticket(&s, &a, host, port, proto);
        assert_eq!(st, 400, "{host}");
    }
    let (st, v) = ticket(&s, &a, "10.0.0.1", 0, "ssh");
    assert_eq!(st, 403, "{v}");
    let (st, v) = ticket(&s, &a, "10.0.0.1", 22, "rdp");
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );
    let (st, v) = ticket(&s, &a, "no-such-host.invalid", 22, "ssh");
    assert_eq!(st, 403, "{v}");
    assert!(
        v["message"].as_str().unwrap().contains("could not find"),
        "{v}"
    );
    // An allowed address gets a ticket (nothing is connected yet).
    let (st, v) = ticket(&s, &a, "192.0.2.10", 22, "ssh");
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["expires_in"], json!(30));
    assert!(v["ticket"].as_str().unwrap().len() >= 40);

    // Refusals are in the admin's log, with what was asked.
    let (st, log) = s.get_auth("/v1/admin/relay-log", &a);
    assert_eq!(st, 200, "{log}");
    let entries = log["entries"].as_array().unwrap();
    assert!(
        entries.iter().any(|e| e["host"] == "169.254.169.254"
            && e["outcome"].as_str().unwrap().starts_with("refused"))
    );
}

#[test]
fn bytes_pass_through_and_tickets_work_once() {
    let dir = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    let (s, a) = server(
        dir.path(),
        web.path(),
        &[
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
            ("OPNTERM_RELAY_TELNET", "false"),
        ],
    );
    let port = echo_server();

    // Admin rules: Telnet off.
    let (st, v) = ticket(&s, &a, "127.0.0.1", port, "telnet");
    assert_eq!(st, 403, "{v}");
    assert!(v["message"].as_str().unwrap().contains("Telnet"), "{v}");
    // Allowed by name, though built in; another loopback address is not.
    let (st, _) = ticket(&s, &a, "127.0.0.2", port, "ssh");
    assert_eq!(st, 403);

    let (st, v) = ticket(&s, &a, "127.0.0.1", port, "ssh");
    assert_eq!(st, 200, "{v}");
    let t = v["ticket"].as_str().unwrap().to_string();

    // Another site's page can't use it.
    let e = open_ws(&s, &t, Some("https://evil.example")).err().unwrap();
    assert!(
        matches!(e, tungstenite::Error::Http(ref r) if r.status() == 403),
        "{e:?}"
    );

    let mut ws = open_ws(&s, &t, Some("http://localhost")).unwrap();
    let hello = next(&mut ws);
    let Message::Text(hello) = hello else {
        panic!("expected the connected message, got {hello:?}")
    };
    let hello: Value = serde_json::from_str(&hello).unwrap();
    assert_eq!(hello["address"], json!(format!("127.0.0.1:{port}")));
    ws.send(Message::Binary(b"ssh bytes \x00\xff".to_vec().into()))
        .unwrap();
    let mut got = Vec::new();
    while got.len() < 12 {
        match next(&mut ws) {
            Message::Binary(b) => got.extend_from_slice(&b),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(got, b"ssh bytes \x00\xff");
    ws.close(None).unwrap();
    while ws.read().is_ok() {}

    // Used: the same ticket is refused, with the reason.
    let mut ws = open_ws(&s, &t, None).unwrap();
    let (code, reason) = close_of(next(&mut ws));
    assert_eq!(code, 4001);
    assert!(reason.contains("not valid"), "{reason}");

    // Nothing listens: the connection fails with the reason.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = closed.local_addr().unwrap().port();
    drop(closed);
    let (_, v) = ticket(&s, &a, "127.0.0.1", dead, "ssh");
    let mut ws = open_ws(&s, v["ticket"].as_str().unwrap(), None).unwrap();
    let (code, reason) = close_of(next(&mut ws));
    assert_eq!(code, 4000);
    assert!(reason.contains("refused"), "{reason}");

    // The log: metadata only, newest first.
    let (_, log) = s.get_auth("/v1/admin/relay-log", &a);
    let e = &log["entries"].as_array().unwrap();
    let ok = e
        .iter()
        .find(|e| e["port"] == json!(port) && e["bytes_up"] == json!(12))
        .unwrap_or_else(|| panic!("{log}"));
    assert_eq!(ok["bytes_down"], json!(12));
    assert_eq!(ok["address"], json!("127.0.0.1"));
    assert_eq!(ok["protocol"], json!("ssh"));
    assert_eq!(ok["email"], json!("admin@example.com"));
    assert_eq!(ok["outcome"], json!("closed by the browser"));
    assert!(ok["ended_at"].as_i64().unwrap() >= ok["started_at"].as_i64().unwrap());
    assert!(
        e.iter()
            .any(|e| e["port"] == json!(dead) && e["outcome"].as_str().unwrap().contains("refused"))
    );
}

#[test]
fn limits_and_who_may_read_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    let (s, a) = server(
        dir.path(),
        web.path(),
        &[
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1"),
            ("OPNTERM_RELAY_MAX_PER_USER", "1"),
            ("OPNTERM_RELAY_PORTS", "1-1023"),
        ],
    );
    let port = echo_server();
    // The echo server's port is above 1023.
    let (st, v) = ticket(&s, &a, "127.0.0.1", port, "ssh");
    assert_eq!(st, 403, "{v}");
    assert!(v["message"].as_str().unwrap().contains("port"), "{v}");
    s.stop();

    let dir = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    let (s, a) = server(
        dir.path(),
        web.path(),
        &[
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1"),
            ("OPNTERM_RELAY_MAX_PER_USER", "1"),
        ],
    );
    let (_, v) = ticket(&s, &a, "127.0.0.1", port, "ssh");
    let mut first = open_ws(&s, v["ticket"].as_str().unwrap(), None).unwrap();
    assert!(matches!(next(&mut first), Message::Text(_)));
    // One open: a second is refused, at the ticket.
    let (st, v) = ticket(&s, &a, "127.0.0.1", port, "ssh");
    assert_eq!((st, v["code"].as_str()), (429, Some("relay_busy")), "{v}");
    first.close(None).unwrap();
    while first.read().is_ok() {}
    // Closed: room again (the slot is given back as the pipe ends).
    let mut ok = false;
    for _ in 0..50 {
        if ticket(&s, &a, "127.0.0.1", port, "ssh").0 == 200 {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(ok);

    // Only admins read the log.
    let user = Account::new("user@example.com");
    let (st, v) = s.post("/v1/register", &user.register_body(None, None));
    assert_eq!(st, 200, "{v}");
    let (st, _) = s.get_auth("/v1/admin/relay-log", &access(&v));
    assert_eq!(st, 403);
    // Each account has its own limit.
    let (st, v) = ticket(&s, &access(&v), "127.0.0.1", port, "ssh");
    assert_eq!(st, 200, "{v}");
}
