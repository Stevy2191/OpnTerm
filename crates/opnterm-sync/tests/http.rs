// SPDX-License-Identifier: GPL-3.0-or-later
//! `HttpTransport` against a tiny local HTTP listener that records what
//! arrives on the wire.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use opnterm_proto::paths;
use opnterm_sync::*;
use serde_json::json;

struct Seen {
    request_line: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Serves `responses` in order (status line + extra headers + body), one
/// connection each, and reports each request.
fn serve(responses: Vec<(&'static str, &'static str, String)>) -> (String, mpsc::Receiver<Seen>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for (status, extra, body) in responses {
            let (mut s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut request_line = String::new();
            r.read_line(&mut request_line).unwrap();
            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let line = line.trim_end().to_string();
                if line.is_empty() {
                    break;
                }
                let (k, v) = line.split_once(':').unwrap();
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
            let len = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, v)| v.parse().unwrap());
            let mut buf = vec![0; len];
            r.read_exact(&mut buf).unwrap();
            let _ = tx.send(Seen {
                request_line: request_line.trim_end().into(),
                headers,
                body: String::from_utf8(buf).unwrap(),
            });
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
                body.len()
            );
            s.write_all(resp.as_bytes()).unwrap();
        }
    });
    (base, rx)
}

fn transport(base: &str) -> HttpTransport {
    HttpTransport::new(&ServerAddress::parse(base).unwrap(), false).unwrap()
}

const INFO: &str = r#"{"server_version":"0.3.0","api_version": 3,"registration_open":false,"setup_needed":true,"require_2fa":false}"#;

#[tokio::test]
async fn version_header_on_v1_calls_but_not_info() {
    let (base, rx) = serve(vec![
        ("200 OK", "", INFO.into()),
        (
            "200 OK",
            "",
            r#"{"salt":"BwcHBwcHBwcHBwcHBwcHBw","kdf":{"m_kib":64,"t":1,"p":1}}"#.into(),
        ),
    ]);
    let c = ServerClient::new(transport(&base));
    check_server(&c).await.unwrap();
    let info = rx.recv().unwrap();
    assert_eq!(info.request_line, "GET /v1/info HTTP/1.1");
    assert_eq!(info.header("OpnTerm-Api"), None);
    assert_eq!(info.header("User-Agent"), Some(USER_AGENT));
    assert!(USER_AGENT.starts_with("OpnTerm/"));

    c.prelogin("me@example.com").await.unwrap();
    let pre = rx.recv().unwrap();
    assert_eq!(pre.request_line, "POST /v1/prelogin HTTP/1.1");
    assert_eq!(pre.header("OpnTerm-Api"), Some("3"));
    assert_eq!(pre.header("Authorization"), None);
    let body: serde_json::Value = serde_json::from_str(&pre.body).unwrap();
    assert_eq!(body, json!({"email": "me@example.com"}));
}

#[tokio::test]
async fn bearer_is_sent_as_authorization() {
    let (base, rx) = serve(vec![(
        "200 OK",
        "",
        r#"{"vault_header":"AA","salt":"AA","kdf":{"m_kib":64,"t":1,"p":1}}"#.into(),
    )]);
    let c = ServerClient::new(transport(&base));
    c.vault("tok-123").await.unwrap();
    let r = rx.recv().unwrap();
    assert_eq!(r.header("Authorization"), Some("Bearer tok-123"));
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let (base, rx) = serve(vec![(
        "307 Temporary Redirect",
        "Location: http://127.0.0.1:9/v1/prelogin\r\n",
        String::new(),
    )]);
    let c = ServerClient::new(transport(&base));
    let e = c.prelogin("me@example.com").await.unwrap_err();
    assert!(matches!(e, SyncError::Protocol(_)), "{e:?}");
    rx.recv().unwrap();
    assert!(rx.try_recv().is_err(), "no second request");
}

#[tokio::test]
async fn gateway_errors_are_network_errors() {
    let (base, _rx) = serve(vec![(
        "502 Bad Gateway",
        "Content-Type: text/html\r\n",
        "<html>bad gateway</html>".into(),
    )]);
    let c = ServerClient::new(transport(&base));
    let e = check_server(&c).await.unwrap_err();
    assert!(matches!(e, SyncError::Network(_)), "{e:?}");
}

#[tokio::test]
async fn api_errors_are_parsed() {
    let (base, _rx) = serve(vec![(
        "429 Too Many Requests",
        "",
        r#"{"code":"rate_limited","message":"slow","retry_after":42}"#.into(),
    )]);
    let c = ServerClient::new(transport(&base));
    let e = c.prelogin("me@example.com").await.unwrap_err();
    assert_eq!(
        e.user_message(),
        "Too many attempts. Try again in 42 seconds."
    );
}

#[tokio::test]
async fn unreachable_server_is_a_network_error() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let c = ServerClient::new(transport(&format!("http://127.0.0.1:{port}")));
    let e = check_server(&c).await.unwrap_err();
    assert!(matches!(e, SyncError::Network(_)), "{e:?}");
}

#[test]
fn plain_http_needs_confirmation_and_never_to_the_internet() {
    let lan = ServerAddress::parse("http://192.168.1.20:8740").unwrap();
    assert_eq!(lan.security(), UrlSecurity::PlainHttp);
    assert!(HttpTransport::new(&lan, false).is_err());
    assert!(HttpTransport::new(&lan, true).is_ok());
    let public = ServerAddress::parse("http://opnterm.example.net").unwrap();
    assert_eq!(
        HttpTransport::new(&public, true).unwrap_err(),
        SyncError::BadUrl
    );
    let tls = ServerAddress::parse("opnterm.example.net").unwrap();
    assert!(HttpTransport::new(&tls, false).is_ok());
    let local = ServerAddress::parse("http://localhost:8740").unwrap();
    assert!(HttpTransport::new(&local, false).is_ok());
    // Not used by these tests, but the path is what the server serves.
    assert_eq!(paths::INFO, "/v1/info");
}

#[tokio::test]
async fn https_to_a_plain_http_server_says_so() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = l.accept() {
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let c = ServerClient::new(transport(&format!("https://127.0.0.1:{port}")));
    let e = check_server(&c).await.unwrap_err();
    assert_eq!(
        e,
        SyncError::Network("the server does not answer over HTTPS at this address".into())
    );
}
