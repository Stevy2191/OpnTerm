// SPDX-License-Identifier: AGPL-3.0-or-later
//! Encrypted item sync against the real `opnterm-server` binary.
mod common;

use common::*;
use opnterm_proto::sync_limits::{MAX_ITEM_BYTES, PAGE_MAX_BYTES, PAGE_MAX_ITEMS};
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

const ITEMS: &str = "/v1/sync/items";

fn code(v: &Value) -> &str {
    v["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code in {v}"))
}

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

fn item(n: u128, base: u64, version: u64, data: &[u8]) -> Value {
    json!({
        "id": id(n),
        "base_version": base,
        "version": version,
        "deleted": false,
        "ciphertext": b64(data),
    })
}

fn tombstone(n: u128, base: u64, version: u64) -> Value {
    json!({
        "id": id(n),
        "base_version": base,
        "version": version,
        "deleted": true,
        "ciphertext": b64(&[0xdd; 100]),
    })
}

fn push(s: &Server, at: &str, items: Vec<Value>) -> Value {
    let (st, v) = s.post_auth(ITEMS, at, &json!({ "items": items }));
    assert_eq!(st, 200, "{v}");
    v
}

fn pull(s: &Server, at: &str, since: u64) -> Value {
    let (st, v) = s.get_auth(&format!("{ITEMS}?since={since}"), at);
    assert_eq!(st, 200, "{v}");
    v
}

fn statuses(v: &Value) -> Vec<String> {
    v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| match r["status"].as_str().unwrap() {
            "rejected" => format!("rejected:{}", code(r)),
            s => s.to_string(),
        })
        .collect()
}

/// A server with an admin; returns the admin's access token.
fn admin_server(dir: &Path) -> (Server, String) {
    admin_server_with(dir, &[])
}

fn admin_server_with(dir: &Path, extra: &[(&str, &str)]) -> (Server, String) {
    let s = Server::start_with(dir, &random_secret(), extra);
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().expect("setup link printed");
    let (st, v) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(st, 200, "{v}");
    (s, access(&v))
}

fn second_user(s: &Server, dir: &Path, email: &str) -> String {
    set_setting(dir, "registration_open", "true");
    let (st, v) = s.post(
        "/v1/register",
        &Account::new(email).register_body(None, None),
    );
    assert_eq!(st, 200, "{v}");
    access(&v)
}

#[test]
fn pull_empty_then_push_then_pull() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    let v = pull(&s, &at, 0);
    assert_eq!(
        v,
        json!({"items": [], "server_revision": 0, "has_more": false})
    );

    let v = push(&s, &at, vec![item(1, 0, 1, b"one"), item(2, 0, 1, b"two")]);
    assert_eq!(
        v,
        json!({
            "results": [
                {"status": "accepted", "id": id(1), "revision": 1},
                {"status": "accepted", "id": id(2), "revision": 2},
            ],
            "server_revision": 2,
        })
    );
    let v = pull(&s, &at, 0);
    assert_eq!(v["server_revision"], 2);
    assert_eq!(v["has_more"], false);
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], id(1));
    assert_eq!(items[0]["version"], 1);
    assert_eq!(items[0]["revision"], 1);
    assert_eq!(unb64(&items[0]["ciphertext"]), b"one");
    assert_eq!(unb64(&items[1]["ciphertext"]), b"two");

    // An update moves the item to the end with a new revision.
    let v = push(&s, &at, vec![item(1, 1, 2, b"one v2")]);
    assert_eq!(statuses(&v), ["accepted"]);
    let v = pull(&s, &at, 2);
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        (&items[0]["id"], &items[0]["version"], &items[0]["revision"]),
        (&json!(id(1)), &json!(2), &json!(3))
    );
    assert_eq!(pull(&s, &at, 3)["items"], json!([]));
    // A deletion marker is stored and pulled like any item.
    let v = push(&s, &at, vec![tombstone(2, 1, 2)]);
    assert_eq!(statuses(&v), ["accepted"]);
    assert_eq!(pull(&s, &at, 3)["items"][0]["id"], id(2));
}

