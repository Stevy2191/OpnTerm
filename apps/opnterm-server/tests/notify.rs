// SPDX-License-Identifier: AGPL-3.0-or-later
//! Notifications (#111) against the real `opnterm-server` binary and a
//! pretend ntfy server.
mod common;

use common::*;
use opnterm_proto::notify::PRIVATE_TITLE;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN: &str = "tk_pretendsecret0123456789";

/// One request the pretend ntfy server got.
#[derive(Clone, Debug)]
struct Got {
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

/// A pretend ntfy server: takes every POST, answers `status`.
struct Ntfy {
    url: String,
    got: Arc<Mutex<Vec<Got>>>,
    status: Arc<AtomicU16>,
}

impl Ntfy {
    fn start() -> Ntfy {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let got = Arc::new(Mutex::new(Vec::new()));
        let status = Arc::new(AtomicU16::new(200));
        let (g, st) = (got.clone(), status.clone());
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut conn) = conn else { continue };
                let mut r = BufReader::new(conn.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    continue;
                }
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let mut headers = HashMap::new();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.insert(k.trim().to_lowercase(), v.trim().to_string());
                    }
                }
                let len: usize = headers
                    .get("content-length")
                    .and_then(|l| l.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0; len];
                let _ = r.read_exact(&mut body);
                g.lock().unwrap().push(Got {
                    path,
                    headers,
                    body: String::from_utf8_lossy(&body).into_owned(),
                });
                let code = st.load(Ordering::SeqCst);
                let _ = write!(
                    conn,
                    "HTTP/1.1 {code} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
            }
        });
        Ntfy { url, got, status }
    }

    fn all(&self) -> Vec<Got> {
        self.got.lock().unwrap().clone()
    }

    /// Waits for the `n`th request (counting from 1).
    fn wait(&self, n: usize) -> Got {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(g) = self.all().get(n - 1) {
                return g.clone();
            }
            assert!(Instant::now() < end, "ntfy got {:?}", self.all());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn admin(dir: &Path) -> (Server, Account, String) {
    let (s, a, v) = with_admin(dir);
    (s, a, access(&v))
}

fn settings(s: &Server, at: &str) -> Value {
    let (st, v) = s.get_auth("/v1/notify/settings", at);
    assert_eq!(st, 200, "{v}");
    v
}

fn push_on(s: &Server, at: &str, url: &str) {
    let (st, v) = s.put_auth(
        "/v1/admin/push",
        at,
        &json!({"on": true, "url": url, "auth": "token", "secret": TOKEN}),
    );
    assert_eq!(st, 200, "{v}");
}

fn notices(s: &Server, at: &str) -> Vec<Value> {
    let (st, v) = s.get_auth("/v1/notices", at);
    assert_eq!(st, 200, "{v}");
    v["notices"].as_array().unwrap().clone()
}

#[test]
fn a_user_gets_a_random_topic_and_keeps_their_choices() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _, a) = admin(dir.path());
    let v = settings(&s, &a);
    let topic = v["topic"].as_str().unwrap().to_string();
    assert!(
        topic.starts_with("opnterm-") && topic.len() >= 32,
        "{topic}"
    );
    assert_eq!(v["push_on"], false);
    assert_eq!(v["server_url"], "https://ntfy.sh");
    let kinds: Vec<&str> = v["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"host_alert") && kinds.contains(&"sign_in"));
    assert!(!kinds.contains(&"host_ok"), "off until chosen");
    // The same topic next time.
    assert_eq!(settings(&s, &a)["topic"], topic.as_str());

    let (st, _) = s.put_auth(
        "/v1/notify/settings",
        &a,
        &json!({"topic": "short", "kinds": [], "private": false}),
    );
    assert_eq!(st, 400);
    let (st, v) = s.put_auth(
        "/v1/notify/settings",
        &a,
        &json!({"topic": "my-own-topic-1234", "kinds": ["host_ok", "test", "weather"],
                "private": true}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["topic"], "my-own-topic-1234");
    assert_eq!(
        v["kinds"],
        json!(["host_ok"]),
        "only choosable kinds are kept"
    );
    assert_eq!(v["private"], true);
}

#[test]
fn only_an_admin_sets_push_and_the_secret_never_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _, a) = admin(dir.path());
    set_setting(dir.path(), "registration_open", "true");
    let (st, v) = s.post(
        "/v1/register",
        &Account::new("u@example.com").register_body(None, None),
    );
    assert_eq!(st, 200, "{v}");
    let user = access(&v);
    let (st, _) = s.get_auth("/v1/admin/push", &user);
    assert_eq!(st, 403);

    for bad in ["ftp://ntfy.sh", "https://user:pw@ntfy.sh", "ntfy.sh"] {
        let (st, _) = s.put_auth("/v1/admin/push", &a, &json!({"on": true, "url": bad}));
        assert_eq!(st, 400, "{bad}");
    }
    push_on(&s, &a, "https://ntfy.example.org/");
    let (st, v) = s.get_auth("/v1/admin/push", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["url"], "https://ntfy.example.org");
    assert_eq!(v["has_secret"], true);
    assert!(v.get("secret").is_none(), "{v}");
    assert!(!v.to_string().contains(TOKEN));

    // Sealed at rest.
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    let stored: String = c
        .query_row(
            "SELECT value FROM settings WHERE key = 'push_secret'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!stored.contains(TOKEN));

    // Saving again without a secret keeps it; no sign-in drops it.
    let (_, v) = s.put_auth(
        "/v1/admin/push",
        &a,
        &json!({"on": true, "url": "https://ntfy.example.org", "auth": "token"}),
    );
    assert_eq!(v["has_secret"], true);
    let (_, v) = s.put_auth(
        "/v1/admin/push",
        &a,
        &json!({"on": false, "url": "https://ntfy.example.org", "auth": "none"}),
    );
    assert_eq!(v["has_secret"], false);
    // Users see that push is off and where it would go.
    assert_eq!(settings(&s, &user)["push_on"], false);
}

