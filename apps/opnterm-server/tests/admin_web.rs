// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the admin area on the server's web page added: resetting someone's
//! two-factor (which also signs them out everywhere) and the opt-in update
//! notice (both refuse anyone but an admin), and the "Browser terminals"
//! switch, which stops only the relay.
mod common;

use common::*;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;

fn user(s: &Server, dir: &std::path::Path, email: &str) -> (Account, Value) {
    set_setting(dir, "registration_open", "true");
    let b = Account::new(email);
    let (st, v) = s.post("/v1/register", &b.register_body(None, None));
    assert_eq!(st, 200, "{v}");
    set_setting(dir, "registration_open", "false");
    (b, v)
}

#[test]
fn admin_resets_two_factor_and_signs_the_account_out() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let admin_id = reg["user"]["id"].as_str().unwrap().to_string();
    let (b, breg) = user(&s, dir.path(), "user@example.com");
    let bt = access(&breg);
    let id = breg["user"]["id"].as_str().unwrap().to_string();

    // Two-factor on for the user.
    let (st, setup) = s.post_auth(
        "/v1/account/totp/setup",
        &bt,
        &json!({"current_auth_key": b64(&b.auth_key)}),
    );
    assert_eq!(st, 200, "{setup}");
    let mut app = Authenticator::from_setup(&setup);
    let (st, v) = s.post_auth(
        "/v1/account/totp/confirm",
        &bt,
        &json!({"code": app.code()}),
    );
    assert_eq!(st, 200, "{v}");
    let (_, v) = s.post("/v1/login", &b.login_body());
    assert_eq!(v["status"], "totp_required", "{v}");
    // Signing in again with a code gives a second session.
    let (st, v) = s.post(
        "/v1/login/totp",
        &json!({"challenge": v["challenge"], "code": app.code()}),
    );
    assert_eq!(st, 200, "{v}");
    let bt2 = access(&v);

    let path = |id: &str| format!("/v1/admin/users/{id}/reset-2fa");
    // Not by the user, not for the admin's own account, not for nobody.
    assert_eq!(s.post_auth(&path(&id), &bt, &json!({})).0, 403);
    assert_eq!(s.post_auth(&path(&admin_id), &a, &json!({})).0, 400);
    assert_eq!(
        s.post_auth(&path(&uuid::Uuid::new_v4().to_string()), &a, &json!({}))
            .0,
        404
    );
    assert_eq!(s.post_auth(&path("nonsense"), &a, &json!({})).0, 404);

    let (st, v) = s.post_auth(&path(&id), &a, &json!({}));
    assert_eq!(st, 200, "{v}");
    // Signed out everywhere.
    for t in [&bt, &bt2] {
        assert_eq!(s.get_auth("/v1/account/preferences", t).0, 401);
    }
    // Signs in with the password alone; the list shows two-factor off.
    let (st, v) = s.post("/v1/login", &b.login_body());
    assert_eq!(st, 200, "{v}");
    assert!(v.get("access_token").is_some(), "{v}");
    let (_, users) = s.get_auth("/v1/admin/users", &a);
    let row = users["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["id"] == json!(id))
        .unwrap()
        .clone();
    assert_eq!(row["totp_enabled"], json!(false));
    // Logged, without the account's address.
    let out = s.output().join("\n");
    assert!(out.contains("two-factor reset by an admin"), "{out}");
}

/// Answers every request with `body` (a stand-in for GitHub).
fn fake_github(body: &'static str) -> (String, std::sync::mpsc::Receiver<()>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/releases/latest", l.local_addr().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = c.read(&mut buf);
            let _ = tx.send(());
            let _ = write!(
                c,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, rx)
}

