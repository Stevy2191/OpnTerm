// SPDX-License-Identifier: AGPL-3.0-or-later
//! The browser client's files at `/app/`: the server's own web page, always
//! served (first set-up happens there), with strict headers and safe paths.
//! The admin's `web_client` setting was the "Browser terminals" switch: it
//! no longer hides the page.
mod common;

use common::*;
use reqwest::blocking::{Client, Response};
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use std::time::Duration;

const SETTINGS: &str = "/v1/admin/settings";

fn bundle(dir: &std::path::Path) {
    std::fs::create_dir_all(dir.join("pkg")).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html><title>t</title>").unwrap();
    std::fs::write(dir.join("main.js"), "export {};").unwrap();
    std::fs::write(dir.join("pkg/app_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();
    std::fs::write(dir.join(".secret"), "no").unwrap();
}

fn client() -> Client {
    Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap()
}

fn get(s: &Server, path: &str) -> Response {
    client().get(format!("{}{path}", s.base)).send().unwrap()
}

fn header<'a>(r: &'a Response, name: &str) -> &'a str {
    r.headers()
        .get(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .to_str()
        .unwrap()
}

fn set(s: &Server, a: &str, body: Value) -> Value {
    let (st, v) = s.put_auth(SETTINGS, a, &body);
    assert_eq!(st, 200, "{v}");
    v
}

#[test]
fn web_page_is_served_whatever_the_switch_says() {
    let dir = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    bundle(web.path());
    let web_dir = web.path().to_str().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[("OPNTERM_WEB_DIR", web_dir)]);
    let a = access(&reg);

    // Browser terminals are on for a new server; turned off, the page is
    // there anyway.
    let (st, v) = s.get_auth(SETTINGS, &a);
    assert_eq!(st, 200);
    assert_eq!(v["web_client"], json!(true));
    let v = set(
        &s,
        &a,
        json!({"registration_open": false, "require_2fa": false, "web_client": false}),
    );
    // The old switch: always on now.
    assert_eq!(v["web_client"], json!(true));
    assert_eq!(get(&s, "/app/").status().as_u16(), 200);
    assert_eq!(get(&s, "/app/main.js").status().as_u16(), 200);

    // The server's address leads to the page (relative, for path prefixes).
    let r = get(&s, "/");
    assert_eq!(r.status().as_u16(), 303);
    assert_eq!(header(&r, "location"), "app/");

    let v = set(
        &s,
        &a,
        json!({"registration_open": false, "require_2fa": false, "web_client": true}),
    );
    assert_eq!(v["web_client"], json!(true));

    let r = get(&s, "/app");
    assert_eq!(r.status().as_u16(), 308);
    assert_eq!(header(&r, "location"), "/app/");

    let r = get(&s, "/app/");
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(header(&r, "content-type"), "text/html; charset=utf-8");
    let csp = header(&r, "content-security-policy");
    for want in [
        "default-src 'self'",
        "script-src 'self' 'wasm-unsafe-eval'",
        "frame-ancestors 'none'",
        "object-src 'none'",
    ] {
        assert!(csp.contains(want), "{csp}");
    }
    assert!(!csp.contains("unsafe-inline") && !csp.contains("'unsafe-eval'"));
    assert_eq!(header(&r, "x-content-type-options"), "nosniff");
    assert_eq!(header(&r, "x-frame-options"), "DENY");
    assert_eq!(header(&r, "referrer-policy"), "no-referrer");
    assert_eq!(header(&r, "cross-origin-opener-policy"), "same-origin");
    assert_eq!(header(&r, "cache-control"), "no-cache");
    let etag = header(&r, "etag").to_string();
    assert_eq!(r.text().unwrap(), "<!doctype html><title>t</title>");

    // Revalidation with the ETag.
    let r = client()
        .get(format!("{}/app/", s.base))
        .header("if-none-match", &etag)
        .send()
        .unwrap();
    assert_eq!(r.status().as_u16(), 304);

    let r = get(&s, "/app/pkg/app_bg.wasm");
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(header(&r, "content-type"), "application/wasm");
    let r = get(&s, "/app/main.js");
    assert_eq!(header(&r, "content-type"), "text/javascript; charset=utf-8");

    // Nothing outside plain file names inside the folder.
    for bad in [
        "/app/.secret",
        "/app/missing.js",
        "/app/pkg",
        "/app/pkg/",
        "/app/%2e%2e/%2e%2e/etc/passwd",
        "/app/pkg/..%2f..%2fetc%2fpasswd",
    ] {
        assert_eq!(get(&s, bad).status().as_u16(), 404, "{bad}");
    }

    // An app that predates the web client leaves it as it is.
    let v = set(
        &s,
        &a,
        json!({"registration_open": true, "require_2fa": false}),
    );
    assert_eq!(v["web_client"], json!(true));
    assert_eq!(get(&s, "/app/").status().as_u16(), 200);

    // Off again: still served.
    set(
        &s,
        &a,
        json!({"registration_open": true, "require_2fa": false, "web_client": false}),
    );
    assert_eq!(get(&s, "/app/").status().as_u16(), 200);

    // The settings need an admin.
    let r = client()
        .get(format!("{}{SETTINGS}", s.base))
        .send()
        .unwrap();
    assert_ne!(r.status().as_u16(), 200);
}

#[test]
fn no_files_means_a_page_that_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[("OPNTERM_WEB_DIR", empty.path().to_str().unwrap())],
    );
    let a = access(&reg);
    let (_, v) = s.get_auth(SETTINGS, &a);
    assert!(v.get("web_client").is_none(), "{v}");
    let v = set(
        &s,
        &a,
        json!({"registration_open": false, "require_2fa": false, "web_client": true}),
    );
    assert!(v.get("web_client").is_none(), "{v}");
    let r = get(&s, "/app/");
    assert_eq!(r.status().as_u16(), 200);
    assert!(r.text().unwrap().contains("without its web page files"));
    assert_eq!(get(&s, "/app/main.js").status().as_u16(), 404);
    assert_eq!(get(&s, "/app").status().as_u16(), 308);
}

/// The older setup and invite pages link to the web page, the token after
/// `#` (never sent to the server).
#[test]
fn setup_page_links_to_the_browser() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let tok = s.setup_token.clone().expect("setup link printed");
    let r = get(&s, &format!("/setup/{tok}"));
    assert_eq!(r.status().as_u16(), 200);
    let body = r.text().unwrap();
    assert!(
        body.contains(&format!("http://localhost/app/#setup={tok}")),
        "{body}"
    );
    assert!(
        body.contains(&format!("http://localhost/setup/{tok}")),
        "{body}"
    );
}