/// The host leaves `rolled-back` in the data it put back; apps learn of it
/// with every pull. Anything unreadable there is no rollback.
#[test]
fn a_server_that_went_back_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    assert!(pull(&s, &at, 0).get("rolled_back").is_none());
    let file = dir.path().join("rolled-back");
    std::fs::write(&file, "{\"id\":\"0123abcd\",\"at\":1766450000}\n").unwrap();
    assert_eq!(
        pull(&s, &at, 0)["rolled_back"],
        json!({"id": "0123abcd", "at": 1766450000})
    );
    std::fs::write(&file, "half of it").unwrap();
    assert!(pull(&s, &at, 0).get("rolled_back").is_none());
}

#[test]
fn push_conflict_returns_current_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    push(&s, &at, vec![item(1, 0, 1, b"server copy")]);
    // A second device creates the same id: conflict, nothing written.
    let v = push(&s, &at, vec![item(1, 0, 1, b"other device")]);
    assert_eq!(
        v,
        json!({
            "results": [{
                "status": "conflict",
                "current": {"id": id(1), "version": 1, "revision": 1,
                            "ciphertext": b64(b"server copy"), "seal": "account"},
            }],
            "server_revision": 1,
        })
    );
    let v = pull(&s, &at, 0);
    assert_eq!(v["server_revision"], 1);
    assert_eq!(unb64(&v["items"][0]["ciphertext"]), b"server copy");
}

#[test]
fn stale_base_version_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    push(&s, &at, vec![item(1, 0, 1, b"v1")]);
    push(&s, &at, vec![item(1, 1, 2, b"v2 from device A")]);
    // Device B still has version 1.
    let v = push(&s, &at, vec![item(1, 1, 2, b"v2 from device B")]);
    assert_eq!(statuses(&v), ["conflict"]);
    assert_eq!(v["results"][0]["current"]["version"], 2);
    assert_eq!(
        unb64(&v["results"][0]["current"]["ciphertext"]),
        b"v2 from device A"
    );
    // A base newer than the server's also conflicts.
    let v = push(&s, &at, vec![item(1, 5, 6, b"from the future")]);
    assert_eq!(statuses(&v), ["conflict"]);
    // Based on an item the server never had.
    let v = push(&s, &at, vec![item(9, 3, 4, b"x")]);
    assert_eq!(statuses(&v), ["rejected:not_found"]);
    // After merging, device B pushes on top of version 2.
    let v = push(&s, &at, vec![item(1, 2, 3, b"merged")]);
    assert_eq!(statuses(&v), ["accepted"]);
}

#[test]
fn bad_versions_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    let v = push(
        &s,
        &at,
        vec![
            item(1, 0, 0, b"version not above base"),
            item(2, 3, 2, b"version below base"),
            item(3, 0, 1, b""),
            item(4, 0, u64::MAX, b"too big for the database"),
            item(5, 0, 1, b"fine"),
        ],
    );
    assert_eq!(
        statuses(&v),
        [
            "rejected:bad_request",
            "rejected:bad_request",
            "rejected:bad_request",
            "rejected:bad_request",
            "accepted"
        ]
    );
    assert_eq!(v["server_revision"], 1);
}

#[test]
fn revisions_strictly_increase_per_user() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a) = admin_server(dir.path());
    let b = second_user(&s, dir.path(), "b@example.com");
    let mut last = 0;
    for round in 0..3u64 {
        let v = push(
            &s,
            &a,
            (0..4)
                .map(|n| item(n, round, round + 1, b"a"))
                .collect::<Vec<_>>(),
        );
        for r in v["results"].as_array().unwrap() {
            let rev = r["revision"].as_u64().unwrap();
            assert!(rev > last, "{v}");
            last = rev;
        }
        assert_eq!(v["server_revision"], last);
    }
    assert_eq!(last, 12);
    // Each user has their own counter.
    let v = push(&s, &b, vec![item(1, 0, 1, b"b")]);
    assert_eq!(v["results"][0]["revision"], 1);
    assert_eq!(pull(&s, &a, 0)["server_revision"], 12);
    let revs: Vec<u64> = pull(&s, &a, 0)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(revs, [9, 10, 11, 12]);
}