/// A stand-in for a release's download page: `<base>/v999.0.0/<file>`
/// serves the signed image manifest fixtures (signed with a throwaway key,
/// `tests/fixtures/update/test.pub`), anything else 404.
fn fake_downloads() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/download", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            let path = head.split_whitespace().nth(1).unwrap_or("");
            let body: Option<&[u8]> = match path {
                "/download/v999.0.0/server-image.json" => {
                    Some(include_bytes!("fixtures/update/server-image.json"))
                }
                "/download/v999.0.0/server-image.json.minisig" => {
                    Some(include_bytes!("fixtures/update/server-image.json.minisig"))
                }
                _ => None,
            };
            let (status, body) = match body {
                Some(b) => ("200 OK", b),
                None => ("404 Not Found", &b""[..]),
            };
            let _ = write!(
                c,
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = c.write_all(body);
        }
    });
    base
}

const TEST_RELEASE_KEY: &str = include_str!("fixtures/update/test.pub");

#[test]
fn update_notice_only_when_turned_on() {
    let dir = tempfile::tempdir().unwrap();
    let (url, asked) = fake_github(
        r#"{"tag_name":"v999.0.0","html_url":"https://github.com/stevy2191/opnterm/releases/tag/v999.0.0"}"#,
    );
    let (s, _admin, reg) = with_admin_env(dir.path(), &[("OPNTERM_TEST_RELEASES_URL", &url)]);
    let a = access(&reg);
    let (_, breg) = user(&s, dir.path(), "user@example.com");

    // Off by default: the version, and no call out.
    let (st, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["current"], json!(env!("CARGO_PKG_VERSION")));
    assert_eq!(v["check"], json!(false));
    assert!(v.get("latest").is_none(), "{v}");
    assert!(asked.try_recv().is_err(), "asked while the check was off");
    assert_eq!(s.get_auth("/v1/admin/update", &access(&breg)).0, 403);

    let (st, _) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false, "update_check": true}),
    );
    assert_eq!(st, 200);
    let (st, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["latest"], json!("v999.0.0"));
    assert_eq!(v["newer"], json!(true));
    assert!(v["checked_at"].as_i64().is_some());
    assert!(asked.try_recv().is_ok());
    // Once an hour: the second look uses the answer it has.
    let (_, again) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(again["latest"], json!("v999.0.0"));
    assert!(asked.try_recv().is_err(), "asked twice");
}