#[test]
fn a_sign_in_is_pushed_to_the_topic_and_kept_in_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let ntfy = Ntfy::start();
    let (s, acct, a) = admin(dir.path());
    push_on(&s, &a, &ntfy.url);
    let topic = settings(&s, &a)["topic"].as_str().unwrap().to_string();

    let (st, v) = s.post("/v1/login", &acct.login_body());
    assert_eq!(st, 200, "{v}");
    let a = access(&v);
    let g = ntfy.wait(1);
    assert_eq!(g.path, format!("/{topic}"));
    assert_eq!(g.headers["authorization"], format!("Bearer {TOKEN}"));
    assert_eq!(g.headers["title"], "OpnTerm");
    assert_eq!(g.headers["priority"], "3");
    assert_eq!(g.headers["tags"], "lock");
    assert_eq!(g.headers["click"], "opnterm://account");
    assert!(
        g.body.contains("New sign-in") && g.body.contains("Test Mac"),
        "{}",
        g.body
    );

    let log = notices(&s, &a);
    assert_eq!(log[0]["kind"], "sign_in", "{log:?}");
    let at = log[0]["at"].as_i64().unwrap();
    // From `at` on: the same one again (the apps skip ids they have).
    let (_, v) = s.get_auth(&format!("/v1/notices?after={at}"), &a);
    assert_eq!(v["notices"], json!([log[0]]));
    let (_, v) = s.get_auth(&format!("/v1/notices?after={}", at + 1), &a);
    assert_eq!(v["notices"], json!([]));

    // Privacy mode: only the bare sentence goes out.
    let mut me = settings(&s, &a);
    me["private"] = json!(true);
    let (st, _) = s.put_auth("/v1/notify/settings", &a, &me);
    assert_eq!(st, 200);
    let (st, v) = s.post_auth("/v1/notify/test", &a, &json!({}));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["pushed"], true, "{v}");
    let g = ntfy.wait(2);
    assert_eq!(g.body, PRIVATE_TITLE);
    assert_eq!(g.headers["click"], "opnterm://notices");

    // A kind turned off is kept in the log but not pushed.
    me["kinds"] = json!(["host_alert"]);
    s.put_auth("/v1/notify/settings", &a, &me);
    let (st, v) = s.post("/v1/login", &acct.login_body());
    assert_eq!(st, 200, "{v}");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(ntfy.all().len(), 2, "{:?}", ntfy.all());
    let log = notices(&s, &access(&v));
    assert_eq!(
        log.iter().filter(|n| n["kind"] == "sign_in").count(),
        2,
        "{log:?}"
    );

    // The token is never in the server's output.
    assert!(!s.output().iter().any(|l| l.contains(TOKEN)));
}

#[test]
fn send_test_says_why_it_failed() {
    let dir = tempfile::tempdir().unwrap();
    let ntfy = Ntfy::start();
    let (s, _, a) = admin(dir.path());
    let (_, v) = s.post_auth("/v1/notify/test", &a, &json!({}));
    assert_eq!(v["pushed"], false);
    assert_eq!(v["error"], "Push with ntfy is off on this server.");

    push_on(&s, &a, &ntfy.url);
    ntfy.status.store(403, Ordering::SeqCst);
    let (_, v) = s.post_auth("/v1/notify/test", &a, &json!({}));
    assert_eq!(v["pushed"], false);
    assert_eq!(v["error"], "The ntfy server refused the token or password.");

    // Nothing listening.
    let gone = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", gone.local_addr().unwrap());
    drop(gone);
    push_on(&s, &a, &url);
    let (_, v) = s.post_auth("/v1/notify/test", &a, &json!({}));
    assert_eq!(v["pushed"], false);
    assert_eq!(v["error"], "The server could not reach the ntfy server.");
}

#[test]
fn unified_push_goes_only_to_the_ntfy_server() {
    let dir = tempfile::tempdir().unwrap();
    let ntfy = Ntfy::start();
    let (s, _, a) = admin(dir.path());
    push_on(&s, &a, &ntfy.url);
    let mut me = settings(&s, &a);
    me["unified_push"] = json!("https://elsewhere.example/up123");
    let (st, _) = s.put_auth("/v1/notify/settings", &a, &me);
    assert_eq!(st, 400);
    me["unified_push"] = json!(format!("{}/upAbC123?up=1", ntfy.url));
    let (st, v) = s.put_auth("/v1/notify/settings", &a, &me);
    assert_eq!(st, 200, "{v}");

    let (_, v) = s.post_auth("/v1/notify/test", &a, &json!({}));
    assert_eq!(v["pushed"], true, "{v}");
    ntfy.wait(2);
    let all = ntfy.all();
    let up = all
        .iter()
        .find(|g| g.path.starts_with("/upAbC123"))
        .unwrap();
    let body: Value = serde_json::from_str(&up.body).unwrap();
    assert_eq!(body["kind"], "test");
    assert_eq!(body["link"], "opnterm://notices");

    // Removed with "".
    me["unified_push"] = json!("");
    let (_, v) = s.put_auth("/v1/notify/settings", &a, &me);
    assert!(v.get("unified_push").is_none_or(Value::is_null), "{v}");
}