#[test]
fn users_never_see_each_others_items() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a) = admin_server(dir.path());
    let b = second_user(&s, dir.path(), "b@example.com");
    push(&s, &a, vec![item(1, 0, 1, b"a's item")]);
    // B can't see A's item, and the same id is B's own.
    assert_eq!(pull(&s, &b, 0)["items"], json!([]));
    let v = push(&s, &b, vec![item(1, 0, 1, b"b's item")]);
    assert_eq!(statuses(&v), ["accepted"]);
    // Nor overwrite it with A's version number.
    let v = push(&s, &b, vec![item(1, 1, 2, b"b again")]);
    assert_eq!(statuses(&v), ["accepted"]);
    let v = pull(&s, &a, 0);
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(unb64(&v["items"][0]["ciphertext"]), b"a's item");
    assert_eq!(v["items"][0]["version"], 1);
    let v = pull(&s, &b, 0);
    assert_eq!(unb64(&v["items"][0]["ciphertext"]), b"b again");
}

#[test]
fn requires_a_valid_token() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = admin_server(dir.path());
    let (st, v) = s.get(ITEMS);
    assert_eq!((st, code(&v)), (401, "unauthorized"));
    let (st, v) = s.post(ITEMS, &json!({"items": []}));
    assert_eq!((st, code(&v)), (401, "unauthorized"));
    let (st, v) = s.get_auth(ITEMS, "v1.not-a-token");
    assert_eq!((st, code(&v)), (401, "unauthorized"));
}

#[test]
fn disabled_user_gets_account_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    push(&s, &at, vec![item(1, 0, 1, b"x")]);
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    c.execute("UPDATE users SET disabled = 1", []).unwrap();
    let (st, v) = s.get_auth(ITEMS, &at);
    assert_eq!((st, code(&v)), (403, "account_disabled"));
    let (st, v) = s.post_auth(ITEMS, &at, &json!({"items": [item(2, 0, 1, b"y")]}));
    assert_eq!((st, code(&v)), (403, "account_disabled"));
}

#[test]
fn oversize_item_rejected_others_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    let v = push(
        &s,
        &at,
        vec![
            item(1, 0, 1, b"small"),
            item(2, 0, 1, &vec![7; MAX_ITEM_BYTES + 1]),
            item(3, 0, 1, &vec![7; MAX_ITEM_BYTES]),
        ],
    );
    assert_eq!(
        statuses(&v),
        ["accepted", "rejected:payload_too_large", "accepted"]
    );
    let ids: Vec<String> = pull(&s, &at, 0)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, [id(1), id(3)]);
}

