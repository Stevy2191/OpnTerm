// SPDX-License-Identifier: GPL-3.0-or-later
//! Creating, renaming and deleting workspaces; server ones sync.
mod sync_common;

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::model::WorkspaceKind;
use opnterm_core::repo::{WorkspaceRepo, workspace_info_id};
use opnterm_core::store::Store;
use opnterm_state::{AppData, NameError, validate_workspace_name};
use opnterm_vault::create_server_vault;
use sync_common::*;
use uuid::Uuid;

#[test]
fn name_validation() {
    assert_eq!(
        validate_workspace_name("  Home lab "),
        Ok("Home lab".into())
    );
    assert_eq!(validate_workspace_name("   "), Err(NameError::Empty));
    assert_eq!(
        validate_workspace_name(&"x".repeat(65)),
        Err(NameError::TooLong)
    );
    assert!(
        validate_workspace_name(&"é".repeat(64)).is_ok(),
        "characters, not bytes"
    );
    assert_eq!(
        validate_workspace_name("a\u{7}b"),
        Err(NameError::BadCharacter)
    );
    assert_eq!(
        validate_workspace_name("a\nb"),
        Err(NameError::BadCharacter)
    );
}

#[test]
fn create_local_workspace_any_time() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (a, _) = d.create_local_workspace("Home", "pw one", KDF).unwrap();
    let (b, _) = d.create_local_workspace(" Lab ", "pw two", KDF).unwrap();
    assert_ne!(a, b);
    assert_eq!(d.workspace(b).unwrap().name, "Lab");
    assert!(d.is_unlocked(a) && d.is_unlocked(b));
    assert!(d.create_local_workspace("", "pw", KDF).is_err());
    // Separate vaults: locking one leaves the other.
    d.lock(a);
    assert!(!d.is_unlocked(a) && d.is_unlocked(b));
}

#[test]
fn rename_local_workspace_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let ws = {
        let mut d = AppData::open(&path).unwrap();
        let (ws, _) = d.create_local_workspace("Home", "pw", KDF).unwrap();
        d.lock(ws);
        // A Local rename works locked.
        d.rename_workspace(ws, "  Home lab ").unwrap();
        assert!(d.rename_workspace(ws, &"x".repeat(65)).is_err());
        assert!(d.take_changed_accounts().is_empty());
        ws
    };
    let d = AppData::open(&path).unwrap();
    assert_eq!(d.workspace(ws).unwrap().name, "Home lab");
}

#[test]
fn delete_local_workspace_removes_everything() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    {
        let mut d = AppData::open(&path).unwrap();
        let (ws, _) = d.create_local_workspace("Home", "pw", KDF).unwrap();
        let (keep, _) = d.create_local_workspace("Keep", "pw", KDF).unwrap();
        d.save_host(&host(ws, "printer")).unwrap();
        d.save_host(&host(keep, "nas")).unwrap();
        d.delete_workspace(ws).unwrap();
        assert!(d.workspace(ws).is_none());
        assert!(d.snapshot(ws).is_none());
        assert_eq!(d.snapshot(keep).unwrap().hosts.len(), 1);
    }
    let d = AppData::open(&path).unwrap();
    assert_eq!(d.workspaces().len(), 1);
    let c = d.store().conn_for_tests();
    let n: i64 = c
        .query_row("SELECT COUNT(*) FROM records", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1, "only Keep's host is left");
}

#[test]
fn local_workspaces_never_uploaded() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut d, _) = device(&header, user, "Home");
    round(&mut d, acct, &server);
    let before = *server.requests.borrow();
    let items = server.items.borrow().len();
    let (local, _) = d.create_local_workspace("Local", "pw", KDF).unwrap();
    d.save_host(&host(local, "printer")).unwrap();
    d.rename_workspace(local, "Local 2").unwrap();
    d.delete_workspace(local).unwrap();
    assert!(d.take_changed_accounts().is_empty(), "nothing to sync");
    round(&mut d, acct, &server);
    assert_eq!(server.items.borrow().len(), items);
    // The round that ran anyway only pulled.
    assert_eq!(*server.requests.borrow(), before + 1);
}

#[test]
fn create_server_workspace_syncs() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut a, home) = device(&header, user, "Home");
    a.save_host(&host(home, "nas")).unwrap();
    round(&mut a, acct, &server);
    let work = a.create_server_workspace(acct, " Work ").unwrap();
    assert_eq!(a.workspace(work).unwrap().name, "Work");
    assert!(a.is_unlocked(work));
    assert_eq!(a.take_changed_accounts(), vec![acct]);
    assert!(a.create_server_workspace(acct, "").is_err());
    round(&mut a, acct, &server);

    let (mut b, _) = device(&header, user, "me@example.com");
    round(&mut b, acct, &server);
    let mut names: Vec<String> = b
        .workspaces_of(acct)
        .into_iter()
        .map(|w| b.workspace(w).unwrap().name.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["Home", "Work"]);
    // Locked accounts can't get new workspaces.
    a.lock(home);
    assert!(a.create_server_workspace(acct, "X").is_err());
}

#[test]
fn rename_server_workspace_syncs() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut a, ws) = device(&header, user, "Home");
    a.save_host(&host(ws, "nas")).unwrap();
    round(&mut a, acct, &server);
    let (mut b, _) = device(&header, user, "x");
    round(&mut b, acct, &server);
    a.rename_workspace(ws, "Home lab").unwrap();
    round(&mut a, acct, &server);
    round(&mut b, acct, &server);
    assert_eq!(b.workspace(ws).unwrap().name, "Home lab");
}

