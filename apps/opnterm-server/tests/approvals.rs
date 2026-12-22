// SPDX-License-Identifier: AGPL-3.0-or-later
//! Approvals (#110) against the real `opnterm-server` binary: identities,
//! rules, requests and votes, and what the server holds itself (a kept
//! host's tunnels and a scheduled run).
mod common;

use common::*;
use opnterm_core::ids::SnippetId;
use opnterm_core::model::{CredentialChoice, Inheritable, Protocol as CoreProtocol};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};
use uuid::Uuid;

const SESSIONS_KEY: [u8; 32] = [9u8; 32];

fn user_id(reg: &Value) -> Uuid {
    Uuid::parse_str(reg["user"]["id"].as_str().unwrap()).unwrap()
}

/// Registers another account; its access token and id.
fn another(s: &Server, dir: &Path, email: &str) -> (Account, String, Uuid) {
    set_setting(dir, "registration_open", "true");
    let a = Account::new(email);
    let (st, v) = s.post("/v1/register", &a.register_body(None, None));
    assert_eq!(st, 200, "{v}");
    (a, access(&v), user_id(&v))
}

/// A second sign-in of the account (another device).
fn sign_in_again(s: &Server, a: &Account) -> String {
    let (st, v) = s.post("/v1/login", &a.login_body());
    assert_eq!(st, 200, "{v}");
    access(&v)
}

/// An identity key pair (the private half kept by the test), stored.
fn identity(s: &Server, at: &str) -> [u8; 32] {
    let secret: [u8; 32] = rand_bytes();
    let public = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(secret));
    let (st, v) = s.put_auth(
        "/v1/identity",
        at,
        &json!({"public_key": b64(public.as_bytes()), "sealed": b64(&[1u8; 72])}),
    );
    assert_eq!(st, 200, "{v}");
    secret
}

fn rand_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    for (i, x) in b.iter_mut().enumerate() {
        *x = (Uuid::new_v4().as_bytes()[i % 16]) ^ (i as u8);
    }
    b
}

fn rule(kinds: &[&str], approvers: Value, count: u8) -> Value {
    json!({
        "id": Uuid::new_v4(), "name": "Prod changes", "on": true,
        "kinds": kinds, "scope": {"on": "all"}, "approvers": approvers,
        "count": count, "wait_secs": 3600,
    })
}

fn put_rule(s: &Server, at: &str, r: &Value) -> (u16, Value) {
    s.put_auth(
        &format!("/v1/approvals/rules/{}", r["id"].as_str().unwrap()),
        at,
        r,
    )
}

fn ok_rule(s: &Server, at: &str, r: &Value) -> Value {
    let (st, v) = put_rule(s, at, r);
    assert_eq!(st, 200, "{v}");
    v
}

/// A request for `rule` with boxes for `to` (contents not checked by the
/// server, only their sizes).
fn ask_body(rule: &Value, kind: &str, host: Option<Uuid>, to: &[Uuid]) -> Value {
    json!({
        "id": Uuid::new_v4(), "rule": rule["id"], "kind": kind, "host": host,
        "sealed": b64(b"sealed details"), "own": b64(&[2u8; 72]),
        "boxes": to.iter().map(|u| json!({"user": u, "key": b64(&[3u8; 104])})).collect::<Vec<_>>(),
    })
}

fn ask(s: &Server, at: &str, body: &Value) -> (u16, Value) {
    s.post_auth("/v1/approvals/requests", at, body)
}

fn requests(s: &Server, at: &str) -> Value {
    let (st, v) = s.get_auth("/v1/approvals/requests", at);
    assert_eq!(st, 200, "{v}");
    v
}