#[test]
fn request_limits() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    // Too many items in one request.
    let many: Vec<Value> = (0..=PAGE_MAX_ITEMS as u128)
        .map(|n| item(n, 0, 1, b"x"))
        .collect();
    let (st, v) = s.post_auth(ITEMS, &at, &json!({ "items": many }));
    assert_eq!((st, code(&v)), (400, "bad_request"));
    // A body over 6 MiB.
    let big: Vec<Value> = (0..25)
        .map(|n| item(n, 0, 1, &vec![1; MAX_ITEM_BYTES]))
        .collect();
    // The server answers 413 and closes before reading the whole body, so
    // the client may see the connection reset while it is still sending
    // (macOS, with its smaller socket buffers). Either way nothing is written.
    // `Connection: close` keeps that connection out of the client's pool, so
    // the next request does not go out on the socket the server closed.
    let sent = s
        .client
        .post(format!("{}{ITEMS}", s.base))
        .header("OpnTerm-Api", "3")
        .header("Connection", "close")
        .bearer_auth(&at)
        .json(&json!({ "items": big }))
        .send();
    match sent {
        Ok(r) => {
            let st = r.status().as_u16();
            let v: Value = r.json().unwrap_or(Value::Null);
            assert_eq!((st, code(&v)), (413, "payload_too_large"));
        }
        Err(e) => assert!(e.is_request(), "unexpected error: {e}"),
    }
    assert_eq!(pull(&s, &at, 0)["server_revision"], 0, "nothing written");
    // Other routes keep their small limit.
    let (st, v) = s.post("/v1/prelogin", &json!({"email": "x".repeat(200_000)}));
    assert_eq!((st, code(&v)), (400, "bad_request"));
    // Bad queries.
    for q in [
        "?since=x",
        "?since=-1",
        "?limit=0",
        "?since=99999999999999999999",
    ] {
        let (st, v) = s.get_auth(&format!("{ITEMS}{q}"), &at);
        assert_eq!((st, code(&v)), (400, "bad_request"), "{q}");
    }
    // Garbage body.
    let (st, v) = s.post_auth(ITEMS, &at, &json!({"items": [{"id": "nope"}]}));
    assert_eq!((st, code(&v)), (400, "bad_request"));
}

#[cfg(debug_assertions)]
#[test]
fn quota_enforced() {
    let dir = tempfile::tempdir().unwrap();
    // 3 live items, 1000 bytes.
    let (s, at) = admin_server_with(dir.path(), &[("OPNTERM_TEST_SYNC_QUOTA", "3,1000")]);
    let v = push(
        &s,
        &at,
        vec![
            item(1, 0, 1, &[1; 200]),
            item(2, 0, 1, &[1; 200]),
            item(3, 0, 1, &[1; 200]),
            item(4, 0, 1, &[1; 10]),
        ],
    );
    assert_eq!(
        statuses(&v),
        [
            "accepted",
            "accepted",
            "accepted",
            "rejected:quota_exceeded"
        ]
    );
    // Growing an item past the byte cap is refused; same size is fine.
    let v = push(&s, &at, vec![item(1, 1, 2, &[2; 700])]);
    assert_eq!(statuses(&v), ["rejected:quota_exceeded"]);
    let v = push(&s, &at, vec![item(1, 1, 2, &[2; 200])]);
    assert_eq!(statuses(&v), ["accepted"]);
    // Up to the cap exactly.
    let v = push(&s, &at, vec![item(1, 2, 3, &[2; 600])]);
    assert_eq!(statuses(&v), ["accepted"]);
    // A new deletion marker still counts bytes (1000 used).
    let v = push(&s, &at, vec![tombstone(5, 0, 1)]);
    assert_eq!(statuses(&v), ["rejected:quota_exceeded"]);
    // Deleting frees a live slot and bytes (900 used, 2 live).
    let v = push(&s, &at, vec![tombstone(2, 1, 2)]);
    assert_eq!(statuses(&v), ["accepted"]);
    let v = push(
        &s,
        &at,
        vec![item(4, 0, 1, &[1; 10]), item(6, 0, 1, &[1; 10])],
    );
    assert_eq!(statuses(&v), ["accepted", "rejected:quota_exceeded"]);
    // Back at the byte cap (1000)...
    let v = push(&s, &at, vec![item(3, 1, 2, &[3; 290])]);
    assert_eq!(statuses(&v), ["accepted"]);
    // ...deleting a stored item is still accepted although its marker (100)
    // is larger than the item (10) and takes the bytes over the cap.
    let v = push(&s, &at, vec![tombstone(4, 1, 2)]);
    assert_eq!(statuses(&v), ["accepted"]);
    // Shrink to get under the byte cap; then new items fit again (3 live).
    let v = push(
        &s,
        &at,
        vec![item(1, 3, 4, &[3; 100]), item(6, 0, 1, &[1; 10])],
    );
    assert_eq!(statuses(&v), ["accepted", "accepted"]);
    // Bringing a deleted item back counts as a new live item.
    let v = push(&s, &at, vec![item(2, 2, 3, &[1; 10])]);
    assert_eq!(statuses(&v), ["rejected:quota_exceeded"]);
    // A large "deletion marker" gets no exemption.
    let mut big = tombstone(1, 4, 5);
    big["ciphertext"] = json!(b64(&[0xdd; 5000]));
    let v = push(&s, &at, vec![big]);
    assert_eq!(statuses(&v), ["rejected:quota_exceeded"]);
}

