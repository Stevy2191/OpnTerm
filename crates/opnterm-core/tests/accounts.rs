// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::accounts::{AccountRow, open_session, seal_session};
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::model::{HostSettings, Workspace, WorkspaceKind};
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

fn record(user: Uuid, token: &str) -> ServerSessionRecord {
    ServerSessionRecord {
        email: "me@example.com".into(),
        user_id: user,
        refresh_token: Secret::from(token),
        device_name: "Mac".into(),
        sessions_key: None,
    }
}

#[test]
fn session_sealed_in_account_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let (vault, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let id = AccountId(Uuid::new_v4());
    let rec = record(id.0, "refresh-TOKEN-NEVER-PLAIN");
    {
        let store = Store::open(&path).unwrap();
        store
            .save_account(&AccountRow {
                id,
                url: "https://opnterm.example.net".into(),
                email: "me@example.com".into(),
                vault_header: header.clone(),
                session: Some(seal_session(&vault, id, &rec).unwrap()),
            })
            .unwrap();
        store.checkpoint().unwrap();
    }
    let bytes = std::fs::read(&path).unwrap();
    let needle = b"refresh-TOKEN-NEVER-PLAIN";
    assert!(!bytes.windows(needle.len()).any(|w| w == needle));

    let store = Store::open(&path).unwrap();
    let rows = store.accounts().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].vault_header, header);
    let sealed = rows[0].session.clone().unwrap();
    assert_eq!(open_session(&vault, id, &sealed).unwrap(), rec);
    // Bound to the account id: another account's id does not open it.
    assert!(open_session(&vault, AccountId(Uuid::new_v4()), &sealed).is_err());

    store.set_account_session(id, None).unwrap();
    assert_eq!(store.account(id).unwrap().unwrap().session, None);
}

#[test]
fn header_change_reaches_every_workspace_of_the_account() {
    let store = Store::open_in_memory().unwrap();
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let (_v2, header2, _r2, _a2) = create_server_vault("other", KDF).unwrap();
    let id = AccountId(Uuid::new_v4());
    store
        .save_account(&AccountRow {
            id,
            url: "https://x.test".into(),
            email: "a@b.c".into(),
            vault_header: header.clone(),
            session: None,
        })
        .unwrap();
    let mut ids = Vec::new();
    for n in ["one", "two"] {
        let ws = Workspace {
            id: WorkspaceId::new(),
            name: n.into(),
            kind: WorkspaceKind::Server {
                url: "https://x.test".into(),
            },
            defaults: HostSettings::default(),
        };
        store.create_workspace(&ws, &header).unwrap();
        store.set_workspace_account(ws.id, Some(id.0)).unwrap();
        ids.push(ws.id);
    }
    store.set_account_header(id, &header2).unwrap();
    for (w, h) in store.workspaces().unwrap() {
        assert!(ids.contains(&w.id));
        assert_eq!(h, header2);
    }
    assert_eq!(store.account(id).unwrap().unwrap().vault_header, header2);
}

#[test]
fn rekey_moves_workspaces_and_sync_meta() {
    let store = Store::open_in_memory().unwrap();
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let old = AccountId(Uuid::new_v4());
    let new = AccountId(Uuid::new_v4());
    store
        .save_account(&AccountRow {
            id: old,
            url: "https://x.test".into(),
            email: "a@b.c".into(),
            vault_header: header.clone(),
            session: Some(vec![1, 2, 3]),
        })
        .unwrap();
    let ws = Workspace {
        id: WorkspaceId::new(),
        name: "w".into(),
        kind: WorkspaceKind::Server {
            url: "https://x.test".into(),
        },
        defaults: HostSettings::default(),
    };
    store.create_workspace(&ws, &header).unwrap();
    store.set_workspace_account(ws.id, Some(old.0)).unwrap();
    store.rekey_account(old, new).unwrap();
    assert_eq!(store.workspace_account(ws.id).unwrap(), Some(new.0));
    let row = store.account(new).unwrap().unwrap();
    assert_eq!(
        row.session, None,
        "a session sealed for the old id is dropped"
    );
    assert!(store.account(old).unwrap().is_none());
}

#[test]
fn remove_workspace_takes_its_records() {
    let store = Store::open_in_memory().unwrap();
    let (vault, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let ws = Workspace {
        id: WorkspaceId::new(),
        name: "w".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    };
    store.create_workspace(&ws, &header).unwrap();
    let repo = opnterm_core::repo::WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws.id,
    };
    repo.save_workspace_defaults(&HostSettings::default())
        .unwrap();
    assert!(store.workspace_has_records(ws.id).unwrap());
    store.remove_workspace(ws.id).unwrap();
    assert!(store.workspaces().unwrap().is_empty());
    assert!(!store.workspace_has_records(ws.id).unwrap());
}