#[test]
fn rename_offline_then_syncs() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut a, ws) = device(&header, user, "Home");
    a.save_host(&host(ws, "nas")).unwrap();
    round(&mut a, acct, &server);
    // No server: the rename is kept here and waits.
    a.rename_workspace(ws, "Renamed offline").unwrap();
    assert_eq!(a.workspace(ws).unwrap().name, "Renamed offline");
    let vault = a.account_vault(acct).unwrap();
    let dirty = a.store().dirty_records(vault, &[ws]).unwrap();
    assert_eq!(dirty.len(), 1);
    assert_eq!(dirty[0].id, workspace_info_id(ws));
    round(&mut a, acct, &server);
    let (mut b, _) = device(&header, user, "x");
    round(&mut b, acct, &server);
    assert_eq!(b.workspace(ws).unwrap().name, "Renamed offline");
}

#[test]
fn delete_server_workspace_removes_on_all_devices() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut a, home) = device(&header, user, "Home");
    a.save_host(&host(home, "nas")).unwrap();
    let work = a.create_server_workspace(acct, "Work").unwrap();
    a.save_host(&host(work, "jira")).unwrap();
    round(&mut a, acct, &server);
    let (mut b, _) = device(&header, user, "x");
    round(&mut b, acct, &server);
    assert_eq!(b.workspaces_of(acct).len(), 2);

    a.delete_workspace(work).unwrap();
    // Gone from A's view at once, kept in its store until pushed.
    assert!(a.workspace(work).is_none());
    assert_eq!(a.workspaces_of(acct), vec![home]);
    round(&mut a, acct, &server);
    assert_eq!(
        a.store()
            .workspaces()
            .unwrap()
            .iter()
            .filter(|(w, _)| w.id == work)
            .count(),
        0,
        "pushed, so removed from the store"
    );
    // Its host and name stay on the server as deletion markers (newer
    // versions), nothing new is stored.
    assert_eq!(server.items.borrow().len(), 4, "two hosts and two names");

    round(&mut b, acct, &server);
    assert!(b.workspace(work).is_none());
    assert!(
        b.store()
            .workspaces()
            .unwrap()
            .iter()
            .all(|(w, _)| w.id != work)
    );
    assert_eq!(b.workspaces_of(acct), vec![home]);
    assert_eq!(b.snapshot(home).unwrap().hosts[0].name, "nas");
}

#[test]
fn pending_delete_survives_a_restart_and_finishes_later() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (ws, keep) = {
        let mut d = AppData::open(&path).unwrap();
        let rec = opnterm_core::server_session::ServerSessionRecord {
            email: "me@example.com".into(),
            user_id: user,
            refresh_token: opnterm_core::secret::Secret::from("r"),
            device_name: "Mac".into(),
            sessions_key: None,
        };
        let keep = d
            .add_server_workspace(
                "Home",
                URL,
                header.unlock("pw").unwrap(),
                header.clone(),
                &rec,
            )
            .unwrap();
        d.save_host(&host(keep, "nas")).unwrap();
        let ws = d.create_server_workspace(acct, "Old").unwrap();
        d.save_host(&host(ws, "old-host")).unwrap();
        round(&mut d, acct, &server);
        // Deleted while offline, then the app quits.
        d.delete_workspace(ws).unwrap();
        (ws, keep)
    };
    let mut d = AppData::open(&path).unwrap();
    assert!(d.workspace(ws).is_none(), "still hidden after a restart");
    d.unlock_with(keep, header.unlock("pw").unwrap()).unwrap();
    round(&mut d, acct, &server);
    assert!(
        d.store()
            .workspaces()
            .unwrap()
            .iter()
            .all(|(w, _)| w.id != ws)
    );
    // The server holds only markers for it.
    let (mut b, _) = device(&header, user, "x");
    round(&mut b, acct, &server);
    assert_eq!(b.workspaces_of(acct), vec![keep]);
    let _ = WorkspaceRepo {
        store: d.store(),
        vault: d.account_vault(acct).unwrap(),
        workspace: keep,
    };
}

#[test]
fn never_synced_server_workspace_is_just_dropped() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let (mut d, home) = device(&header, user, "Home");
    let ws = d.create_server_workspace(acct, "Scratch").unwrap();
    d.delete_workspace(ws).unwrap();
    assert!(
        d.store()
            .workspaces()
            .unwrap()
            .iter()
            .all(|(w, _)| w.id != ws)
    );
    assert_eq!(d.workspaces_of(acct), vec![home]);
}

#[test]
fn remove_account_from_this_computer() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut d, home) = device(&header, user, "Home");
    d.save_host(&host(home, "nas")).unwrap();
    round(&mut d, acct, &server);
    let (local, _) = d.create_local_workspace("Local", "pw", KDF).unwrap();
    let before = server.items.borrow().len();
    d.remove_account(acct).unwrap();
    assert!(d.accounts().is_empty());
    assert!(d.workspace(home).is_none());
    assert_eq!(d.workspaces().len(), 1);
    assert!(d.workspace(local).is_some());
    assert_eq!(
        server.items.borrow().len(),
        before,
        "the server keeps everything"
    );
    assert!(d.store().accounts().unwrap().is_empty());
    let _: Option<WorkspaceId> = None;
    let _ = WorkspaceKind::Local;
}