#[test]
fn pull_pagination_has_more() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    push(&s, &at, (0..7).map(|n| item(n, 0, 1, b"x")).collect());
    let (st, v) = s.get_auth(&format!("{ITEMS}?since=0&limit=3"), &at);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["items"].as_array().unwrap().len(), 3);
    assert_eq!(v["has_more"], true);
    assert_eq!(v["server_revision"], 7);
    let (_, v) = s.get_auth(&format!("{ITEMS}?since=3&limit=3"), &at);
    assert_eq!(v["items"][0]["revision"], 4);
    assert_eq!(v["has_more"], true);
    let (_, v) = s.get_auth(&format!("{ITEMS}?since=6&limit=3"), &at);
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["has_more"], false);
    // A limit over the page cap is capped, not refused.
    let (st, v) = s.get_auth(&format!("{ITEMS}?limit=100000"), &at);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["items"].as_array().unwrap().len(), 7);
}

#[test]
fn a_page_of_maximum_size_items_stays_under_both_caps() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    let per_page = PAGE_MAX_BYTES / MAX_ITEM_BYTES;
    // The app's push batches: at most PAGE_MAX_BYTES of raw ciphertext.
    let batch = |from: usize, n: usize| -> Vec<Value> {
        (from..from + n)
            .map(|i| item(i as u128, 0, 1, &vec![i as u8; MAX_ITEM_BYTES]))
            .collect()
    };
    let v = push(&s, &at, batch(0, per_page));
    assert!(
        statuses(&v).iter().all(|s| s == "accepted"),
        "{:?}",
        statuses(&v)
    );
    push(&s, &at, batch(per_page, 1));
    let r = s
        .client
        .get(format!("{}{ITEMS}?since=0", s.base))
        .header("OpnTerm-Api", "3")
        .bearer_auth(&at)
        .send()
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let body = r.bytes().unwrap();
    assert!(body.len() < 8 * 1024 * 1024, "{}", body.len());
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), per_page);
    assert_eq!(v["has_more"], true);
    let v = pull(&s, &at, per_page as u64);
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["has_more"], false);
}

