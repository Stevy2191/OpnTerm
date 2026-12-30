// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving hosts and folders to another workspace (#88): what goes, what a
//! moved host keeps of what it inherited, and what can't be split.
use opnterm_core::export::Selection;
use opnterm_core::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, DeviceProfile, Folder, Host, HostSettings,
    Inheritable, Protocol, SortMode, Workspace, WorkspaceKind,
};
use opnterm_core::moving::plan_move;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Local".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn folder(w: &Workspace, name: &str, parent: Option<FolderId>) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: w.id,
        parent,
        name: name.into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    }
}

fn host(w: &Workspace, name: &str, folder: Option<FolderId>) -> Host {
    Host {
        id: HostId::new(),
        workspace: w.id,
        folder,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: format!("{name}.lan"),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn cred(w: &Workspace) -> Credential {
    Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: w.id,
        name: "Admin".into(),
        username: "admin".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: "pw".into(),
        },
    }
}

#[test]
fn a_folder_moves_with_everything_in_it() {
    let w = ws();
    let lab = folder(&w, "Lab", None);
    let inner = folder(&w, "Inner", Some(lab.id));
    let (a, b, c) = (
        host(&w, "a", Some(lab.id)),
        host(&w, "b", Some(inner.id)),
        host(&w, "c", None),
    );
    let snap = WorkspaceSnapshot {
        folders: vec![lab.clone(), inner.clone()],
        hosts: vec![a.clone(), b.clone(), c.clone()],
        ..WorkspaceSnapshot::default()
    };
    let p = plan_move(
        &w,
        &snap,
        &Selection {
            folders: vec![lab.id],
            hosts: vec![],
        },
    )
    .unwrap();
    let mut hosts = p.hosts.clone();
    hosts.sort();
    let mut want = vec![a.id, b.id];
    want.sort();
    assert_eq!(hosts, want);
    assert_eq!(p.folders.len(), 2);
    assert_eq!(p.bundle.hosts.len(), 2);
    assert_eq!(p.bundle.folders.len(), 2);
}

#[test]
fn a_credential_inherited_from_what_stays_goes_with_the_host() {
    let w = ws();
    let admin = cred(&w);
    let mut lab = folder(&w, "Lab", None);
    lab.defaults.credential = CredentialChoice::Saved(admin.id);
    let web = host(&w, "web", Some(lab.id));
    let snap = WorkspaceSnapshot {
        folders: vec![lab.clone()],
        hosts: vec![web.clone()],
        credentials: vec![admin.clone()],
        ..WorkspaceSnapshot::default()
    };
    let p = plan_move(
        &w,
        &snap,
        &Selection {
            folders: vec![],
            hosts: vec![web.id],
        },
    )
    .unwrap();
    assert_eq!(
        p.bundle.hosts[0].settings.credential,
        CredentialChoice::Saved(admin.id)
    );
    assert_eq!(p.bundle.credentials.len(), 1);
    // Moving the folder itself: the host keeps inheriting from it.
    let p = plan_move(
        &w,
        &snap,
        &Selection {
            folders: vec![lab.id],
            hosts: vec![],
        },
    )
    .unwrap();
    assert_eq!(
        p.bundle.hosts[0].settings.credential,
        CredentialChoice::Inherit
    );
}

#[test]
fn a_credential_from_the_device_types_defaults_goes_with_the_host() {
    let mut w = ws();
    let c = cred(&w);
    let f = folder(&w, "Switches", None);
    let mut h = host(&w, "sw1", Some(f.id));
    h.settings.device_profile = Inheritable::Value(DeviceProfile::Named("cisco-ios".into()));
    let kind = HostSettings {
        credential: CredentialChoice::Saved(c.id),
        ..HostSettings::default()
    };
    w.defaults.kinds.insert("cisco-ios".into(), kind);
    let snap = WorkspaceSnapshot {
        folders: vec![f.clone()],
        hosts: vec![h.clone(), host(&w, "sw2", Some(f.id))],
        credentials: vec![c.clone()],
        ..Default::default()
    };
    let sel = Selection {
        folders: vec![f.id],
        hosts: vec![],
    };
    let p = plan_move(&w, &snap, &sel).unwrap();
    let of = |name: &str| {
        let h = p.bundle.hosts.iter().find(|h| h.name == name).unwrap();
        h.settings.credential.clone()
    };
    assert_eq!(of("sw1"), CredentialChoice::Saved(c.id));
    assert_eq!(of("sw2"), CredentialChoice::Inherit);
}

#[test]
fn a_jump_host_and_the_hosts_behind_it_move_together() {
    let w = ws();
    let bastion = host(&w, "bastion", None);
    let mut db = host(&w, "db", None);
    db.settings.jump_host = Inheritable::Value(Some(bastion.id));
    let snap = WorkspaceSnapshot {
        hosts: vec![bastion.clone(), db.clone()],
        ..WorkspaceSnapshot::default()
    };
    let only = |h: &Host| Selection {
        folders: vec![],
        hosts: vec![h.id],
    };
    assert_eq!(
        plan_move(&w, &snap, &only(&db)).unwrap_err(),
        "db connects through bastion, which stays: move them together."
    );
    assert_eq!(
        plan_move(&w, &snap, &only(&bastion)).unwrap_err(),
        "db connects through bastion, which would move: move them together."
    );
    let both = Selection {
        folders: vec![],
        hosts: vec![bastion.id, db.id],
    };
    assert_eq!(plan_move(&w, &snap, &both).unwrap().hosts.len(), 2);
}
