// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceRepo;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::{RecordKind, Store};
use opnterm_core::sync_store::{Applied, ConflictNotice, ConflictReason, LocalRecord};
use opnterm_vault::{KdfParams, UnlockedVault, create_vault};
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

fn setup(store: &Store) -> (WorkspaceId, Uuid, UnlockedVault) {
    let (vault, header, _rk) = create_vault("correct horse battery", KDF).unwrap();
    let ws = Workspace {
        id: WorkspaceId::new(),
        name: "w".into(),
        kind: WorkspaceKind::Server {
            url: "https://example.test".into(),
        },
        defaults: HostSettings::default(),
    };
    store.create_workspace(&ws, &header).unwrap();
    let account = Uuid::new_v4();
    store.set_workspace_account(ws.id, Some(account)).unwrap();
    (ws.id, account, vault)
}

fn host(ws: WorkspaceId, name: &str) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: "10.0.0.1".into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn agreed(r: LocalRecord) -> Applied {
    let ct = vec![r.version as u8; 8];
    Applied::agreed(r, ct)
}

#[test]
fn new_and_edited_records_are_dirty() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    let mut h = host(ws, "a");
    repo.save_host(&h).unwrap();
    let dirty = repo.dirty_records().unwrap();
    assert_eq!(dirty.len(), 1);
    assert_eq!(dirty[0].kind, RecordKind::Host);
    assert_eq!(dirty[0].version, 1);
    let v: serde_json::Value = serde_json::from_slice(&dirty[0].payload).unwrap();
    assert_eq!(v["name"], "a");

    repo.apply_synced(&[agreed(dirty[0].clone())], Some(7))
        .unwrap();
    assert!(repo.dirty_records().unwrap().is_empty());

    h.name = "b".into();
    repo.save_host(&h).unwrap();
    let dirty = repo.dirty_records().unwrap();
    assert_eq!(dirty.len(), 1);
    assert_eq!(dirty[0].version, 2);

    repo.delete(h.id.0).unwrap();
    let dirty = repo.dirty_records().unwrap();
    assert!(dirty[0].deleted && dirty[0].payload.is_empty());
}

#[test]
fn created_then_deleted_before_sync_is_not_dirty() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    let h = host(ws, "a");
    repo.save_host(&h).unwrap();
    repo.delete(h.id.0).unwrap();
    assert!(repo.dirty_records().unwrap().is_empty());
}

#[test]
fn apply_synced_clears_dirty_and_sets_base() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    assert_eq!(repo.server_revision().unwrap(), 0);
    // A record pulled from the server that this device never had.
    let id = Uuid::new_v4();
    let rec = LocalRecord {
        workspace: ws,
        id,
        kind: RecordKind::Snippet,
        version: 4,
        deleted: false,
        payload: serde_json::to_vec(&Snippet {
            save_output: false,
            hosts: Vec::new(),
            id: SnippetId(id),
            workspace: ws,
            name: "s".into(),
            body: "b".into(),
            profile: None,
            order_key: OrderKey::first(),
            folder: String::new(),
        })
        .unwrap(),
        updated_at_ms: 1_700_000_000_123,
    };
    repo.apply_synced(
        &[Applied::agreed(rec.clone(), b"sealed".to_vec())],
        Some(42),
    )
    .unwrap();
    assert_eq!(repo.server_revision().unwrap(), 42);
    assert_eq!(repo.sync_base(id).unwrap(), Some((4, b"sealed".to_vec())));
    assert_eq!(repo.record(id).unwrap(), Some(rec));
    assert_eq!(repo.snippets().unwrap()[0].name, "s");
    assert!(repo.dirty_records().unwrap().is_empty());
    assert!(
        store
            .last_sync(store.workspace_account(ws).unwrap().unwrap())
            .unwrap()
            .is_some()
    );

    // A pulled tombstone hides the record and stays clean.
    let tomb = LocalRecord {
        version: 5,
        deleted: true,
        payload: Vec::new(),
        ..repo.record(id).unwrap().unwrap()
    };
    repo.apply_synced(&[agreed(tomb)], None).unwrap();
    assert!(repo.snippets().unwrap().is_empty());
    assert!(repo.dirty_records().unwrap().is_empty());
    assert_eq!(repo.server_revision().unwrap(), 42);
}

