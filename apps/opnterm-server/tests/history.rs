// SPDX-License-Identifier: AGPL-3.0-or-later
//! Run history (#108) against the real `opnterm-server` binary.
mod common;

use common::*;
use opnterm_proto::history::{MAX_ACCOUNT_BYTES, MAX_ENTRY_BYTES};
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn now_ms() -> i64 {
    now() * 1000
}

fn put(s: &Server, at: &str, n: u128, when: i64, data: &[u8]) -> (u16, Value) {
    s.put_auth(
        &format!("/v1/history/{}", id(n)),
        at,
        &json!({ "at": when, "ciphertext": b64(data) }),
    )
}

fn put_ok(s: &Server, at: &str, n: u128, when: i64, data: &[u8]) {
    let (st, v) = put(s, at, n, when, data);
    assert_eq!(st, 200, "{v}");
}

fn page(s: &Server, at: &str, query: &str) -> Value {
    let (st, v) = s.get_auth(&format!("/v1/history?{query}"), at);
    assert_eq!(st, 200, "{v}");
    v
}

/// The ids of a page, as the numbers given to [`id`].
fn ids(v: &Value) -> Vec<u128> {
    v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            Uuid::parse_str(e["id"].as_str().unwrap())
                .unwrap()
                .as_u128()
        })
        .collect()
}

fn admin(dir: &Path) -> (Server, String) {
    let (s, _, v) = with_admin(dir);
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
fn store_replace_page_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a) = admin(dir.path());
    let t = now_ms() - 60_000;
    assert_eq!(ids(&page(&s, &a, "")), Vec::<u128>::new());

    // Two at the same time: the larger id is newer.
    put_ok(&s, &a, 1, t, b"one");
    put_ok(&s, &a, 2, t + 10, b"two");
    put_ok(&s, &a, 3, t + 10, b"three");
    put_ok(&s, &a, 4, t + 20, b"four");
    let v = page(&s, &a, "");
    assert_eq!(ids(&v), vec![4, 3, 2, 1]);
    assert_eq!(v["more"], false);
    assert_eq!(unb64(&v["entries"][0]["ciphertext"]), b"four");
    assert_eq!(v["entries"][0]["at"], t + 20);

    // Pages of two, carrying on from the last one's (at, id).
    let v = page(&s, &a, "limit=2");
    assert_eq!((ids(&v), v["more"].clone()), (vec![4, 3], json!(true)));
    let v = page(
        &s,
        &a,
        &format!("before={}&before_id={}&limit=2", t + 10, id(3)),
    );
    assert_eq!((ids(&v), v["more"].clone()), (vec![2, 1], json!(false)));

    // Replacing keeps one entry with the new content and time.
    put_ok(&s, &a, 1, t + 30, b"one, ended");
    let v = page(&s, &a, "");
    assert_eq!(ids(&v), vec![1, 4, 3, 2]);
    assert_eq!(unb64(&v["entries"][0]["ciphertext"]), b"one, ended");

    let (st, _) = s.delete_auth(&format!("/v1/history/{}", id(4)), &a);
    assert_eq!(st, 200);
    // Deleting one already gone is fine (another device did it).
    let (st, _) = s.delete_auth(&format!("/v1/history/{}", id(4)), &a);
    assert_eq!(st, 200);
    assert_eq!(ids(&page(&s, &a, "")), vec![1, 3, 2]);

    let (st, _) = s.delete_auth("/v1/history", &a);
    assert_eq!(st, 200);
    assert_eq!(ids(&page(&s, &a, "")), Vec::<u128>::new());
}

#[test]
fn each_account_sees_only_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a) = admin(dir.path());
    let b = second_user(&s, dir.path(), "b@example.com");
    let t = now_ms();
    put_ok(&s, &a, 1, t, b"a's");
    // The same id from another account is its own entry.
    put_ok(&s, &b, 1, t, b"b's");
    put_ok(&s, &b, 2, t, b"b's too");
    assert_eq!(ids(&page(&s, &a, "")), vec![1]);
    assert_eq!(unb64(&page(&s, &a, "")["entries"][0]["ciphertext"]), b"a's");
    assert_eq!(ids(&page(&s, &b, "")), vec![2, 1]);
    // b clearing theirs leaves a's.
    s.delete_auth("/v1/history", &b);
    assert_eq!(ids(&page(&s, &a, "")), vec![1]);
    // Signed out: nothing.
    let (st, _) = s.get("/v1/history");
    assert_eq!(st, 401);
}