#[test]
fn migration_3_from_a_3_1_database() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().unwrap();
    let (st, _) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(st, 200);
    assert_eq!(s.stop().code(), Some(0));
    // Turn it back into exactly the 3.1 (schema 2) database (dropping what
    // migrations 3 to 30 added).
    {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        c.execute_batch(
            "ALTER TABLE users DROP COLUMN hub_moved;
             DROP TABLE workspaces;
             DROP TABLE host_shares;
             DROP TABLE workspace_log;
             DROP TABLE workspace_gone;
             DROP TABLE workspace_invites;
             DROP TABLE workspace_members;
             DROP TABLE shared_items;
             DROP TABLE shared_workspaces;
             DROP TABLE approval_held;
             DROP TABLE approvals_log;
             DROP TABLE approval_votes;
             DROP TABLE approval_boxes;
             DROP TABLE approval_requests;
             DROP TABLE approval_rules;
             DROP TABLE notify_settings;
             DROP TABLE notices;
             DROP TABLE run_history;
             DROP TABLE sign_in_failures;
             DROP TABLE account_unlocks;
             DROP TABLE device_unlocks;
             DROP TABLE webauthn_challenges;
             DROP TABLE passkeys;
             DROP INDEX users_username;
             ALTER TABLE users DROP COLUMN pending_until;
             ALTER TABLE users DROP COLUMN username;
             ALTER TABLE sessions DROP COLUMN remember_from;
             DROP TABLE discovery_switches;
             DROP TABLE discovery_log;
             DROP TABLE discovery_schedules;
             DROP TABLE discovery_devices;
             DROP TABLE discovery_networks;
             ALTER TABLE users DROP COLUMN discovery;
             DROP INDEX recovery_requests_user;
             DROP TABLE recovery_requests;
             DROP TABLE admin_recovery_grants;
             DROP TABLE admin_identities;
             DROP TABLE admin_recovery;
             ALTER TABLE users DROP COLUMN admin_escrow;
             ALTER TABLE users DROP COLUMN recovery_sealed;
             ALTER TABLE users DROP COLUMN recovery_hash;
             ALTER TABLE users DROP COLUMN signin_animation;
             DROP TABLE metrics_samples;
             DROP TABLE snippet_runs;
             DROP TABLE scheduled_snippets;
             DROP TABLE server_tunnels;
             DROP TABLE server_sessions_log;
             ALTER TABLE users DROP COLUMN server_sessions;
             DROP TABLE relay_log;
             DROP TABLE backup;
             DROP TABLE items;
             ALTER TABLE users DROP COLUMN sync_revision;
             PRAGMA user_version = 2;",
        )
        .unwrap();
    }
    let s = Server::start(dir.path(), &secret);
    let (st, v) = app_login(&s, &admin.email, PASSWORD);
    assert_eq!(st, 200, "{v}");
    // The admin got a user name from the email, and signs in with it.
    assert_eq!(v["user"]["username"], "admin", "{v}");
    let (st, v) = app_login(&s, "admin", PASSWORD);
    assert_eq!(st, 200, "{v}");
    let at = access(&v);
    assert_eq!(pull(&s, &at, 0)["server_revision"], 0);
    let v = push(&s, &at, vec![item(1, 0, 1, b"after upgrade")]);
    assert_eq!(statuses(&v), ["accepted"]);
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    let ver: u32 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(ver, 30);
}

#[test]
fn server_stores_only_opaque_items_and_logs_nothing_per_item() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    push(&s, &at, vec![item(0xfeed, 0, 1, b"ciphertext bytes")]);
    pull(&s, &at, 0);
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    let stmt = c.prepare("SELECT * FROM items").unwrap();
    let cols: Vec<&str> = stmt.column_names().collect();
    assert_eq!(
        cols,
        [
            "user_id",
            "id",
            "version",
            "revision",
            "deleted",
            "ciphertext",
            "updated",
            // Filing only: an id and which key.
            "workspace",
            "seal"
        ]
    );
    drop(stmt);
    let out = s.output().join("\n");
    assert!(out.contains("POST /v1/sync/items 200"), "{out}");
    for leak in [
        id(0xfeed),
        Uuid::from_u128(0xfeed).simple().to_string(),
        b64(b"ciphertext bytes"),
        "ciphertext bytes".to_string(),
    ] {
        assert!(!out.contains(&leak), "{leak} in log: {out}");
    }
}

// ---- workspaces with a key of their own (#131)

const WS: Uuid = Uuid::from_u128(0xa1);

fn sql(dir: &Path, sql: &str, params: impl rusqlite::Params) {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute(sql, params).unwrap();
}

fn user_of(dir: &Path) -> Uuid {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    let id: String = c
        .query_row("SELECT id FROM users", [], |r| r.get(0))
        .unwrap();
    id.parse().unwrap()
}

fn mark_moved(dir: &Path) {
    sql(dir, "UPDATE users SET hub_moved = 1", []);
}

fn add_workspace(dir: &Path, ws: Uuid, state: &str) {
    sql(
        dir,
        "INSERT INTO workspaces (user_id, id, state, key_fp, sealed, sealed_to, created)
         VALUES (?1, ?2, ?3, 'wk:00', '{}', 'SHA256:x', 1)",
        rusqlite::params![user_of(dir).to_string(), &ws.as_bytes()[..], state],
    );
}