#[test]
fn apply_synced_is_atomic() {
    let store = Store::open_in_memory().unwrap();
    let (ws, account, vault) = setup(&store);
    let (other, _, _) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: other,
    };
    let foreign = host(other, "x");
    repo.save_host(&foreign).unwrap();

    let good = LocalRecord {
        workspace: ws,
        id: Uuid::new_v4(),
        kind: RecordKind::Folder,
        version: 1,
        deleted: false,
        payload: b"{}".to_vec(),
        updated_at_ms: 1,
    };
    // Same id as a record of another workspace: must fail the whole batch.
    let bad = LocalRecord {
        id: foreign.id.0,
        kind: RecordKind::Host,
        ..good.clone()
    };
    assert!(
        store
            .apply_synced(
                &vault,
                &[agreed(good.clone()), agreed(bad)],
                Some((account, 9))
            )
            .is_err()
    );
    assert_eq!(store.sync_record(&vault, ws, good.id).unwrap(), None);
    assert_eq!(store.sync_base(ws, good.id).unwrap(), None);
    assert_eq!(store.server_revision(account).unwrap(), 0);

    // A device-local kind is refused the same way.
    let local_only = LocalRecord {
        id: Uuid::new_v4(),
        kind: RecordKind::ServerSession,
        ..good.clone()
    };
    assert!(
        store
            .apply_synced(&vault, &[agreed(good.clone()), agreed(local_only)], None)
            .is_err()
    );
    assert_eq!(store.sync_record(&vault, ws, good.id).unwrap(), None);
}

#[test]
fn server_session_and_conflicts_never_dirty() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    repo.save_server_session(&ServerSessionRecord {
        email: "a@b.c".into(),
        user_id: Uuid::new_v4(),
        refresh_token: "secret-token".into(),
        device_name: "mac".into(),
        sessions_key: None,
    })
    .unwrap();
    let id = repo
        .save_conflict(&ConflictNotice {
            record_id: Uuid::new_v4(),
            kind: "host".into(),
            label: "router".into(),
            lost_payload: serde_json::json!({"name": "router"}),
            reason: ConflictReason::BothEdited,
            at: 5,
        })
        .unwrap();
    assert!(repo.dirty_records().unwrap().is_empty());
    assert_eq!(repo.conflicts().unwrap().len(), 1);
    repo.dismiss_conflict(id).unwrap();
    assert!(repo.conflicts().unwrap().is_empty());
}

#[test]
fn is_synced_allowlist_exact() {
    let synced: Vec<&str> = RecordKind::ALL
        .into_iter()
        .filter(|k| k.is_synced())
        .map(|k| k.as_str())
        .collect();
    assert_eq!(
        synced,
        [
            "folder",
            "host",
            "credential",
            "known_host",
            "workspace_defaults",
            "snippet",
            "workspace_info",
            "network",
            "look",
            "skin",
            "script",
            "destination",
            "workspace_key"
        ]
    );
    for k in RecordKind::ALL {
        assert_eq!(RecordKind::parse(k.as_str()), Some(k));
    }
    assert_eq!(RecordKind::parse("nope"), None);
}

#[test]
fn migration_2_keeps_existing_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let (vault, header, _rk) = create_vault("correct horse battery", KDF).unwrap();
    let ws = WorkspaceId::new();
    let h = host(ws, "old");
    {
        // A version-1 database, as 3.1 wrote it (seconds in updated_at).
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "CREATE TABLE workspaces(id BLOB PRIMARY KEY, name TEXT NOT NULL,
                kind TEXT NOT NULL, vault_header TEXT NOT NULL);
             CREATE TABLE records(id BLOB PRIMARY KEY, workspace BLOB NOT NULL,
                kind TEXT NOT NULL, version INTEGER NOT NULL, format INTEGER NOT NULL,
                ciphertext BLOB NOT NULL, updated_at INTEGER NOT NULL,
                deleted INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX records_workspace_kind ON records(workspace, kind);
             PRAGMA user_version = 1;",
        )
        .unwrap();
        c.execute(
            "INSERT INTO workspaces VALUES (?1, 'w', '\"Local\"', ?2)",
            rusqlite::params![
                ws.0.as_bytes().as_slice(),
                serde_json::to_string(&header).unwrap()
            ],
        )
        .unwrap();
        let ct = vault.encrypt_item(h.id.0, 3, &serde_json::to_vec(&h).unwrap());
        c.execute(
            "INSERT INTO records VALUES (?1, ?2, 'host', 3, 1, ?3, 1700000000, 0)",
            rusqlite::params![h.id.0.as_bytes().as_slice(), ws.0.as_bytes().as_slice(), ct],
        )
        .unwrap();
    }
    let store = Store::open(&path).unwrap();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    assert_eq!(repo.hosts().unwrap(), vec![h.clone()]);
    assert_eq!(store.workspace_account(ws).unwrap(), None);
    let rec = repo.record(h.id.0).unwrap().unwrap();
    assert_eq!(rec.updated_at_ms, 1_700_000_000_000, "seconds became ms");
    assert_eq!(rec.version, 3);
    let v: u32 = store
        .conn_for_tests()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, 6, "upgraded to the newest version");
}

