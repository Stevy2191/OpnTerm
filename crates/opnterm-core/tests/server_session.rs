// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::{HostSettings, Workspace, WorkspaceKind};
use opnterm_core::repo::WorkspaceRepo;
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::Store;
use opnterm_vault::{KdfParams, create_server_vault};
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

fn record(token: &str) -> ServerSessionRecord {
    ServerSessionRecord {
        email: "me@example.com".into(),
        user_id: Uuid::new_v4(),
        refresh_token: Secret::from(token),
        device_name: "Test Mac".into(),
        sessions_key: None,
    }
}

#[test]
fn session_is_stored_encrypted_and_replaced_in_place() {
    let store = Store::open_in_memory().unwrap();
    let (vault, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let ws = Workspace {
        id: WorkspaceId::new(),
        name: "Server".into(),
        kind: WorkspaceKind::Server {
            url: "https://opnterm.example.net".into(),
        },
        defaults: HostSettings::default(),
    };
    store.create_workspace(&ws, &header).unwrap();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    assert_eq!(repo.server_session().unwrap(), None);
    // Workspace defaults use the workspace id as record id; the session
    // must not collide with them.
    repo.save_workspace_defaults(&HostSettings::default())
        .unwrap();
    repo.save_server_session(&record("refresh-one-SECRET"))
        .unwrap();
    let second = record("refresh-two-SECRET");
    repo.save_server_session(&second).unwrap();
    assert_eq!(repo.server_session().unwrap(), Some(second));
    assert!(repo.workspace_defaults().unwrap().is_some());

    // Only ciphertext at rest, one live session row.
    let conn = store.conn_for_tests();
    let rows: Vec<Vec<u8>> = conn
        .prepare("SELECT ciphertext FROM records WHERE kind = 'server_session' AND deleted = 0")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].windows(b"SECRET".len()).any(|w| w == b"SECRET"));

    repo.delete_server_session().unwrap();
    assert_eq!(repo.server_session().unwrap(), None);
}

/// The session record is device-local. Phase 3.2 (sync) must keep it out of
/// what it uploads; today that means: not in the snapshot (which the UI,
/// exports and any future sync read) and not in an export.
#[test]
fn session_is_never_in_snapshot_or_export() {
    use opnterm_core::export::{ExportOptions, Selection, export};
    let store = Store::open_in_memory().unwrap();
    let (vault, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let ws = Workspace {
        id: WorkspaceId::new(),
        name: "Server".into(),
        kind: WorkspaceKind::Server {
            url: "https://opnterm.example.net".into(),
        },
        defaults: HostSettings::default(),
    };
    store.create_workspace(&ws, &header).unwrap();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    repo.save_server_session(&record("refresh-NEVER-EXPORTED"))
        .unwrap();
    let snap = repo.snapshot().unwrap();
    assert_eq!(
        snap,
        Default::default(),
        "nothing but the session was saved"
    );
    assert!(!format!("{snap:?}").contains("NEVER-EXPORTED"));
    let bytes = export(
        &snap,
        &Selection {
            folders: vec![],
            hosts: vec![],
        },
        &ExportOptions::default(),
    )
    .unwrap();
    assert!(!bytes.windows(14).any(|w| w == b"NEVER-EXPORTED"));
}

#[test]
fn session_debug_is_redacted() {
    let s = format!("{:?}", record("refresh-SECRET"));
    assert!(!s.contains("SECRET"), "{s}");
}