fn find(list: &Value, id: &Value) -> Value {
    list["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == *id)
        .cloned()
        .unwrap_or(Value::Null)
}

fn vote(s: &Server, at: &str, id: &Value, yes: bool, reason: Option<&str>) -> (u16, Value) {
    s.post_auth(
        &format!("/v1/approvals/requests/{}/vote", id.as_str().unwrap()),
        at,
        &json!({"yes": yes, "reason": reason}),
    )
}

fn notice_titles(s: &Server, at: &str, kind: &str) -> Vec<String> {
    let (st, v) = s.get_auth("/v1/notices", at);
    assert_eq!(st, 200, "{v}");
    v["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["kind"] == kind)
        .map(|n| n["title"].as_str().unwrap().to_string())
        .collect()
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
fn identities_are_kept_and_stay_while_sealed_to() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (st, v) = s.get_auth("/v1/identity", &a);
    assert_eq!((st, v["identity"].is_null()), (200, true), "{v}");
    let (st, _) = s.put_auth(
        "/v1/identity",
        &a,
        &json!({"public_key": b64(&[1u8; 31]), "sealed": b64(&[1u8; 72])}),
    );
    assert_eq!(st, 400);
    identity(&s, &a);
    let (_, v) = s.get_auth("/v1/identity", &a);
    assert_eq!(unb64(&v["identity"]["public_key"]).len(), 32);
    // Replaced while nothing is sealed to it.
    identity(&s, &a);

    // An approver with a waiting request sealed to them keeps theirs.
    let (_, b, bid) = another(&s, dir.path(), "b@example.com");
    identity(&s, &b);
    let r = ok_rule(&s, &a, &rule(&["snippet"], json!({"people": [bid]}), 1));
    let (st, v) = ask(&s, &a, &ask_body(&r, "snippet", None, &[bid]));
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.put_auth(
        "/v1/identity",
        &b,
        &json!({"public_key": b64(&[7u8; 32]), "sealed": b64(&[1u8; 72])}),
    );
    assert_eq!(st, 400, "{v}");
}

#[test]
fn rules_belong_to_the_server_or_their_owner() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (_, b, bid) = another(&s, dir.path(), "b@example.com");
    let (_, c, _) = another(&s, dir.path(), "c@example.com");

    // Only admins make server rules.
    let server_rule = rule(&["service", "docker"], json!({"admins": true}), 1);
    assert_eq!(put_rule(&s, &b, &server_rule).0, 403);
    let r1 = ok_rule(&s, &a, &server_rule);
    assert!(r1["owner"].is_null());
    let r2 = ok_rule(&s, &a, &rule(&["snippet"], json!({"admins": true}), 1));
    assert_eq!(
        (r1["order"].as_i64(), r2["order"].as_i64()),
        (Some(0), Some(1))
    );
    // A folder is only for personal rules.
    let mut folder = rule(&["snippet"], json!({"admins": true}), 1);
    folder["scope"] = json!({"on": "folder", "folder": Uuid::new_v4()});
    assert_eq!(put_rule(&s, &a, &folder).0, 400);

    // A personal rule: the owner is whoever sends it.
    let mut mine = rule(&["terminal"], json!({"people": [bid]}), 1);
    mine["owner"] = json!(Uuid::new_v4());
    mine["self_ok"] = json!(true);
    mine["other_device"] = json!(true);
    let p = ok_rule(&s, &b, &mine);
    assert_eq!(p["owner"], json!(bid));
    // Naming someone else as approver is refused.
    let mut other = rule(&["terminal"], json!({"people": [Uuid::new_v4()]}), 1);
    other["owner"] = json!(bid);
    assert_eq!(put_rule(&s, &b, &other).0, 400);

    // Each sees the server's rules and their own.
    let (_, lb) = s.get_auth("/v1/approvals/rules", &b);
    assert_eq!(lb["rules"].as_array().unwrap().len(), 3);
    assert_eq!(lb["admin"], false);
    let (_, lc) = s.get_auth("/v1/approvals/rules", &c);
    assert_eq!(lc["rules"].as_array().unwrap().len(), 2);
    // Nobody else changes a personal rule.
    let pid = p["id"].as_str().unwrap();
    assert_eq!(
        s.delete_auth(&format!("/v1/approvals/rules/{pid}"), &c).0,
        404
    );
    assert_eq!(
        s.delete_auth(&format!("/v1/approvals/rules/{pid}"), &a).0,
        404
    );

    // Order: every server rule, once each.
    let (st, _) = s.put_auth("/v1/approvals/rules/order", &a, &json!({"ids": [r2["id"]]}));
    assert_eq!(st, 400);
    let (st, v) = s.put_auth(
        "/v1/approvals/rules/order",
        &a,
        &json!({"ids": [r2["id"], r1["id"]]}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["rules"][0]["id"], r2["id"]);
    assert_eq!(
        s.put_auth(
            "/v1/approvals/rules/order",
            &b,
            &json!({"ids": [r2["id"], r1["id"]]})
        )
        .0,
        403
    );
    let r1id = r1["id"].as_str().unwrap();
    assert_eq!(
        s.delete_auth(&format!("/v1/approvals/rules/{r1id}"), &a).0,
        200
    );

    // The log has each change, by name; only admins read it.
    assert_eq!(s.get_auth("/v1/admin/approvals/log", &b).0, 403);
    let (st, log) = s.get_auth("/v1/admin/approvals/log", &a);
    assert_eq!(st, 200, "{log}");
    let events: Vec<&str> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert_eq!(
        events,
        [
            "rule removed",
            "rules reordered",
            "rule added",
            "rule added",
            "rule added"
        ]
    );
    assert!(
        log["entries"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("Prod changes")
    );
    // People: admins only.
    assert_eq!(s.get_auth("/v1/approvals/people", &b).0, 403);
    let (_, ppl) = s.get_auth("/v1/approvals/people", &a);
    assert_eq!(ppl["people"].as_array().unwrap().len(), 3);
}

#[test]
fn two_approvals_deny_cancel_and_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (_, b, bid) = another(&s, dir.path(), "b@example.com");
    let (_, c, cid) = another(&s, dir.path(), "c@example.com");
    identity(&s, &b);
    let r = ok_rule(
        &s,
        &a,
        &rule(&["snippet"], json!({"people": [bid, cid]}), 2),
    );

    // The approvers, with keys, for whoever the rule applies to.
    let (st, ppl) = s.get_auth(
        &format!(
            "/v1/approvals/rules/{}/approvers",
            r["id"].as_str().unwrap()
        ),
        &a,
    );
    assert_eq!(st, 200, "{ppl}");
    assert_eq!(ppl["people"].as_array().unwrap().len(), 2);

    // C has no identity yet: nobody can approve two.
    let (st, v) = ask(&s, &a, &ask_body(&r, "snippet", None, &[bid]));
    assert_eq!(st, 400, "{v}");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("Nobody can approve"),
        "{v}"
    );
    identity(&s, &c);
    // The wrong kind, or a box for someone who may not approve.
    assert_eq!(
        ask(&s, &a, &ask_body(&r, "docker", None, &[bid, cid])).0,
        400
    );
    let (_, _, did) = another(&s, dir.path(), "d@example.com");
    assert_eq!(
        ask(&s, &a, &ask_body(&r, "snippet", None, &[bid, cid, did])).0,
        400
    );

    let (st, q) = ask(&s, &a, &ask_body(&r, "snippet", None, &[bid, cid]));
    assert_eq!(st, 200, "{q}");
    let id = q["id"].clone();
    assert_eq!(
        (q["state"].as_str(), q["can_vote"].as_bool()),
        (Some("waiting"), Some(false))
    );
    assert!(q["own"].is_string() && q["from_here"] == true);
    // Each approver sees it, with their own box, and is told.
    let lb = requests(&s, &b);
    assert_eq!(lb["waiting"], 1);
    let seen = find(&lb, &id);
    assert!(seen["own"].is_null() && seen["boxed"].is_string() && seen["can_vote"] == true);
    assert_eq!(seen["asked_email"], "admin@example.com");
    assert_eq!(notice_titles(&s, &b, "approval_request").len(), 1);
    // The asker may not vote on their own request.
    let (st, v) = vote(&s, &a, &id, true, None);
    assert_eq!(st, 403, "{v}");

    let (st, v) = vote(&s, &b, &id, true, None);
    assert_eq!((st, v["state"].as_str()), (200, Some("waiting")), "{v}");
    assert_eq!(vote(&s, &b, &id, true, None).0, 403, "once each");
    let (st, v) = vote(&s, &c, &id, true, Some("ok by me"));
    assert_eq!((st, v["state"].as_str()), (200, Some("approved")), "{v}");
    assert_eq!(v["votes"].as_array().unwrap().len(), 2);
    assert_eq!(requests(&s, &c)["waiting"], 0);
    assert_eq!(notice_titles(&s, &a, "approval_result").len(), 1);
    // The asker reports how it went.
    let (st, v) = s.post_auth(
        &format!("/v1/approvals/requests/{}/done", id.as_str().unwrap()),
        &a,
        &json!({"ok": true}),
    );
    assert_eq!((st, v["state"].as_str()), (200, Some("done")), "{v}");

    // A No ends it at once, with its reason.
    let (_, q) = ask(&s, &a, &ask_body(&r, "snippet", None, &[bid, cid]));
    let (st, v) = vote(&s, &b, &q["id"], false, Some("not during business hours"));
    assert_eq!((st, v["state"].as_str()), (200, Some("denied")), "{v}");
    let mine = find(&requests(&s, &a), &q["id"]);
    assert_eq!(mine["votes"][0]["reason"], "not during business hours");
    assert_eq!(vote(&s, &c, &q["id"], true, None).0, 400);

    // Cancelled by the asker; nobody votes on it after.
    let (_, q) = ask(&s, &a, &ask_body(&r, "snippet", None, &[bid, cid]));
    let path = format!(
        "/v1/approvals/requests/{}/cancel",
        q["id"].as_str().unwrap()
    );
    assert_eq!(s.post_auth(&path, &b, &json!({})).0, 404);
    let (st, v) = s.post_auth(&path, &a, &json!({}));
    assert_eq!((st, v["state"].as_str()), (200, Some("cancelled")), "{v}");
    assert_eq!(vote(&s, &b, &q["id"], true, None).0, 400);

    // Expired once its time is up.
    let (_, q) = ask(&s, &a, &ask_body(&r, "snippet", None, &[bid, cid]));
    {
        let db = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        db.execute(
            "UPDATE approval_requests SET expires_at = 1 WHERE id = ?1",
            [q["id"].as_str().unwrap()],
        )
        .unwrap();
    }
    assert_eq!(find(&requests(&s, &a), &q["id"])["state"], "expired");
    assert!(
        notice_titles(&s, &a, "approval_result")
            .iter()
            .any(|t| t.contains("expired"))
    );
    assert_eq!(vote(&s, &b, &q["id"], true, None).0, 400);

    // A rule for someone else, or turned off, holds nothing for the asker.
    let mut only_c = rule(&["snippet"], json!({"people": [bid]}), 1);
    only_c["applies_to"] = json!([cid]);
    let only_c = ok_rule(&s, &a, &only_c);
    assert_eq!(
        ask(&s, &a, &ask_body(&only_c, "snippet", None, &[bid])).0,
        404
    );
    let mut off = rule(&["snippet"], json!({"people": [bid]}), 1);
    off["on"] = json!(false);
    let off = ok_rule(&s, &a, &off);
    assert_eq!(ask(&s, &a, &ask_body(&off, "snippet", None, &[bid])).0, 400);
}

#[test]
fn approving_your_own_from_another_device() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _, _) = with_admin(dir.path());
    let (acct, b, bid) = another(&s, dir.path(), "b@example.com");
    let mut mine = rule(&["terminal"], json!({"people": [bid]}), 1);
    mine["owner"] = json!(bid);
    mine["self_ok"] = json!(true);
    mine["other_device"] = json!(true);
    let r = ok_rule(&s, &b, &mine);
    let (st, q) = ask(&s, &b, &ask_body(&r, "terminal", Some(Uuid::new_v4()), &[]));
    assert_eq!(st, 200, "{q}");
    assert_eq!(q["can_vote"], false);
    assert_eq!(vote(&s, &b, &q["id"], true, None).0, 403);
    let phone = sign_in_again(&s, &acct);
    let seen = find(&requests(&s, &phone), &q["id"]);
    assert_eq!(
        (seen["can_vote"].as_bool(), seen["from_here"].as_bool()),
        (Some(true), Some(false))
    );
    assert!(seen["own"].is_string());
    assert_eq!(requests(&s, &phone)["waiting"], 1);
    assert!(
        notice_titles(&s, &phone, "approval_request")
            .iter()
            .any(|t| t.contains("another device"))
    );
    let (st, v) = vote(&s, &phone, &q["id"], true, None);
    assert_eq!((st, v["state"].as_str()), (200, Some("approved")), "{v}");
    assert_eq!(v["votes"][0]["from"], "Test Mac");
}

