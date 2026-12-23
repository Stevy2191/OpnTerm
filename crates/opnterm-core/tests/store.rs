// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{KnownHostEntry, WorkspaceRepo};
use opnterm_core::secret::Secret;
use opnterm_core::store::{Store, StoreError};
use opnterm_vault::{KdfParams, UnlockedVault, VaultHeader, create_vault};

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

fn workspace(name: &str) -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: name.into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn setup(store: &Store, name: &str) -> (Workspace, UnlockedVault, VaultHeader) {
    let (vault, header, _rk) = create_vault("correct horse battery", KDF).unwrap();
    let ws = workspace(name);
    store.create_workspace(&ws, &header).unwrap();
    (ws, vault, header)
}

fn host(ws: WorkspaceId, name: &str) -> Host {
    let settings = HostSettings {
        credential: CredentialChoice::Own(Box::new(Credential {
            notes: String::new(),
            id: CredentialId::new(),
            workspace: ws,
            name: "c".into(),
            username: "admin".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: Secret::from("hunter2"),
            },
        })),
        ..Default::default()
    };
    Host {
        id: HostId::new(),
        workspace: ws,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: "10.0.0.1".into(),
        port: None,
        order_key: OrderKey::first(),
        settings,
    }
}

#[test]
fn save_and_load_host() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let h = host(ws.id, "sw01");
    repo.save_host(&h).unwrap();
    assert_eq!(repo.hosts().unwrap(), vec![h]);
    let k = KnownHostEntry {
        host: "a".into(),
        port: 22,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: "abc".into(),
    };
    repo.save_known_host(&k).unwrap();
    repo.save_known_host(&k).unwrap();
    assert_eq!(repo.known_hosts().unwrap(), vec![k]);
    assert_eq!(repo.snapshot().unwrap().hosts.len(), 1);
}

/// A save lays its keys over what is stored: the other kind of port must
/// not stay beside the new one, or the workspace no longer opens.
#[test]
fn a_serial_host_can_change_the_kind_of_port() {
    use opnterm_core::serial::{SerialDevice, UsbId};
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let adapter = SerialDevice::Adapter(UsbId {
        vid: 1,
        pid: 2,
        serial: Some("A1".into()),
        label: "Cable".into(),
    });
    let mut h = host(ws.id, "console");
    h.protocol = Protocol::Serial;
    for device in [
        adapter.clone(),
        SerialDevice::Path("COM1".into()),
        adapter,
        SerialDevice::AnyUsb,
    ] {
        h.settings.serial_device = device;
        repo.save_host(&h).unwrap();
        assert_eq!(repo.hosts().unwrap(), vec![h.clone()]);
    }
}

#[test]
fn forget_known_host_removes_every_algorithm_of_that_host() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let key = |host: &str, port: u16, alg: &str| KnownHostEntry {
        host: host.into(),
        port,
        algorithm: alg.into(),
        fingerprint_sha256: "abc".into(),
    };
    repo.save_known_host(&key("sw01", 22, "ssh-ed25519"))
        .unwrap();
    repo.save_known_host(&key("sw01", 22, "ssh-rsa")).unwrap();
    repo.save_known_host(&key("sw01", 2222, "ssh-ed25519"))
        .unwrap();
    repo.save_known_host(&key("other", 22, "ssh-ed25519"))
        .unwrap();
    assert_eq!(repo.forget_known_host("SW01", 22).unwrap(), 2);
    let left = repo.known_hosts().unwrap();
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|k| !(k.host == "sw01" && k.port == 22)));
}

#[test]
fn reopen_file_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let (ws, vault, h);
    {
        let store = Store::open(&path).unwrap();
        let s = setup(&store, "A");
        ws = s.0;
        vault = s.1;
        h = host(ws.id, "sw01");
        WorkspaceRepo {
            store: &store,
            vault: &vault,
            workspace: ws.id,
        }
        .save_host(&h)
        .unwrap();
    }
    let store = Store::open(&path).unwrap();
    let list = store.workspaces().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].0.id, ws.id);
    let vault2 = list[0].1.unlock("correct horse battery").unwrap();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault2,
        workspace: ws.id,
    };
    assert_eq!(repo.hosts().unwrap(), vec![h]);
}

#[test]
fn no_plaintext_at_rest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let store = Store::open(&path).unwrap();
    let (ws, vault, _) = setup(&store, "A");
    WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    }
    .save_host(&host(ws.id, "secret-core-sw01"))
    .unwrap();
    store.checkpoint().unwrap();
    // Scan before closing (WAL possibly present) and after.
    let wal = dir.path().join("db.sqlite-wal");
    let scan = |files: &[std::path::PathBuf]| {
        for f in files.iter().filter(|f| f.exists()) {
            let bytes = std::fs::read(f).unwrap();
            for needle in ["secret-core-sw01", "hunter2"] {
                assert!(
                    !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
                    "{needle} found in {f:?}"
                );
            }
        }
    };
    scan(&[path.clone(), wal.clone()]);
    drop(store);
    scan(&[path, wal]);
}