/// `item` filed under a workspace, with the seal named.
fn filed(mut item: Value, ws: Uuid, seal: &str) -> Value {
    item["workspace"] = json!(ws);
    item["seal"] = json!(seal);
    item
}

fn with_id(mut item: Value, id: Uuid) -> Value {
    item["id"] = json!(id);
    item
}

fn key_item(ws: Uuid) -> Uuid {
    opnterm_core::workspace_key::workspace_key_id(opnterm_core::ids::WorkspaceId(ws))
}

fn info(ws: Uuid) -> Uuid {
    opnterm_core::repo::workspace_info_id(opnterm_core::ids::WorkspaceId(ws))
}

fn push_key_item(s: &Server, at: &str, ws: Uuid) {
    let v = push(
        s,
        at,
        vec![filed(
            with_id(item(0, 0, 1, b"key"), key_item(ws)),
            ws,
            "account",
        )],
    );
    assert_eq!(statuses(&v), ["accepted"]);
}

#[test]
fn an_unmoved_account_syncs_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    let v = push(&s, &at, vec![item(1, 0, 1, b"old app")]);
    assert_eq!(statuses(&v), ["accepted"]);
    let v = pull(&s, &at, 0);
    assert_eq!(v["items"][0]["seal"], "account");
    assert!(v["items"][0].get("workspace").is_none(), "{v}");
    // Naming the workspace is fine too, and it is kept.
    let v = push(
        &s,
        &at,
        vec![filed(item(2, 0, 1, b"new app"), WS, "account")],
    );
    assert_eq!(statuses(&v), ["accepted"]);
    let v = pull(&s, &at, 1);
    assert_eq!(v["items"][0]["workspace"], json!(WS));
    assert_eq!(v["items"][0]["seal"], "account");
}

#[test]
fn a_moved_account_needs_the_workspace_named() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    mark_moved(dir.path());
    let v = push(
        &s,
        &at,
        vec![
            item(1, 0, 1, b"no workspace"),
            // A workspace nobody handed over: the account has none left.
            filed(item(2, 0, 1, b"unknown workspace"), WS, "account"),
        ],
    );
    assert_eq!(
        statuses(&v),
        ["rejected:workspace_moved", "rejected:workspace_moved"]
    );
    assert_eq!(pull(&s, &at, 0)["items"], json!([]));
}

#[test]
fn a_moved_workspace_takes_only_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    add_workspace(dir.path(), WS, "moving");
    push_key_item(&s, &at, WS);
    // While it moves, both seals are taken.
    let v = push(
        &s,
        &at,
        vec![
            filed(item(1, 0, 1, b"old seal"), WS, "account"),
            filed(item(2, 0, 1, b"new seal"), WS, "workspace"),
        ],
    );
    assert_eq!(statuses(&v), ["accepted", "accepted"]);
    sql(dir.path(), "UPDATE workspaces SET state = 'moved'", []);
    let v = push(
        &s,
        &at,
        vec![
            filed(item(1, 1, 2, b"old seal again"), WS, "account"),
            filed(item(1, 1, 2, b"new seal"), WS, "workspace"),
            // An app that names no workspace can't undo the seal.
            item(2, 1, 2, b"no workspace"),
        ],
    );
    assert_eq!(
        statuses(&v),
        [
            "rejected:workspace_moved",
            "accepted",
            "rejected:workspace_moved"
        ]
    );
    let v = pull(&s, &at, 3);
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["seal"], "workspace");
    assert_eq!(items[0]["workspace"], json!(WS));
    // A conflict says how its copy is sealed, too.
    let v = push(
        &s,
        &at,
        vec![filed(item(1, 1, 2, b"late"), WS, "workspace")],
    );
    assert_eq!(v["results"][0]["current"]["seal"], "workspace");
    assert_eq!(v["results"][0]["current"]["workspace"], json!(WS));
}

