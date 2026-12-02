// SPDX-License-Identifier: GPL-3.0-or-later
//! The `metrics` host setting and the device-local Dashboard tables.
use opnterm_core::export::{ExportOptions, Selection, export};
use opnterm_core::ids::*;
use opnterm_core::inherit::{Source, folder_chain, resolve};
use opnterm_core::metrics_store::ACTIVITY_KEEP;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceRepo;
use opnterm_core::store::Store;
use opnterm_vault::{KdfParams, UnlockedVault, create_vault};
use serde::{Deserialize, Serialize};

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

/// Stands in for `opnterm_metrics::HostSample`, which this crate cannot see.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Sample {
    host: HostId,
    at_ms: i64,
    mount: String,
    cpu: f32,
}

fn sample(host: HostId, at_ms: i64, mount: &str) -> Sample {
    Sample {
        host,
        at_ms,
        mount: mount.into(),
        cpu: 12.5,
    }
}

fn workspace() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "W".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn setup(store: &Store) -> (Workspace, UnlockedVault) {
    let (vault, header, _) = create_vault("correct horse battery", KDF).unwrap();
    let ws = workspace();
    store.create_workspace(&ws, &header).unwrap();
    (ws, vault)
}

fn folder(ws: WorkspaceId) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: ws,
        parent: None,
        name: "Lab".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    }
}

fn host(ws: WorkspaceId, folder: Option<FolderId>) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder,
        name: "nas".into(),
        protocol: Protocol::Ssh,
        address: "10.0.0.5".into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

#[test]
fn metrics_setting_inherits() {
    let w = workspace();
    let mut f = folder(w.id);
    let inside = host(w.id, Some(f.id));
    let outside = host(w.id, None);
    let folders = vec![f.clone()];

    // App default: on.
    assert_eq!(
        HostSettings::app_defaults().metrics,
        Inheritable::Value(true)
    );
    let e = resolve(&outside, &folder_chain(&folders, None), &w, &[]);
    assert!(e.metrics.value);
    assert_eq!(e.metrics.source, Source::App);

    // Folder off -> its hosts off, others still on.
    f.defaults.metrics = Inheritable::Value(false);
    let folders = vec![f.clone()];
    let e = resolve(&inside, &folder_chain(&folders, Some(f.id)), &w, &[]);
    assert!(!e.metrics.value);
    assert_eq!(e.metrics.source, Source::Folder(f.id));
    let e = resolve(&outside, &folder_chain(&folders, None), &w, &[]);
    assert!(e.metrics.value);

    // A host's own value wins over the folder.
    let mut own = inside.clone();
    own.settings.metrics = Inheritable::Value(true);
    let e = resolve(&own, &folder_chain(&folders, Some(f.id)), &w, &[]);
    assert!(e.metrics.value);
    assert_eq!(e.metrics.source, Source::Host);

    // A host saved before the setting existed reads as Inherit -> on.
    let mut v = serde_json::to_value(&outside).unwrap();
    let settings = v["settings"].as_object_mut().unwrap();
    assert!(settings.remove("metrics").is_some(), "the field is written");
    let old: Host = serde_json::from_value(v).unwrap();
    assert_eq!(old.settings.metrics, Inheritable::Inherit);
    assert!(resolve(&old, &[], &w, &[]).metrics.value);
}

#[test]
fn samples_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let (a, b, gone) = (HostId::new(), HostId::new(), HostId::new());
    let ws;
    let other;
    {
        let store = Store::open(&path).unwrap();
        ws = setup(&store).0.id;
        other = setup(&store).0.id;
        store.save_sample(ws, a, &sample(a, 1, "/")).unwrap();
        store.save_sample(ws, b, &sample(b, 1, "/")).unwrap();
        // The latest sample replaces the previous one.
        store.save_sample(ws, b, &sample(b, 2, "/srv")).unwrap();
        store.save_sample(ws, gone, &sample(gone, 1, "/")).unwrap();
        store.save_sample(other, a, &sample(a, 9, "/x")).unwrap();
        // A deleted host's sample goes.
        store.delete_samples_for_host(ws, gone).unwrap();
        // A row that does not read as a sample is skipped, not an error.
        store
            .conn_for_tests()
            .execute(
                "INSERT INTO host_metrics(workspace, host, sample) VALUES (?1, ?2, 'not json')",
                rusqlite::params![
                    ws.0.as_bytes().as_slice(),
                    HostId::new().0.as_bytes().as_slice()
                ],
            )
            .unwrap();
    }
    let store = Store::open(&path).unwrap();
    let mut got: Vec<Sample> = store.samples(ws).unwrap();
    got.sort_by_key(|s| s.at_ms);
    assert_eq!(got, vec![sample(a, 1, "/"), sample(b, 2, "/srv")]);
    assert_eq!(
        store.samples::<Sample>(other).unwrap(),
        vec![sample(a, 9, "/x")]
    );

    // Removing a workspace from the device removes its samples and activity.
    store
        .log_activity(Some(other), Some(a), "host_down", None)
        .unwrap();
    store.log_activity(None, None, "app", None).unwrap();
    store.remove_workspace(other).unwrap();
    assert!(store.samples::<Sample>(other).unwrap().is_empty());
    let left = store.recent_activity(10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].kind, "app");
    assert_eq!(store.samples::<Sample>(ws).unwrap().len(), 2);
}