#[test]
fn workspaces_isolated() {
    let store = Store::open_in_memory().unwrap();
    let (a, va, _) = setup(&store, "A");
    let (b, vb, _) = setup(&store, "B");
    let ra = WorkspaceRepo {
        store: &store,
        vault: &va,
        workspace: a.id,
    };
    let rb = WorkspaceRepo {
        store: &store,
        vault: &vb,
        workspace: b.id,
    };
    ra.save_host(&host(a.id, "x")).unwrap();
    assert_eq!(ra.hosts().unwrap().len(), 1);
    assert!(rb.hosts().unwrap().is_empty());
    // Saving an id owned by another workspace is refused.
    let mut stolen = host(b.id, "y");
    stolen.id = ra.hosts().unwrap()[0].id;
    assert!(matches!(rb.save_host(&stolen), Err(StoreError::Corrupt(_))));
    assert_eq!(ra.hosts().unwrap()[0].name, "x");
}

#[test]
fn delete_is_soft_and_hidden() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let h = host(ws.id, "x");
    repo.save_host(&h).unwrap();
    repo.delete(h.id.0).unwrap();
    assert!(repo.hosts().unwrap().is_empty());
    let (deleted, version): (i64, i64) = store
        .conn_for_tests()
        .query_row("SELECT deleted, version FROM records", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((deleted, version), (1, 2));
    // Re-saving revives it with a higher version.
    repo.save_host(&h).unwrap();
    assert_eq!(repo.hosts().unwrap().len(), 1);
}

#[test]
fn newer_record_format_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let store = Store::open(&path).unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let h = host(ws.id, "x");
    repo.save_host(&h).unwrap();
    store
        .conn_for_tests()
        .execute("UPDATE records SET format = 99", [])
        .unwrap();
    assert_eq!(
        repo.hosts(),
        Err(StoreError::NewerFormat {
            found: 99,
            supported: 1
        })
    );
    let (format, version): (i64, i64) = store
        .conn_for_tests()
        .query_row("SELECT format, version FROM records", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((format, version), (99, 1));
}

#[test]
fn version_increments_per_save() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let mut h = host(ws.id, "x");
    for i in 1..=3i64 {
        h.name = format!("x{i}");
        repo.save_host(&h).unwrap();
        let v: i64 = store
            .conn_for_tests()
            .query_row("SELECT version FROM records", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, i);
    }
    assert_eq!(repo.hosts().unwrap()[0].name, "x3");
}

#[test]
fn wrong_key_is_crypto_error() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let (other, _, _) = create_vault("another long password", KDF).unwrap();
    WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    }
    .save_host(&host(ws.id, "x"))
    .unwrap();
    let bad = WorkspaceRepo {
        store: &store,
        vault: &other,
        workspace: ws.id,
    };
    assert!(matches!(bad.hosts(), Err(StoreError::Crypto(_))));
}

fn known(host: &str) -> KnownHostEntry {
    KnownHostEntry {
        host: host.into(),
        port: 22,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: "abc".into(),
    }
}

#[test]
fn same_known_host_in_two_workspaces() {
    let store = Store::open_in_memory().unwrap();
    let (a, va, _) = setup(&store, "A");
    let (b, vb, _) = setup(&store, "B");
    let ra = WorkspaceRepo {
        store: &store,
        vault: &va,
        workspace: a.id,
    };
    let rb = WorkspaceRepo {
        store: &store,
        vault: &vb,
        workspace: b.id,
    };
    ra.save_known_host(&known("sw01")).unwrap();
    rb.save_known_host(&known("sw01")).unwrap();
    assert_eq!(ra.known_hosts().unwrap().len(), 1);
    assert_eq!(rb.known_hosts().unwrap().len(), 1);
}

#[test]
fn save_known_host_twice_updates_not_duplicates() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    repo.save_known_host(&known("SW01")).unwrap();
    let mut k = known("sw01");
    k.fingerprint_sha256 = "new".into();
    repo.save_known_host(&k).unwrap();
    let list = repo.known_hosts().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].fingerprint_sha256, "new");
    let v: i64 = store
        .conn_for_tests()
        .query_row("SELECT version FROM records", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 2);
}

#[test]
fn save_with_foreign_workspace_rejected() {
    let store = Store::open_in_memory().unwrap();
    let (a, va, _) = setup(&store, "A");
    let other = WorkspaceId::new();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &va,
        workspace: a.id,
    };
    let mismatch = || Err(StoreError::Corrupt("workspace mismatch".into()));
    assert_eq!(repo.save_host(&host(other, "x")), mismatch());
    // Host in this workspace but embedding a foreign Own credential.
    let mut h = host(a.id, "x");
    if let CredentialChoice::Own(c) = &mut h.settings.credential {
        c.workspace = other;
    }
    assert_eq!(repo.save_host(&h), mismatch());
    let c = Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: other,
        name: "c".into(),
        username: "u".into(),
        domain: None,
        kind: CredentialKind::AskEveryTime,
    };
    assert_eq!(repo.save_credential(&c), mismatch());
    let f = Folder {
        id: FolderId::new(),
        workspace: other,
        parent: None,
        name: "f".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    };
    assert_eq!(repo.save_folder(&f), mismatch());
    assert!(repo.snapshot().unwrap().hosts.is_empty());
}