// ----- What the server holds itself -----

/// The snippet "uname" that [`level2`] files beside `host`.
fn uname_of(host: Uuid) -> Uuid {
    Uuid::from_u128(host.as_u128() ^ 1)
}

/// A server with server sessions on and the admin allowed: the admin's
/// token, id, an SSH host of a handed over workspace at an address nothing
/// answers on, and the admin.
fn level2(dir: &Path) -> (Server, String, Uuid, Uuid, Account) {
    let key = b64(&SESSIONS_KEY);
    let s = Server::start_with(
        dir,
        &random_secret(),
        &[
            ("OPNTERM_SESSIONS_KEY", key.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
            ("OPNTERM_TEST_LEVEL2_TICK_SECS", "1"),
            ("OPNTERM_TUNNELS_PORTS", "21200-21202"),
        ],
    );
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().unwrap();
    let (st, reg) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(st, 200, "{reg}");
    let a = access(&reg);
    let me = user_id(&reg);
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": true, "require_2fa": false,
                "server_sessions": {"per_session": true, "stored": true}}),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.put_auth(
        &format!("/v1/admin/users/{me}/server-sessions"),
        &a,
        &json!({"allowed": true}),
    );
    assert_eq!(st, 200, "{v}");
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    // Handed over, with the snippet its schedules run. Not monitored:
    // nothing else is to happen to it.
    let m = moved::Moved::new(&s, &a, me);
    let login = moved::ops_login(m.ws);
    m.put(&s, &a, login.id.0, &moved::env(m.ws, "credential", &login));
    let mut h = moved::host(m.ws, "web", CoreProtocol::Ssh, "127.0.0.1", port);
    h.settings.credential = CredentialChoice::Saved(login.id);
    h.settings.metrics = Inheritable::Value(false);
    let host = m.put_host(&s, &a, &h);
    let mut uname = moved::snippet(m.ws, "uname", "uname -a");
    uname.id = SnippetId(uname_of(host));
    m.put(&s, &a, uname.id.0, &moved::env(m.ws, "snippet", &uname));
    (s, a, me, host, admin)
}