/// "Check now" asks again, at most every 30 seconds; "Update" only writes a
/// request for the host's updater, only for the newer release found, only
/// when the updater is there, and one at a time.
#[test]
fn update_from_the_web_page() {
    let dir = tempfile::tempdir().unwrap();
    let (url, asked) = fake_github(
        r#"{"tag_name":"v999.0.0","html_url":"https://github.com/stevy2191/opnterm/releases/tag/v999.0.0"}"#,
    );
    let downloads = fake_downloads();
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[
            ("OPNTERM_TEST_RELEASES_URL", &url),
            ("OPNTERM_TEST_DOWNLOAD_BASE", &downloads),
            ("OPNTERM_TEST_RELEASE_KEY", TEST_RELEASE_KEY),
        ],
    );
    let a = access(&reg);
    let (_, breg) = user(&s, dir.path(), "user@example.com");
    let run = |t: &str, v: &str| s.post_auth("/v1/admin/update/run", t, &json!({"version": v}));

    // Nothing found yet, no updater: refused.
    let (_, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(v["can_update"], json!(false), "{v}");
    assert_eq!(run(&a, "999.0.0").0, 400);

    s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false, "update_check": true}),
    );
    s.get_auth("/v1/admin/update", &a);
    assert!(asked.try_recv().is_ok());
    // "Check now" right after: still the answer it has.
    let (_, v) = s.get_auth("/v1/admin/update?refresh=1", &a);
    assert_eq!(v["latest"], json!("v999.0.0"));
    assert!(asked.try_recv().is_err(), "asked within 30 seconds");

    // Without the updater the button is not offered and the request refused.
    assert_eq!(run(&a, "999.0.0").0, 400);
    let upd = dir.path().join("update");
    std::fs::create_dir_all(&upd).unwrap();
    std::fs::write(upd.join("updater"), "systemd\n").unwrap();
    let (_, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(v["can_update"], json!(true), "{v}");

    // Admins only; only the release the check found.
    assert_eq!(run(&access(&breg), "999.0.0").0, 403);
    for wrong in ["998.0.0", "1000.0.0", "nonsense", ""] {
        assert_eq!(run(&a, wrong).0, 400, "{wrong}");
    }
    assert!(!upd.join("request").exists());
    let (st, v) = run(&a, "v999.0.0");
    assert_eq!(st, 200, "{v}");
    let req: Value = serde_json::from_slice(&std::fs::read(upd.join("request")).unwrap()).unwrap();
    assert_eq!(req["version"], json!("999.0.0"));
    // The digest from the signed manifest (#120).
    assert_eq!(
        req["digest"],
        json!("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    // One at a time.
    assert_eq!(run(&a, "999.0.0").0, 429);
    let (_, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(v["update"]["state"], json!("requested"), "{v}");

    // The updater's word, once newer than the request, is what shows.
    let at = req["at"].as_i64().unwrap() + 1;
    std::fs::remove_file(upd.join("request")).unwrap();
    std::fs::write(
        upd.join("status"),
        format!(r#"{{"state":"failed","version":"999.0.0","at":{at},"message":"no space left"}}"#),
    )
    .unwrap();
    let (_, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(v["update"]["state"], json!("failed"), "{v}");
    assert_eq!(v["update"]["message"], json!("no space left"));
    // A failed update may be tried again.
    assert_eq!(run(&a, "999.0.0").0, 200);
}

/// "Go back": offered only when the host says it can, and only to the
/// version it names; the server only writes the request.
#[test]
fn going_back_from_the_web_page() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[]);
    let a = access(&reg);
    let (_, breg) = user(&s, dir.path(), "user@example.com");
    let back =
        |t: &str, v: &str| s.post_auth("/v1/admin/update/rollback", t, &json!({"version": v}));
    let upd = dir.path().join("update");
    std::fs::create_dir_all(&upd).unwrap();
    std::fs::write(
        upd.join("rollback"),
        r#"{"version":"0.6.5","at":1766450000}"#,
    )
    .unwrap();
    // No updater on the host: not offered.
    let (_, v) = s.get_auth("/v1/admin/update", &a);
    assert!(v.get("rollback").is_none(), "{v}");
    assert_eq!(back(&a, "0.6.5").0, 400);
    std::fs::write(upd.join("updater"), "systemd\n").unwrap();
    // Offered whether or not the update check is on.
    let (_, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(
        v["rollback"],
        json!({"version": "0.6.5", "at": 1766450000}),
        "{v}"
    );

    assert_eq!(back(&access(&breg), "0.6.5").0, 403);
    for wrong in ["0.6.4", "", "../0.6.5"] {
        assert_eq!(back(&a, wrong).0, 400, "{wrong}");
    }
    assert!(!upd.join("request").exists());
    assert_eq!(back(&a, "0.6.5").0, 200);
    let req: Value = serde_json::from_slice(&std::fs::read(upd.join("request")).unwrap()).unwrap();
    assert_eq!(req["rollback"], json!("0.6.5"));
    assert!(
        req.get("version").is_none(),
        "an update must not be read into it: {req}"
    );
    let (_, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(v["update"]["state"], json!("going_back"), "{v}");
    assert_eq!(v["update"]["version"], json!("0.6.5"));
    // One thing at a time.
    assert_eq!(back(&a, "0.6.5").0, 429);

    // Back on the version it names already: nothing to offer.
    std::fs::remove_file(upd.join("request")).unwrap();
    let now = env!("CARGO_PKG_VERSION");
    std::fs::write(
        upd.join("rollback"),
        format!(r#"{{"version":"{now}","at":1}}"#),
    )
    .unwrap();
    let (_, v) = s.get_auth("/v1/admin/update", &a);
    assert!(v.get("rollback").is_none(), "{v}");
}

#[test]
fn update_check_failure_is_reported_plainly() {
    let dir = tempfile::tempdir().unwrap();
    // Nothing listens there.
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", free.local_addr().unwrap());
    drop(free);
    let (s, _admin, reg) = with_admin_env(dir.path(), &[("OPNTERM_TEST_RELEASES_URL", &url)]);
    let a = access(&reg);
    s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false, "update_check": true}),
    );
    let (st, v) = s.get_auth("/v1/admin/update", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["problem"], json!("the server could not reach GitHub"));
    assert_eq!(v["newer"], json!(false));
}

/// "Browser terminals" (`web_client`) only stops the relay: the web page
/// is served either way, `/v1/info` says which, and a ticket is refused in
/// plain words while it is off.
#[test]
fn browser_terminals_switch_only_stops_the_relay() {
    let dir = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(
        web.path().join("index.html"),
        "<!doctype html><title>t</title>",
    )
    .unwrap();
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[("OPNTERM_WEB_DIR", web.path().to_str().unwrap())],
    );
    let a = access(&reg);
    let set = |on: bool| {
        let (st, v) = s.put_auth(
            "/v1/admin/settings",
            &a,
            &json!({"registration_open": false, "require_2fa": false, "web_client": on}),
        );
        assert_eq!(st, 200, "{v}");
    };
    let ticket = || {
        s.post_auth(
            "/v1/relay/ticket",
            &a,
            &json!({"host": "127.0.0.1", "port": 22, "protocol": "ssh"}),
        )
    };
    let page = || {
        reqwest::blocking::get(format!("{}/app/", s.base))
            .unwrap()
            .status()
            .as_u16()
    };

    // On for a new server; turned off, the page is there, terminals are not.
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["browser_terminals"], json!(true));
    set(false);
    assert_eq!(s.get("/v1/info").1["browser_terminals"], json!(false));
    assert_eq!(page(), 200);
    let (st, v) = ticket();
    assert_eq!(st, 403, "{v}");
    assert!(
        v.to_string().contains("browser terminals are turned off"),
        "{v}"
    );

    set(true);
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["browser_terminals"], json!(true));
    // Past the switch (the relay may still refuse this address itself).
    let (_, v) = ticket();
    assert!(!v.to_string().contains("turned off"), "{v}");

    set(false);
    assert_eq!(s.get("/v1/info").1["browser_terminals"], json!(false));
    assert_eq!(page(), 200);
}