#[test]
fn snapshot_excludes_conflicts() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    repo.save_host(&host(ws, "kept")).unwrap();
    repo.save_conflict(&ConflictNotice {
        record_id: Uuid::new_v4(),
        kind: "host".into(),
        label: "lost".into(),
        lost_payload: serde_json::json!({"name": "lost"}),
        reason: ConflictReason::DeletedElsewhere,
        at: 1,
    })
    .unwrap();
    let snap = repo.snapshot().unwrap();
    assert_eq!(snap.hosts.len(), 1);
    let json = format!("{snap:?}");
    assert!(!json.contains("lost"));
}

#[test]
fn local_saves_are_stamped_in_ms() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    let h = host(ws, "a");
    repo.save_host(&h).unwrap();
    let r = repo.record(h.id.0).unwrap().unwrap();
    assert!(r.updated_at_ms > 1_000_000_000_000, "{}", r.updated_at_ms);
}

#[test]
fn unknown_fields_survive_an_older_app_edit() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    // A newer app wrote this host with fields this app does not know.
    let mut h = host(ws, "a");
    let mut json = serde_json::to_value(&h).unwrap();
    json["future_field"] = serde_json::json!({"x": 1});
    json["settings"]["future_setting"] = serde_json::json!(true);
    repo.apply_synced(
        &[agreed(LocalRecord {
            workspace: ws,
            id: h.id.0,
            kind: RecordKind::Host,
            version: 3,
            deleted: false,
            payload: serde_json::to_vec(&json).unwrap(),
            updated_at_ms: 1,
        })],
        None,
    )
    .unwrap();
    // This app reads it fine and edits it.
    assert_eq!(repo.hosts().unwrap()[0].name, "a");
    h.name = "edited".into();
    repo.save_host(&h).unwrap();
    let dirty = repo.dirty_records().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&dirty[0].payload).unwrap();
    assert_eq!(v["name"], "edited");
    assert_eq!(v["future_field"], serde_json::json!({"x": 1}));
    assert_eq!(v["settings"]["future_setting"], true);
    // A delete drops everything, unknown fields too.
    repo.delete(h.id.0).unwrap();
    repo.save_host(&h).unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(&repo.record(h.id.0).unwrap().unwrap().payload).unwrap();
    assert!(v.get("future_field").is_none());
}

/// Items saved while hosts and folders had a "Server sessions" setting
/// (0.6 and before) load, and an edit here leaves it for the apps that
/// still read it.
#[test]
fn old_items_with_the_setting_still_load() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    for value in ["Off", "PerSession", "Stored"] {
        let mut h = host(ws, value);
        let mut json = serde_json::to_value(&h).unwrap();
        assert!(json["settings"].get("server_sessions").is_none());
        let old = serde_json::json!({ "Value": value });
        json["settings"]["server_sessions"] = old.clone();
        repo.apply_synced(
            &[agreed(LocalRecord {
                workspace: ws,
                id: h.id.0,
                kind: RecordKind::Host,
                version: 3,
                deleted: false,
                payload: serde_json::to_vec(&json).unwrap(),
                updated_at_ms: 1,
            })],
            None,
        )
        .unwrap();
        let read = repo.hosts().unwrap();
        assert!(read.contains(&h), "{value}");
        h.name = "edited".into();
        repo.save_host(&h).unwrap();
        let v: serde_json::Value =
            serde_json::from_slice(&repo.record(h.id.0).unwrap().unwrap().payload).unwrap();
        assert_eq!(v["name"], "edited");
        assert_eq!(v["settings"]["server_sessions"], old);
    }
}