#[test]
fn tunnels_on_a_held_host_need_an_approval() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, me, host, admin) = level2(dir.path());
    let tunnels = |approval: Option<&Value>, to: u16| {
        s.put_auth(
            &format!("/v1/server-sessions/tunnels/{host}"),
            &a,
            &json!({"forwards": [{"to_host": "db", "to_port": to}], "approval": approval}),
        )
    };
    // A tag rule holds only hosts the apps matched to it.
    let mut tag = rule(&["tunnel"], json!({"admins": true}), 1);
    tag["scope"] = json!({"on": "tag", "tag": "prod"});
    tag["self_ok"] = json!(true);
    let tag = ok_rule(&s, &a, &tag);
    let (st, v) = tunnels(None, 5432);
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.put_auth(
        &format!("/v1/approvals/held/{host}"),
        &a,
        &json!({"rules": [tag["id"], Uuid::new_v4()]}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        v["rules"].as_array().unwrap().len(),
        1,
        "unknown rules are dropped"
    );
    // The apps cannot take the host out of a server rule again.
    let (st, v) = s.put_auth(
        &format!("/v1/approvals/held/{host}"),
        &a,
        &json!({"rules": []}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["rules"], json!([tag["id"]]), "a server rule stays");
    let (st, v) = tunnels(None, 5433);
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("approval_needed")),
        "{v}"
    );
    // Keeping the one it has, or removing it, needs nothing.
    assert_eq!(tunnels(None, 5432).0, 200);

    identity(&s, &a);
    let (st, q) = ask(&s, &a, &ask_body(&tag, "tunnel", Some(host), &[]));
    assert_eq!(st, 200, "{q}");
    // Not approved yet.
    assert_eq!(tunnels(Some(&q["id"]), 5433).0, 403);
    let (st, v) = vote(&s, &a, &q["id"], true, None);
    assert_eq!((st, v["state"].as_str()), (200, Some("approved")), "{v}");
    let (st, v) = tunnels(Some(&q["id"]), 5433);
    assert_eq!(st, 200, "{v}");
    assert_eq!(find(&requests(&s, &a), &q["id"])["state"], "done");
    // Used up.
    assert_eq!(tunnels(Some(&q["id"]), 5434).0, 403);

    // An approval under a personal rule (approved by the same person from
    // another device) never gets past the server's rule.
    let mut mine = rule(&["tunnel"], json!({"people": [me]}), 1);
    mine["owner"] = json!(me);
    mine["self_ok"] = json!(true);
    mine["other_device"] = json!(true);
    let mine = ok_rule(&s, &a, &mine);
    let (st, q) = ask(&s, &a, &ask_body(&mine, "tunnel", Some(host), &[]));
    assert_eq!(st, 200, "{q}");
    let other = sign_in_again(&s, &admin);
    let (st, v) = vote(&s, &other, &q["id"], true, None);
    assert_eq!((st, v["state"].as_str()), (200, Some("approved")), "{v}");
    let (st, v) = tunnels(Some(&q["id"]), 5435);
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("approval_needed")),
        "{v}"
    );
    assert_eq!(
        find(&requests(&s, &a), &q["id"])["state"],
        "approved",
        "not used up"
    );
}

