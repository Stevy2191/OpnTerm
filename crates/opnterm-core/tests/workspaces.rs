// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::{HostSettings, Workspace, WorkspaceKind};
use opnterm_core::repo::{WorkspaceInfo, WorkspaceRepo, workspace_info_id};
use opnterm_core::store::Store;
use opnterm_vault::{KdfParams, create_server_vault};
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

#[test]
fn workspace_info_id_is_stable() {
    let ws = WorkspaceId(Uuid::parse_str("6f1c2c1e-4b8e-4f43-9a55-0d9d2f7d1a10").unwrap());
    // Every device derives the same id; a different workspace another one.
    assert_eq!(workspace_info_id(ws), workspace_info_id(ws));
    assert_eq!(
        workspace_info_id(ws),
        Uuid::new_v5(&ws.0, b"opnterm workspace info")
    );
    assert_ne!(workspace_info_id(ws), workspace_info_id(WorkspaceId::new()));
    assert_ne!(workspace_info_id(ws), ws.0);
}

#[test]
fn name_record_and_rename() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let (vault, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let ws = WorkspaceId::new();
    {
        let store = Store::open(&path).unwrap();
        store
            .create_workspace(
                &Workspace {
                    id: ws,
                    name: "Home".into(),
                    kind: WorkspaceKind::Local,
                    defaults: HostSettings::default(),
                },
                &header,
            )
            .unwrap();
        store.rename_workspace(ws, "Lab").unwrap();
        assert!(store.rename_workspace(WorkspaceId::new(), "x").is_err());
        let repo = WorkspaceRepo {
            store: &store,
            vault: &vault,
            workspace: ws,
        };
        assert!(!store.workspace_info_deleted(ws).unwrap());
        repo.save_workspace_info(&WorkspaceInfo { name: "Lab".into() })
            .unwrap();
        assert_eq!(
            store.live_synced_ids(ws).unwrap(),
            vec![workspace_info_id(ws)]
        );
        repo.delete(workspace_info_id(ws)).unwrap();
        assert!(store.workspace_info_deleted(ws).unwrap());
        assert!(store.live_synced_ids(ws).unwrap().is_empty());
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.workspaces().unwrap()[0].0.name, "Lab");
}