#[test]
fn refuses_what_it_should() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a) = admin(dir.path());
    let t = now_ms();
    let (st, v) = put(&s, &a, 1, t, &vec![1u8; MAX_ENTRY_BYTES + 1]);
    assert_eq!((st, v["code"].as_str()), (413, Some("payload_too_large")));
    put_ok(&s, &a, 1, t, &vec![1u8; MAX_ENTRY_BYTES]);
    let (st, _) = put(&s, &a, 2, t, b"");
    assert_eq!(st, 400);
    // Two days ahead of the server's clock.
    let (st, _) = put(&s, &a, 3, t + 2 * DAY_MS, b"x");
    assert_eq!(st, 400);
    let (st, _) = s.put_auth(
        "/v1/history/not-an-id",
        &a,
        &json!({ "at": t, "ciphertext": b64(b"x") }),
    );
    assert_eq!(st, 404);
    for q in ["before=5", "limit=0", "limit=x", "other=1"] {
        let (st, _) = s.get_auth(&format!("/v1/history?{q}"), &a);
        assert_eq!(st, 400, "{q}");
    }
}

#[test]
fn old_entries_go_and_the_admin_sets_how_long() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a) = admin(dir.path());
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["history_days"], 90);
    let (_, set) = s.get_auth("/v1/admin/settings", &a);
    assert_eq!(set["history_days"], 90);

    let t = now_ms();
    // Past 90 days: accepted, not kept.
    put_ok(&s, &a, 1, t - 91 * DAY_MS, b"too old");
    put_ok(&s, &a, 2, t - 10 * DAY_MS, b"ten days");
    put_ok(&s, &a, 3, t - DAY_MS, b"yesterday");
    assert_eq!(ids(&page(&s, &a, "")), vec![3, 2]);

    for bad in [0, 366] {
        let (st, _) = s.put_auth(
            "/v1/admin/settings",
            &a,
            &json!({"registration_open": false, "require_2fa": false, "history_days": bad}),
        );
        assert_eq!(st, 400, "{bad}");
    }
    // Five days: the ten-day-old entry goes at once.
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false, "history_days": 5}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["history_days"], 5);
    assert_eq!(ids(&page(&s, &a, "")), vec![3]);
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["history_days"], 5);
    // Saving the other settings without it leaves it.
    let (_, v) = s.put_auth(
        "/v1/admin/settings",
        &a,
        &json!({"registration_open": false, "require_2fa": false}),
    );
    assert_eq!(v["history_days"], 5);
}

#[test]
fn past_the_account_cap_the_oldest_go() {
    let dir = tempfile::tempdir().unwrap();
    let (s, a) = admin(dir.path());
    let t = now_ms() - DAY_MS;
    let fit = (MAX_ACCOUNT_BYTES / MAX_ENTRY_BYTES as u64) as u128;
    let big = vec![7u8; MAX_ENTRY_BYTES];
    for n in 1..=fit {
        put_ok(&s, &a, n, t + n as i64, &big);
    }
    let count = |s: &Server| {
        let mut n = 0;
        let mut q = String::from("limit=500");
        loop {
            let v = page(s, &a, &q);
            let es = v["entries"].as_array().unwrap();
            n += es.len();
            if v["more"] != true {
                return (n, ids(&v).last().copied());
            }
            let last = es.last().unwrap();
            q = format!(
                "limit=500&before={}&before_id={}",
                last["at"],
                last["id"].as_str().unwrap()
            );
        }
    };
    assert_eq!(count(&s), (fit as usize, Some(1)));
    // One more: the oldest goes.
    put_ok(&s, &a, fit + 1, t + fit as i64 + 1, &big);
    assert_eq!(count(&s), (fit as usize, Some(2)));
}