/// Opens a by-server request's details with the identity's private key,
/// as the apps do.
fn open_details(secret: &[u8; 32], q: &Value) -> Value {
    use chacha20poly1305::aead::{Aead, Payload};
    use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
    let id = Uuid::parse_str(q["id"].as_str().unwrap()).unwrap();
    let aad = |label: &[u8]| [label, id.as_bytes()].concat();
    let open = |key: &[u8; 32], aad: &[u8], sealed: &[u8]| {
        let (n, ct) = sealed.split_at(24);
        XChaCha20Poly1305::new(key.into())
            .decrypt(&XNonce::try_from(n).unwrap(), Payload { msg: ct, aad })
            .unwrap()
    };
    let boxed = unb64(&q["boxed"]);
    let me = x25519_dalek::StaticSecret::from(*secret);
    let my_pub = x25519_dalek::PublicKey::from(&me).to_bytes();
    let eph: [u8; 32] = boxed[..32].try_into().unwrap();
    let shared = me.diffie_hellman(&x25519_dalek::PublicKey::from(eph));
    let mut salt = eph.to_vec();
    salt.extend_from_slice(&my_pub);
    let mut bk = [0u8; 32];
    hkdf::Hkdf::<sha2::Sha256>::new(Some(&salt), shared.as_bytes())
        .expand(b"opnterm approval box v1", &mut bk)
        .unwrap();
    let k: [u8; 32] = open(&bk, &aad(b"opnterm approval key v1"), &boxed[32..])
        .try_into()
        .unwrap();
    let details = open(&k, &aad(b"opnterm approval v1"), &unb64(&q["sealed"]));
    serde_json::from_slice(&details).unwrap()
}