/// Without the web page's files there are no browser terminals to offer.
#[test]
fn no_browser_terminals_without_the_web_files() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("no-web-files");
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[("OPNTERM_WEB_DIR", missing.to_str().unwrap())],
    );
    s.put_auth(
        "/v1/admin/settings",
        &access(&reg),
        &json!({"registration_open": false, "require_2fa": false, "web_client": true}),
    );
    assert_eq!(s.get("/v1/info").1["browser_terminals"], json!(false));
}

/// A release whose image manifest is not signed with the trusted key is
/// refused, and nothing is asked of the host (#120).
#[test]
fn update_refuses_an_unsigned_image() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _asked) = fake_github(
        r#"{"tag_name":"v999.0.0","html_url":"https://github.com/stevy2191/opnterm/releases/tag/v999.0.0"}"#,
    );
    let downloads = fake_downloads();
    // Signed, but not with the key this server trusts.
    let other = "untrusted comment: minisign public key: 96363278C23CCDFB\n\
                 RWT7zTzCeDI2lrmdBvKX+EhIRoCP8zyHivcaZ+pRyGZYNYj9wxlnbOIg\n";
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[
            ("OPNTERM_TEST_RELEASES_URL", &url),
            ("OPNTERM_TEST_DOWNLOAD_BASE", &downloads),
            ("OPNTERM_TEST_RELEASE_KEY", other),
        ],
    );
    let a = access(&reg);
    s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false, "update_check": true}),
    );
    s.get_auth("/v1/admin/update", &a);
    let upd = dir.path().join("update");
    std::fs::create_dir_all(&upd).unwrap();
    std::fs::write(upd.join("updater"), "systemd\n").unwrap();
    let (st, v) = s.post_auth("/v1/admin/update/run", &a, &json!({"version": "999.0.0"}));
    assert_eq!(st, 400, "{v}");
    assert!(!upd.join("request").exists());
}
