// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_proto::*;
use serde_json::json;
use uuid::Uuid;

fn item() -> SyncItem {
    SyncItem {
        id: Uuid::from_u128(7),
        version: 3,
        revision: 42,
        ciphertext: B64::new(vec![1, 2, 3, 4]),
        workspace: None,
        seal: Seal::Account,
    }
}

#[test]
fn push_result_tagged_by_status() {
    let r = PushResult::Conflict { current: item() };
    let v = serde_json::to_value(&r).unwrap();
    assert_eq!(
        v,
        json!({
            "status": "conflict",
            "current": {
                "id": "00000000-0000-0000-0000-000000000007",
                "version": 3,
                "revision": 42,
                "ciphertext": "AQIDBA",
                "seal": "account",
            }
        })
    );
    assert_eq!(serde_json::from_value::<PushResult>(v).unwrap(), r);

    let id = Uuid::from_u128(9);
    for (r, status) in [
        (PushResult::Accepted { id, revision: 5 }, "accepted"),
        (
            PushResult::Rejected {
                id,
                code: ErrorCode::QuotaExceeded,
            },
            "rejected",
        ),
    ] {
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["status"], status, "{v}");
        assert_eq!(serde_json::from_value::<PushResult>(v).unwrap(), r);
    }
    let v = serde_json::to_value(PushResult::Rejected {
        id,
        code: ErrorCode::PayloadTooLarge,
    })
    .unwrap();
    assert_eq!(v["code"], "payload_too_large");
}

#[test]
fn push_and_pull_bodies_round_trip() {
    let req = PushRequest {
        items: vec![PushItem {
            id: Uuid::from_u128(1),
            base_version: 0,
            version: 1,
            deleted: false,
            ciphertext: B64::new(vec![9; 3]),
            workspace: None,
            seal: Seal::Account,
        }],
    };
    let v = serde_json::to_value(&req).unwrap();
    assert_eq!(v["items"][0]["deleted"], false);
    assert_eq!(serde_json::from_value::<PushRequest>(v).unwrap(), req);

    let res = PullResponse {
        items: vec![item()],
        server_revision: 42,
        has_more: false,
        rolled_back: None,
    };
    let s = serde_json::to_string(&res).unwrap();
    assert_eq!(serde_json::from_str::<PullResponse>(&s).unwrap(), res);

    let res = PushResponse {
        results: vec![PushResult::Accepted {
            id: Uuid::from_u128(1),
            revision: 43,
        }],
        server_revision: 43,
    };
    let s = serde_json::to_string(&res).unwrap();
    assert_eq!(serde_json::from_str::<PushResponse>(&s).unwrap(), res);
}

#[test]
fn sync_item_debug_redacts_ciphertext() {
    let mut it = item();
    it.ciphertext = B64::new(b"secret host name".to_vec());
    let d = format!("{it:?}");
    assert!(d.contains("B64(<16 bytes>)"), "{d}");
    assert!(!d.contains("secret"), "{d}");
    let p = PushItem {
        id: it.id,
        base_version: 0,
        version: 1,
        deleted: false,
        ciphertext: it.ciphertext.clone(),
        workspace: None,
        seal: Seal::Account,
    };
    assert!(!format!("{p:?}").contains("secret"));
}

#[test]
fn new_error_codes_round_trip_and_map_to_413() {
    for (code, s) in [
        (ErrorCode::QuotaExceeded, "\"quota_exceeded\""),
        (ErrorCode::PayloadTooLarge, "\"payload_too_large\""),
    ] {
        assert_eq!(serde_json::to_string(&code).unwrap(), s);
        assert_eq!(serde_json::from_str::<ErrorCode>(s).unwrap(), code);
        assert_eq!(code.http_status(), 413);
    }
}

#[test]
fn pull_query_string() {
    let q = PullQuery {
        since: 17,
        limit: 200,
    };
    assert_eq!(q.to_query(), "since=17&limit=200");
    assert_eq!(PullQuery::parse(&q.to_query()), Some(q));
    assert_eq!(PullQuery::parse(""), Some(PullQuery::default()));
    assert_eq!(
        PullQuery::parse("since=5&x=y"),
        Some(PullQuery {
            since: 5,
            limit: sync_limits::DEFAULT_PULL_LIMIT
        })
    );
    assert_eq!(PullQuery::parse("since=-1"), None);
    assert_eq!(PullQuery::parse("since=abc"), None);
    assert_eq!(PullQuery::parse("limit="), None);
}

#[test]
fn sync_paths() {
    assert_eq!(paths::SYNC_ITEMS, "/v1/sync/items");
}

#[test]
fn a_full_page_fits_the_body_and_response_caps() {
    use sync_limits::*;
    // A push of max-size items up to PAGE_MAX_BYTES, as base64 JSON.
    let n = PAGE_MAX_BYTES / MAX_ITEM_BYTES;
    let req = PushRequest {
        items: (0..n)
            .map(|i| PushItem {
                id: Uuid::from_u128(i as u128),
                base_version: u64::MAX - 1,
                version: u64::MAX,
                deleted: false,
                ciphertext: B64::new(vec![0xab; MAX_ITEM_BYTES]),
                workspace: None,
                seal: Seal::Account,
            })
            .collect(),
    };
    let len = serde_json::to_vec(&req).unwrap().len();
    assert!(len < PUSH_BODY_LIMIT, "{len}");
    // The app's response cap is 8 MiB.
    let res = PullResponse {
        items: (0..n)
            .map(|i| SyncItem {
                id: Uuid::from_u128(i as u128),
                version: u64::MAX,
                revision: u64::MAX,
                ciphertext: B64::new(vec![0xab; MAX_ITEM_BYTES]),
                workspace: None,
                seal: Seal::Account,
            })
            .collect(),
        server_revision: u64::MAX,
        has_more: true,
        rolled_back: None,
    };
    let len = serde_json::to_vec(&res).unwrap().len();
    assert!(len < 8 * 1024 * 1024, "{len}");
}

#[test]
fn older_sync_items_still_parse() {
    let i: SyncItem = serde_json::from_value(json!({
        "id": Uuid::from_u128(7), "version": 2, "revision": 5, "ciphertext": "AAAA",
    }))
    .unwrap();
    assert_eq!((i.workspace, i.seal), (None, Seal::Account));
}

#[test]
fn seal_round_trips() {
    let p = PushItem {
        id: Uuid::from_u128(7),
        base_version: 0,
        version: 1,
        deleted: false,
        ciphertext: B64::new(vec![1]),
        workspace: Some(Uuid::from_u128(8)),
        seal: Seal::Workspace,
    };
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(v["seal"], "workspace");
    assert_eq!(v["workspace"], json!(Uuid::from_u128(8)));
    assert_eq!(serde_json::from_value::<PushItem>(v).unwrap(), p);
}