#[test]
fn a_held_scheduled_run_waits_for_approval() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, _, host, _) = level2(dir.path());
    let mut r = rule(&["schedule"], json!({"admins": true}), 1);
    r["self_ok"] = json!(true);
    ok_rule(&s, &a, &r);
    let (st, v) = s.post_auth(
        "/v1/server-sessions/schedules",
        &a,
        &json!({"host": host, "snippet": uname_of(host),
                "schedule": {"every": "interval", "minutes": 60}, "enabled": true}),
    );
    assert_eq!(st, 200, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    let run_now = || {
        s.post_auth(
            &format!("/v1/server-sessions/schedules/{sid}/run"),
            &a,
            &json!({}),
        )
    };
    let runs = || {
        s.get_auth(&format!("/v1/server-sessions/schedules/{sid}/runs"), &a)
            .1["runs"]
            .as_array()
            .unwrap()
            .clone()
    };

    // Nobody has an identity: the run fails, and says why.
    assert_eq!(run_now().0, 200);
    wait_for("the refused run", 30, || !runs().is_empty());
    assert!(
        runs()[0]["error"]
            .as_str()
            .unwrap()
            .contains("nobody can approve"),
        "{:?}",
        runs()
    );

    // With an identity it waits for a request, made once.
    let secret = identity(&s, &a);
    assert_eq!(run_now().0, 200);
    let mut q = Value::Null;
    wait_for("the request", 30, || {
        q = requests(&s, &a)["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["by_server"] == true)
            .cloned()
            .unwrap_or(Value::Null);
        !q.is_null()
    });
    assert_eq!(
        (q["asked_from"].as_str(), q["kind"].as_str()),
        (Some("Server"), Some("schedule"))
    );
    assert!(q["own"].is_null());
    let d = open_details(&secret, &q);
    assert_eq!(
        (d["name"].as_str(), d["body"].as_str()),
        (Some("uname"), Some("uname -a"))
    );
    assert_eq!(d["address"], "127.0.0.1");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(run_now().0, 200);
    std::thread::sleep(Duration::from_millis(500));
    let by_server = requests(&s, &a)["requests"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["by_server"] == true)
        .count();
    assert_eq!(by_server, 1, "one waiting request per schedule");
    assert_eq!(runs().len(), 1, "it did not run");

    // Approved: it runs now (and fails to connect), and the request ends.
    let (st, v) = vote(&s, &a, &q["id"], true, None);
    assert_eq!((st, v["state"].as_str()), (200, Some("approved")), "{v}");
    wait_for("the approved run", 30, || runs().len() == 2);
    assert!(runs()[0]["error"].as_str().unwrap().contains("connect"));
    wait_for("the request to end", 10, || {
        find(&requests(&s, &a), &q["id"])["state"] == "failed"
    });
}

fn db(dir: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c
}

#[test]
fn an_approval_not_used_in_time_expires() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, _, host, _) = level2(dir.path());
    let mut r = rule(&["tunnel"], json!({"admins": true}), 1);
    r["self_ok"] = json!(true);
    let r = ok_rule(&s, &a, &r);
    identity(&s, &a);
    let (_, q) = ask(&s, &a, &ask_body(&r, "tunnel", Some(host), &[]));
    let (st, v) = vote(&s, &a, &q["id"], true, None);
    assert_eq!((st, v["state"].as_str()), (200, Some("approved")), "{v}");
    db(dir.path())
        .execute(
            "UPDATE approval_requests SET use_by = 1 WHERE id = ?1",
            [q["id"].as_str().unwrap()],
        )
        .unwrap();
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/tunnels/{host}"),
        &a,
        &json!({"forwards": [{"to_host": "db", "to_port": 5432}], "approval": q["id"]}),
    );
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("approval_needed")),
        "{v}"
    );
    assert_eq!(find(&requests(&s, &a), &q["id"])["state"], "expired");
    assert!(
        notice_titles(&s, &a, "approval_result")
            .iter()
            .any(|t| t.contains("expired before it was used"))
    );
}