/// Every synced model writes every field (a missing key must only ever
/// mean an app that does not know the field): no `skip_serializing`.
#[test]
fn synced_models_never_skip_fields() {
    for (name, src) in [
        ("model.rs", include_str!("../src/model.rs")),
        ("repo.rs", include_str!("../src/repo.rs")),
        ("forward.rs", include_str!("../src/forward.rs")),
        ("order.rs", include_str!("../src/order.rs")),
        ("algorithms.rs", include_str!("../src/algorithms.rs")),
        ("secret.rs", include_str!("../src/secret.rs")),
        ("ids.rs", include_str!("../src/ids.rs")),
    ] {
        assert!(
            !src.contains("skip_serializing"),
            "{name} skips a field when serializing"
        );
    }
    // And a host with every option empty still names each field.
    let ws = WorkspaceId::new();
    let v = serde_json::to_value(host(ws, "a")).unwrap();
    for k in [
        "id",
        "workspace",
        "folder",
        "name",
        "protocol",
        "address",
        "port",
        "order_key",
        "settings",
    ] {
        assert!(v.get(k).is_some(), "{k}");
    }
    for k in [
        "credential",
        "jump_host",
        "forwards",
        "remote_forwards",
        "forwards_off",
        "remote_forwards_off",
        "proxy_command",
        "start_tunnels",
    ] {
        assert!(v["settings"].get(k).is_some(), "settings.{k}");
    }
}

#[test]
fn merge_result_stays_dirty_on_the_new_base() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    let h = host(ws, "a");
    repo.save_host(&h).unwrap();
    let mut r = repo.record(h.id.0).unwrap().unwrap();
    r.version = 6;
    repo.apply_synced(
        &[Applied {
            record: r,
            synced_version: 5,
            base_ciphertext: b"server v5".to_vec(),
            only_if_version: None,
        }],
        None,
    )
    .unwrap();
    assert_eq!(
        repo.sync_base(h.id.0).unwrap(),
        Some((5, b"server v5".to_vec()))
    );
    let dirty = repo.dirty_records().unwrap();
    assert_eq!(dirty.len(), 1);
    assert_eq!(dirty[0].version, 6);
}

#[test]
fn push_answer_keeps_a_newer_local_edit() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    let mut h = host(ws, "pushed");
    repo.save_host(&h).unwrap();
    let pushed = repo.record(h.id.0).unwrap().unwrap();
    // Edited while the push was on its way.
    h.name = "newer".into();
    repo.save_host(&h).unwrap();
    repo.apply_synced(
        &[Applied {
            only_if_version: Some(pushed.version),
            ..Applied::agreed(pushed, b"v1".to_vec())
        }],
        None,
    )
    .unwrap();
    assert_eq!(repo.hosts().unwrap()[0].name, "newer");
    assert_eq!(repo.sync_base(h.id.0).unwrap(), Some((1, b"v1".to_vec())));
    assert_eq!(repo.dirty_records().unwrap()[0].version, 2);
}

#[test]
fn skipped_kinds_note() {
    use opnterm_core::sync_store::SkippedKinds;
    let mut s = SkippedKinds::default();
    assert!(!s.now_known());
    s.add(40, "future_kind");
    s.add(12, "future_kind");
    s.add(90, "another_kind");
    assert_eq!(s.from_revision, 12, "the lowest revision");
    assert_eq!(s.kinds, ["another_kind", "future_kind"]);
    assert!(!s.now_known());
    s.add(99, "host");
    assert!(s.now_known(), "this version knows hosts");
    // Capped: a server cannot grow the note without bound.
    let mut many = SkippedKinds::default();
    for i in 0..100 {
        many.add(i + 1, &format!("kind_{i:03}_{}", "x".repeat(200)));
    }
    assert_eq!(many.kinds.len(), 32);
    assert!(many.kinds.iter().all(|k| k.chars().count() <= 64));
    assert_eq!(many.from_revision, 1);
    let mut merged = SkippedKinds::default();
    merged.add(50, "a_kind");
    merged.merge(&s);
    assert_eq!(merged.from_revision, 12);
    assert_eq!(merged.kinds.len(), 4);

    // Stored per account; none is None.
    let store = Store::open_in_memory().unwrap();
    let account = uuid::Uuid::new_v4();
    assert_eq!(store.sync_skipped(account).unwrap(), None);
    store.set_sync_skipped(account, Some(&s)).unwrap();
    assert_eq!(store.sync_skipped(account).unwrap(), Some(s));
    // It does not move the pull.
    assert_eq!(store.server_revision(account).unwrap(), 0);
    store.set_sync_skipped(account, None).unwrap();
    assert_eq!(store.sync_skipped(account).unwrap(), None);
    store
        .set_sync_skipped(account, Some(&SkippedKinds::default()))
        .unwrap();
    assert_eq!(store.sync_skipped(account).unwrap(), None);
}