#[test]
fn workspace_seal_needs_a_registered_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    let mut nowhere = item(1, 0, 1, b"x");
    nowhere["seal"] = json!("workspace");
    let named = filed(item(1, 0, 1, b"x"), WS, "workspace");
    let v = push(&s, &at, vec![nowhere, named.clone()]);
    assert_eq!(
        statuses(&v),
        ["rejected:bad_request", "rejected:bad_request"]
    );
    // Registered, but no device could open it yet: its key item comes first.
    add_workspace(dir.path(), WS, "moving");
    let v = push(&s, &at, vec![named.clone()]);
    assert_eq!(statuses(&v), ["rejected:bad_request"]);
    push_key_item(&s, &at, WS);
    assert_eq!(statuses(&push(&s, &at, vec![named])), ["accepted"]);
    // Another account's workspace is as unknown as none.
    let b = second_user(&s, dir.path(), "b@example.com");
    let v = push(&s, &b, vec![filed(item(9, 0, 1, b"x"), WS, "workspace")]);
    assert_eq!(statuses(&v), ["rejected:bad_request"]);
}

#[test]
fn the_look_stays_account_sealed() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    mark_moved(dir.path());
    let look = opnterm_core::look::account_look_workspace(opnterm_core::ids::AccountId(user_of(
        dir.path(),
    )));
    let v = push(
        &s,
        &at,
        vec![filed(item(1, 0, 1, b"look"), look.0, "account")],
    );
    assert_eq!(statuses(&v), ["accepted"]);
}

#[test]
fn the_key_item_is_written_once() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    mark_moved(dir.path());
    add_workspace(dir.path(), WS, "moved");
    push_key_item(&s, &at, WS);
    let key = |base, seal| {
        filed(
            with_id(item(0, base, base + 1, b"k2"), key_item(WS)),
            WS,
            seal,
        )
    };
    let mut gone = key(1, "account");
    gone["deleted"] = json!(true);
    let v = push(
        &s,
        &at,
        vec![
            key(1, "account"),
            gone,
            key(1, "workspace"),
            key(0, "account"),
        ],
    );
    // A second device that made its own key learns which one was kept.
    assert_eq!(
        statuses(&v),
        [
            "rejected:bad_request",
            "rejected:bad_request",
            "rejected:bad_request",
            "conflict"
        ]
    );
    assert_eq!(unb64(&v["results"][3]["current"]["ciphertext"]), b"key");
}

#[test]
fn a_workspace_deletion_marker_may_use_the_account_key() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    mark_moved(dir.path());
    add_workspace(dir.path(), WS, "moved");
    let name = |deleted: bool| {
        let base = if deleted {
            tombstone(0, 0, 1)
        } else {
            item(0, 0, 1, b"name")
        };
        filed(with_id(base, info(WS)), WS, "account")
    };
    let v = push(&s, &at, vec![name(false), name(true)]);
    assert_eq!(statuses(&v), ["rejected:workspace_moved", "accepted"]);
}

#[test]
fn old_rows_pull_as_account_sealed() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    sql(
        dir.path(),
        "INSERT INTO items (user_id, id, version, revision, deleted, ciphertext, updated)
         VALUES (?1, ?2, 1, 1, 0, x'01', 1)",
        rusqlite::params![
            user_of(dir.path()).to_string(),
            &Uuid::from_u128(1).as_bytes()[..]
        ],
    );
    let v = pull(&s, &at, 0);
    assert_eq!(v["items"][0]["seal"], "account");
    assert!(v["items"][0].get("workspace").is_none(), "{v}");
}

#[test]
fn an_old_app_is_told_to_update() {
    let dir = tempfile::tempdir().unwrap();
    let (s, at) = admin_server(dir.path());
    let r = s
        .client
        .get(format!("{}{ITEMS}", s.base))
        .header("OpnTerm-Api", "1")
        .bearer_auth(&at)
        .send()
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
    let v: Value = serde_json::from_str(&r.text().unwrap()).unwrap();
    assert_eq!(code(&v), "unsupported_api_version");
    assert_eq!(v["message"], opnterm_proto::hub::UPDATE_TO_SYNC);
}