#[test]
fn vault_header_can_be_replaced_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let (ws, vault, header) = {
        let store = Store::open(&path).unwrap();
        setup(&store, "Local")
    };
    let new_header = vault
        .change_password(&header, "a brand new password")
        .unwrap();
    {
        let store = Store::open(&path).unwrap();
        store.set_vault_header(ws.id, &new_header).unwrap();
        assert!(matches!(
            store.set_vault_header(WorkspaceId::new(), &new_header),
            Err(StoreError::Corrupt(_))
        ));
    }
    let store = Store::open(&path).unwrap();
    let (_, h) = store.workspaces().unwrap().pop().unwrap();
    assert_eq!(h, new_header);
    assert!(h.unlock("a brand new password").is_ok());
    assert!(h.unlock("correct horse battery").is_err());
}

#[test]
fn newer_database_is_refused_without_being_modified() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE future(x); PRAGMA user_version = 99;")
            .unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::NewerFormat { found: 99, .. })
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), mtime);
    assert!(!dir.path().join("db.sqlite-wal").exists());
    let c = rusqlite::Connection::open(&path).unwrap();
    let mode: String = c
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "delete", "journal mode untouched");
}

fn snippet(ws: WorkspaceId, name: &str, key: &OrderKey) -> Snippet {
    Snippet {
        save_output: false,
        hosts: Vec::new(),
        id: SnippetId::new(),
        workspace: ws,
        name: name.into(),
        body: "show ip int brief".into(),
        profile: Some("cisco-ios".into()),
        order_key: key.clone(),
        folder: String::new(),
    }
}

#[test]
fn save_and_load_snippet() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "W");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let k1 = OrderKey::first();
    let k2 = OrderKey::between(Some(&k1), None);
    let b = snippet(ws.id, "b", &k2);
    let a = snippet(ws.id, "a", &k1);
    repo.save_snippet(&b).unwrap();
    repo.save_snippet(&a).unwrap();
    assert_eq!(repo.snippets().unwrap(), [a.clone(), b]);
    assert_eq!(repo.snapshot().unwrap().snippets.len(), 2);
    repo.delete(a.id.0).unwrap();
    assert_eq!(repo.snippets().unwrap().len(), 1);
}

#[test]
fn snippets_workspace_isolated() {
    let store = Store::open_in_memory().unwrap();
    let (a, va, _) = setup(&store, "A");
    let (b, vb, _) = setup(&store, "B");
    let ra = WorkspaceRepo {
        store: &store,
        vault: &va,
        workspace: a.id,
    };
    let rb = WorkspaceRepo {
        store: &store,
        vault: &vb,
        workspace: b.id,
    };
    let s = snippet(a.id, "x", &OrderKey::first());
    ra.save_snippet(&s).unwrap();
    assert!(rb.snippets().unwrap().is_empty());
    // A snippet for another workspace is refused.
    assert!(matches!(rb.save_snippet(&s), Err(StoreError::Corrupt(_))));
}

#[test]
fn save_load_and_delete_scripts() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "W");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let b =
        opnterm_core::scripts::import(ws.id, "update.sh", b"#!/bin/sh\napt-get update\n").unwrap();
    let a = opnterm_core::scripts::import(ws.id, "Backup.ps1", b"Get-Date\r\n").unwrap();
    repo.save_script(&b).unwrap();
    repo.save_script(&a).unwrap();
    // By name, kept as saved.
    assert_eq!(repo.scripts().unwrap(), [a.clone(), b.clone()]);
    assert_eq!(repo.snapshot().unwrap().scripts.len(), 2);
    repo.delete(a.id.0).unwrap();
    assert_eq!(repo.scripts().unwrap(), [b]);
}

#[test]
fn clearing_credential_notes_survives_the_overlay() {
    let store = Store::open_in_memory().unwrap();
    let (ws, vault, _) = setup(&store, "A");
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    let mut c = Credential {
        id: CredentialId::new(),
        workspace: ws.id,
        name: "c".into(),
        username: "u".into(),
        domain: None,
        kind: CredentialKind::AskEveryTime,
        notes: "x".into(),
    };
    repo.save_credential(&c).unwrap();
    assert_eq!(repo.credentials().unwrap()[0].notes, "x");
    c.notes.clear();
    repo.save_credential(&c).unwrap();
    assert_eq!(repo.credentials().unwrap()[0].notes, "");
}