#[test]
fn samples_never_in_snapshot_or_export() {
    const MARK: &str = "zz-device-local-marker";
    let store = Store::open_in_memory().unwrap();
    let (ws, vault) = setup(&store);
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let h = host(ws.id, None);
    repo.save_host(&h).unwrap();
    let snap_before = repo.snapshot().unwrap();
    let dirty_before = repo.dirty_records().unwrap();
    let records = |s: &Store| -> i64 {
        s.conn_for_tests()
            .query_row("SELECT COUNT(*) FROM records", [], |r| r.get(0))
            .unwrap()
    };
    let records_before = records(&store);

    store
        .save_sample(ws.id, h.id, &sample(h.id, 5, MARK))
        .unwrap();
    store
        .log_activity(Some(ws.id), Some(h.id), MARK, Some(MARK))
        .unwrap();

    let snap = repo.snapshot().unwrap();
    assert_eq!(snap, snap_before);
    assert_eq!(
        repo.dirty_records().unwrap(),
        dirty_before,
        "nothing to sync"
    );
    assert_eq!(records(&store), records_before);
    let bytes = export(&snap, &Selection::default(), &ExportOptions::default()).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("nas"), "the export is plain JSON");
    assert!(!text.contains(MARK));
    // Still there on the device.
    assert_eq!(store.samples::<Sample>(ws.id).unwrap().len(), 1);
}

#[test]
fn activity_keeps_newest_500() {
    let store = Store::open_in_memory().unwrap();
    let ws = WorkspaceId::new();
    let h = HostId::new();
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    for i in 0..ACTIVITY_KEEP + 20 {
        let detail = format!("event {i}");
        let (w, host) = if i % 2 == 0 {
            (Some(ws), Some(h))
        } else {
            (None, None)
        };
        store
            .log_activity(w, host, "connected", Some(&detail))
            .unwrap();
    }
    assert_eq!(ACTIVITY_KEEP, 500);
    let all = store.recent_activity(10_000).unwrap();
    assert_eq!(all.len(), 500);
    // Newest first; the 20 oldest were dropped.
    assert_eq!(all[0].detail.as_deref(), Some("event 519"));
    assert_eq!(all[499].detail.as_deref(), Some("event 20"));
    assert_eq!(all[0].workspace, None);
    assert_eq!(all[1].workspace, Some(ws));
    assert_eq!(all[1].host, Some(h));
    assert_eq!(all[1].kind, "connected");
    assert!(all.iter().all(|a| a.at_ms >= before));
    let total: i64 = store
        .conn_for_tests()
        .query_row("SELECT COUNT(*) FROM activity", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 500, "pruned on insert");
    let few = store.recent_activity(3).unwrap();
    assert_eq!(few, all[..3].to_vec());
}

#[test]
fn samples_saved_together() {
    let store = Store::open_in_memory().unwrap();
    let (ws, _vault) = setup(&store);
    let (a, b) = (HostId::new(), HostId::new());
    let first = sample(a, 1, "/");
    store.save_sample(ws.id, a, &first).unwrap();
    let (a2, b1) = (sample(a, 2, "/data"), sample(b, 3, "/"));
    store.save_samples(ws.id, &[(a, &a2), (b, &b1)]).unwrap();
    let mut got: Vec<Sample> = store.samples(ws.id).unwrap();
    got.sort_by_key(|s| s.at_ms);
    assert_eq!(got, vec![a2, b1]);
    store.save_samples::<Sample>(ws.id, &[]).unwrap();
    assert_eq!(store.samples::<Sample>(ws.id).unwrap().len(), 2);
}

#[test]
fn samples_and_activity_together_and_by_workspace() {
    use opnterm_core::metrics_store::NewActivity;
    let store = Store::open_in_memory().unwrap();
    let (ws, _vault) = setup(&store);
    let other = WorkspaceId::new();
    let a = HostId::new();
    let s = sample(a, 1, "/");
    let entries = [
        NewActivity {
            host: Some(a),
            kind: "host_down".into(),
            detail: None,
        },
        NewActivity {
            host: None,
            kind: "hosts_up".into(),
            detail: Some("12".into()),
        },
    ];
    store
        .save_samples_logged(ws.id, &[(a, &s)], &entries)
        .unwrap();
    assert_eq!(store.samples::<Sample>(ws.id).unwrap(), vec![s]);
    // Many entries of another workspace do not crowd out this one's.
    for _ in 0..80 {
        store
            .log_activity(Some(other), None, "connected", None)
            .unwrap();
    }
    store.log_activity(None, None, "transfer", None).unwrap();
    let mine = store.recent_activity_in(&[ws.id], 50).unwrap();
    assert_eq!(mine.len(), 3);
    assert_eq!(mine[0].kind, "transfer");
    assert_eq!(mine[1].kind, "hosts_up");
    assert_eq!(mine[1].detail.as_deref(), Some("12"));
    assert_eq!(mine[2].workspace, Some(ws.id));
    assert_eq!(store.recent_activity_in(&[], 50).unwrap().len(), 1);
    assert_eq!(
        store.recent_activity_in(&[ws.id, other], 50).unwrap().len(),
        50
    );
    // Down in the log, then back up: no longer logged down.
    assert_eq!(store.logged_down(ws.id).unwrap(), vec![a]);
    store
        .log_activity(Some(ws.id), Some(a), "host_up", None)
        .unwrap();
    assert!(store.logged_down(ws.id).unwrap().is_empty());
}
