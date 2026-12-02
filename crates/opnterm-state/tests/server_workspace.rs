// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::model::WorkspaceKind;
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::Store;
use opnterm_state::{AppData, ServerStatus};
use opnterm_vault::{KdfParams, create_server_vault, create_vault};
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
const URL: &str = "https://opnterm.example.net";

fn session(token: &str) -> ServerSessionRecord {
    ServerSessionRecord {
        email: "me@example.com".into(),
        user_id: Uuid::new_v4(),
        refresh_token: Secret::from(token),
        device_name: "Mac".into(),
        sessions_key: None,
    }
}

#[test]
fn server_workspace_is_saved_with_its_session_and_unlocks_offline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let mut d = AppData::open(&path).unwrap();
    let (vault, header, _r, _a) = create_server_vault("pw for the server", KDF).unwrap();
    let id = d
        .add_server_workspace("me@example.com", URL, vault, header.clone(), &session("r1"))
        .unwrap();
    assert!(d.is_unlocked(id));
    assert_eq!(d.server_status(id), Some(ServerStatus::SignedIn));
    assert_eq!(
        d.workspace(id).unwrap().kind,
        WorkspaceKind::Server { url: URL.into() }
    );
    assert_eq!(
        d.server_session(id)
            .unwrap()
            .unwrap()
            .refresh_token
            .expose(),
        "r1"
    );
    d.save_server_session(id, &session("r2")).unwrap();

    // Every unlock gets its own generation; locking forgets it.
    assert!(d.unlock_generation(id).is_some());
    // Locking forgets the status and makes the session unreadable.
    d.lock(id);
    assert_eq!(d.unlock_generation(id), None);
    assert_eq!(d.server_status(id), None);
    assert!(d.server_session(id).is_err());
    d.set_server_status(id, ServerStatus::Offline);
    assert_eq!(d.server_status(id), None, "ignored while locked");
    drop(d);

    // Reopen (a restart, offline): the cached format-2 header unlocks.
    let mut d = AppData::open(&path).unwrap();
    let h = d.header(id).unwrap().clone();
    assert!(h.is_server());
    assert_eq!(h, header);
    let v = h.unlock("pw for the server").unwrap();
    d.unlock_with(id, v).unwrap();
    // (A reopened AppData counts again; nothing outlives the process.)
    let g2 = d.unlock_generation(id).unwrap();
    d.lock_all();
    assert_eq!(d.unlock_generation(id), None);
    d.unlock_with(id, h.unlock("pw for the server").unwrap())
        .unwrap();
    assert_ne!(d.unlock_generation(id), Some(g2));
    assert_eq!(
        d.server_session(id)
            .unwrap()
            .unwrap()
            .refresh_token
            .expose(),
        "r2"
    );
    d.set_server_status(id, ServerStatus::SignedOut);
    assert_eq!(d.server_status(id), Some(ServerStatus::SignedOut));
    d.clear_server_session(id).unwrap();
    assert_eq!(d.server_session(id).unwrap(), None);
}

#[test]
fn local_header_is_refused_for_a_server_workspace() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (vault, header, _r) = create_vault("pw", KDF).unwrap();
    assert!(
        d.add_server_workspace("x", URL, vault, header, &session("r"))
            .is_err()
    );
    assert!(d.workspaces().is_empty());
}