/// A level 2 server with a schedule on its kept host and a rule holding
/// scheduled runs: the server, admin token, the schedule's id and host.
fn held_schedule(dir: &Path, approvers: Value, self_ok: bool) -> (Server, String, String, Uuid) {
    let (s, a, _, host, _) = level2(dir);
    let mut r = rule(&["schedule"], approvers, 1);
    r["self_ok"] = json!(self_ok);
    ok_rule(&s, &a, &r);
    let (st, v) = s.post_auth(
        "/v1/server-sessions/schedules",
        &a,
        &json!({"host": host, "snippet": uname_of(host),
                "schedule": {"every": "interval", "minutes": 60}, "enabled": true}),
    );
    assert_eq!(st, 200, "{v}");
    (s, a, v["id"].as_str().unwrap().to_string(), host)
}

fn by_server(s: &Server, at: &str) -> Value {
    let mut q = Value::Null;
    wait_for("the server's request", 30, || {
        q = requests(s, at)["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["by_server"] == true)
            .cloned()
            .unwrap_or(Value::Null);
        !q.is_null()
    });
    q
}

#[test]
fn a_held_run_is_approved_only_by_an_approver() {
    let dir = tempfile::tempdir().unwrap();
    // The rule's only approver is Alice. Self-approval is on, but the
    // schedule's owner (the admin) is not an approver, so it does not let
    // them approve their own held run.
    let (s, a, _, host, _) = level2(dir.path());
    let (_, alice, alice_id) = another(&s, dir.path(), "alice@example.com");
    identity(&s, &alice);
    identity(&s, &a);
    let mut r = rule(&["schedule"], json!({"people": [alice_id]}), 1);
    r["self_ok"] = json!(true);
    ok_rule(&s, &a, &r);
    let (st, v) = s.post_auth(
        "/v1/server-sessions/schedules",
        &a,
        &json!({"host": host, "snippet": uname_of(host),
                "schedule": {"every": "interval", "minutes": 60}, "enabled": true}),
    );
    assert_eq!(st, 200, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    let (st, _) = s.post_auth(
        &format!("/v1/server-sessions/schedules/{sid}/run"),
        &a,
        &json!({}),
    );
    assert_eq!(st, 200);
    let q = by_server(&s, &a);
    // The owner reads it but may not approve it.
    assert!(q["boxed"].is_string());
    assert_eq!(q["can_vote"], false);
    assert_eq!(requests(&s, &a)["waiting"], 0);
    let (st, v) = vote(&s, &a, &q["id"], true, None);
    assert_eq!(st, 403, "{v}");
    // Alice may.
    assert_eq!(find(&requests(&s, &alice), &q["id"])["can_vote"], true);
    let (st, v) = vote(&s, &alice, &q["id"], true, None);
    assert_eq!((st, v["state"].as_str()), (200, Some("approved")), "{v}");
}

#[test]
fn a_held_run_changed_after_approval_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a, sid, host) = held_schedule(dir.path(), json!({"admins": true}), true);
    identity(&s, &a);
    let run_now = || {
        s.post_auth(
            &format!("/v1/server-sessions/schedules/{sid}/run"),
            &a,
            &json!({}),
        )
    };
    let runs = || {
        s.get_auth(&format!("/v1/server-sessions/schedules/{sid}/runs"), &a)
            .1["runs"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert_eq!(run_now().0, 200);
    let q = by_server(&s, &a);
    // Approved for other commands than the schedule has now (as if it was
    // changed between the approval and the run).
    db(dir.path())
        .execute(
            "UPDATE approval_requests SET state = 'approved', bound = 'other' WHERE id = ?1",
            [q["id"].as_str().unwrap()],
        )
        .unwrap();
    assert_eq!(run_now().0, 200);
    wait_for("the refused run", 30, || !runs().is_empty());
    assert!(
        runs()[0]["error"]
            .as_str()
            .unwrap()
            .contains("Changed after it was approved"),
        "{:?}",
        runs()
    );
    assert_eq!(find(&requests(&s, &a), &q["id"])["state"], "cancelled");

    // Changing the schedule ends its waiting request.
    assert_eq!(run_now().0, 200);
    let mut q2 = Value::Null;
    wait_for("a new request", 30, || {
        q2 = requests(&s, &a)["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["by_server"] == true && r["state"] == "waiting")
            .cloned()
            .unwrap_or(Value::Null);
        !q2.is_null()
    });
    let (st, v) = s.put_auth(
        &format!("/v1/server-sessions/schedules/{sid}"),
        &a,
        &json!({"host": host, "snippet": uname_of(host),
                "schedule": {"every": "interval", "minutes": 60}, "enabled": true}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(find(&requests(&s, &a), &q2["id"])["state"], "cancelled");
}
