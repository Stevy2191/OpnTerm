// SPDX-License-Identifier: GPL-3.0-or-later
//! A server account holds many workspaces: one vault, one sign-in, one
//! status; 3.1 server workspaces move to an account row on first unlock.
use std::collections::HashSet;

use opnterm_core::ids::{AccountId, HostId, WorkspaceId};
use opnterm_core::model::{Host, HostSettings, Protocol, Workspace, WorkspaceKind};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceRepo;
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::Store;
use opnterm_state::{
    AppData, RemoteWorkspace, Row, ServerStatus, SettingsFile, SidebarScope, build_rows,
    hidden_matches, scope_choices, scope_views,
};
use opnterm_vault::{KdfParams, UnlockedVault, VaultHeader, create_server_vault, create_vault};
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
const URL: &str = "https://opnterm.example.net";

fn session(user: Uuid, email: &str, token: &str) -> ServerSessionRecord {
    ServerSessionRecord {
        email: email.into(),
        user_id: user,
        refresh_token: Secret::from(token),
        device_name: "Mac".into(),
        sessions_key: None,
    }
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

/// A signed-in account with one workspace; returns its header too.
fn account(
    d: &mut AppData,
    url: &str,
    email: &str,
    pw: &str,
) -> (AccountId, WorkspaceId, VaultHeader) {
    let (vault, header, _r, _a) = create_server_vault(pw, KDF).unwrap();
    let user = Uuid::new_v4();
    let ws = d
        .add_server_workspace(
            email,
            url,
            vault,
            header.clone(),
            &session(user, email, "r1"),
        )
        .unwrap();
    (AccountId(user), ws, header)
}

fn unlock(header: &VaultHeader, pw: &str) -> UnlockedVault {
    header.unlock(pw).unwrap()
}

#[test]
fn migrates_3_1_server_workspace_to_account() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let (vault, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let ws = WorkspaceId::new();
    {
        // As 3.1 left it: the sign-in is a record of the workspace.
        let store = Store::open(&path).unwrap();
        let w = Workspace {
            id: ws,
            name: "me@example.com".into(),
            kind: WorkspaceKind::Server { url: URL.into() },
            defaults: HostSettings::default(),
        };
        store.create_workspace(&w, &header).unwrap();
        let repo = WorkspaceRepo {
            store: &store,
            vault: &vault,
            workspace: ws,
        };
        repo.save_server_session(&session(user, "me@example.com", "r-31"))
            .unwrap();
        repo.save_host(&host(ws, "router")).unwrap();
    }
    let mut d = AppData::open(&path).unwrap();
    assert_eq!(d.account_of(ws), None, "not migrated before the unlock");
    d.unlock_with(ws, unlock(&header, "pw")).unwrap();
    let a = AccountId(user);
    assert_eq!(d.account_of(ws), Some(a));
    let row = d.account(a).unwrap();
    assert_eq!(row.url, URL);
    assert_eq!(row.email, "me@example.com");
    assert_eq!(row.vault_header, header);
    assert_eq!(
        d.account_session(a).unwrap().unwrap().refresh_token,
        Secret::from("r-31")
    );
    assert_eq!(d.snapshot(ws).unwrap().hosts.len(), 1);
    // The old record is gone.
    let repo = WorkspaceRepo {
        store: d.store(),
        vault: d.account_vault(a).unwrap(),
        workspace: ws,
    };
    assert_eq!(repo.server_session().unwrap(), None);
    drop(d);

    // Reopened: still an account, unlocks the same way.
    let mut d = AppData::open(&path).unwrap();
    assert_eq!(d.account_of(ws), Some(a));
    d.unlock_with(ws, unlock(&header, "pw")).unwrap();
    assert!(d.server_session(ws).unwrap().is_some());
}

#[test]
fn signed_out_3_1_workspace_gets_its_real_id_on_sign_in() {
    let store = Store::open_in_memory().unwrap();
    let (vault, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let ws = WorkspaceId::new();
    store
        .create_workspace(
            &Workspace {
                id: ws,
                name: "me@example.com".into(),
                kind: WorkspaceKind::Server { url: URL.into() },
                defaults: HostSettings::default(),
            },
            &header,
        )
        .unwrap();
    let mut d = AppData::new(store).unwrap();
    d.unlock_with(ws, vault).unwrap();
    let stand_in = d.account_of(ws).unwrap();
    assert_eq!(d.server_session(ws).unwrap(), None);
    let user = Uuid::new_v4();
    d.save_server_session(ws, &session(user, "me@example.com", "r2"))
        .unwrap();
    assert_ne!(stand_in, AccountId(user));
    assert_eq!(d.account_of(ws), Some(AccountId(user)));
    assert!(d.account(stand_in).is_none());
    assert!(d.server_session(ws).unwrap().is_some());
}

#[test]
fn one_password_unlocks_all_workspaces_of_account() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (a, first, header) = account(&mut d, URL, "me@example.com", "pw");
    // Holds a record, so adopting keeps it.
    d.save_host(&host(first, "web")).unwrap();
    let second = WorkspaceId::new();
    d.adopt_remote_workspaces(
        a,
        &[RemoteWorkspace {
            id: second,
            name: "Work".into(),
        }],
    )
    .unwrap();
    assert_eq!(d.workspaces_of(a), {
        let mut v = vec![first, second];
        v.sort_by_key(|w| d.workspaces().iter().position(|x| x.id == *w));
        v
    });
    d.lock_all();
    assert!(!d.is_unlocked(first) && !d.is_unlocked(second));
    // One derivation, one unlock call: both open.
    d.unlock_with(second, unlock(&header, "pw")).unwrap();
    assert!(d.is_unlocked(first) && d.is_unlocked(second));
    assert_eq!(d.unlock_generation(first), d.unlock_generation(second));
    d.save_host(&host(second, "db")).unwrap();
    assert_eq!(d.snapshot(first).unwrap().hosts[0].name, "web");
    assert_eq!(d.snapshot(second).unwrap().hosts[0].name, "db");
}

#[test]
fn locking_one_locks_the_account() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (a, first, _) = account(&mut d, URL, "me@example.com", "pw");
    d.save_host(&host(first, "web")).unwrap();
    let second = WorkspaceId::new();
    d.adopt_remote_workspaces(
        a,
        &[RemoteWorkspace {
            id: second,
            name: "Work".into(),
        }],
    )
    .unwrap();
    let (local, _rk) = d
        .create_workspace("Local", WorkspaceKind::Local, "local pw", KDF)
        .unwrap();
    assert_eq!(d.workspaces_of(a).len(), 2);
    assert_eq!(d.server_status(second), Some(ServerStatus::SignedIn));
    d.lock(second);
    assert!(!d.is_unlocked(first) && !d.is_unlocked(second));
    assert!(!d.is_account_unlocked(a));
    assert_eq!(d.server_status(first), None);
    assert!(d.is_unlocked(local), "other vaults stay open");
    assert!(d.server_session(first).is_err());
}

#[test]
fn adopt_creates_missing_workspaces() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (a, first, _) = account(&mut d, URL, "me@example.com", "pw");
    d.save_host(&host(first, "keep")).unwrap();
    let remote = [
        RemoteWorkspace {
            id: WorkspaceId::new(),
            name: "Home".into(),
        },
        RemoteWorkspace {
            id: WorkspaceId::new(),
            name: "Work".into(),
        },
    ];
    d.adopt_remote_workspaces(a, &remote).unwrap();
    for r in &remote {
        let w = d.workspace(r.id).unwrap();
        assert_eq!(w.name, r.name);
        assert_eq!(w.kind, WorkspaceKind::Server { url: URL.into() });
        assert_eq!(d.account_of(r.id), Some(a));
        assert!(d.is_unlocked(r.id));
    }
    // Twice is the same.
    d.adopt_remote_workspaces(a, &remote).unwrap();
    assert_eq!(d.workspaces_of(a).len(), 3);
}

#[test]
fn adopt_drops_empty_never_synced_workspace() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (a, empty, _) = account(&mut d, URL, "me@example.com", "pw");
    // No remote workspaces yet (a new account): the empty one stays.
    d.adopt_remote_workspaces(a, &[]).unwrap();
    assert!(d.workspace(empty).is_some());
    let remote = RemoteWorkspace {
        id: WorkspaceId::new(),
        name: "Home".into(),
    };
    d.adopt_remote_workspaces(a, std::slice::from_ref(&remote))
        .unwrap();
    assert!(d.workspace(empty).is_none());
    assert_eq!(d.workspaces_of(a), vec![remote.id]);
    assert!(
        d.store()
            .workspaces()
            .unwrap()
            .iter()
            .all(|(w, _)| w.id != empty)
    );
}

#[test]
fn adopt_keeps_workspace_with_records() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (a, full, _) = account(&mut d, URL, "me@example.com", "pw");
    d.save_host(&host(full, "router")).unwrap();
    let remote = RemoteWorkspace {
        id: WorkspaceId::new(),
        name: "Home".into(),
    };
    d.adopt_remote_workspaces(a, std::slice::from_ref(&remote))
        .unwrap();
    assert!(d.workspace(full).is_some());
    assert_eq!(d.snapshot(full).unwrap().hosts.len(), 1);
    assert_eq!(d.workspaces_of(a).len(), 2);
}

#[test]
fn two_accounts_side_by_side() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (home, home_ws, home_h) = account(&mut d, URL, "home@example.com", "home pw");
    let (work, work_ws, work_h) = account(&mut d, URL, "work@example.com", "work pw");
    let (other, other_ws, _) = account(&mut d, "https://other.example.org", "me@example.com", "x");
    assert_eq!(d.accounts().len(), 3);
    assert!(home != work && work != other);

    // Separate sessions.
    let s = |d: &AppData, a| d.account_session(a).unwrap().unwrap().email;
    assert_eq!(s(&d, home), "home@example.com");
    assert_eq!(s(&d, work), "work@example.com");

    // Records never cross accounts.
    d.save_host(&host(home_ws, "nas")).unwrap();
    assert!(d.save_host(&host(home_ws, "x")).is_ok());
    assert!(d.snapshot(work_ws).unwrap().hosts.is_empty());
    assert!(d.snapshot(other_ws).unwrap().hosts.is_empty());

    // Separate unlock and lock, separate passwords.
    d.lock(home_ws);
    assert!(!d.is_unlocked(home_ws));
    assert!(d.is_unlocked(work_ws) && d.is_unlocked(other_ws));
    assert!(work_h.unlock("home pw").is_err());
    d.unlock_with(home_ws, unlock(&home_h, "home pw")).unwrap();
    assert_eq!(d.snapshot(home_ws).unwrap().hosts.len(), 2);

    // Separate status and sync state.
    d.set_account_status(work, ServerStatus::Offline);
    assert_eq!(d.account_status(other), Some(ServerStatus::SignedIn));
    assert_eq!(d.account_status(work), Some(ServerStatus::Offline));
    assert_eq!(d.store().server_revision(home.0).unwrap(), 0);
    let _ = work_h;
}

#[test]
fn scope_filters_sidebar_only() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (home, home_ws, _) = account(&mut d, URL, "home@example.com", "home pw");
    let (work, work_ws, _) = account(&mut d, URL, "work@example.com", "work pw");
    let (local, _rk) = d
        .create_workspace("Local", WorkspaceKind::Local, "local pw", KDF)
        .unwrap();
    d.save_host(&host(home_ws, "nas")).unwrap();
    d.save_host(&host(work_ws, "jira")).unwrap();
    d.save_host(&host(local, "printer")).unwrap();

    let hosts = |scope, filter: &str| -> Vec<String> {
        let views = scope_views(d.views(), scope);
        build_rows(&views, filter, &HashSet::new())
            .into_iter()
            .filter_map(|r| match r {
                Row::Host { name, .. } => Some(name),
                _ => None,
            })
            .collect()
    };
    let mut all = hosts(SidebarScope::All, "");
    all.sort();
    assert_eq!(all, ["jira", "nas", "printer"]);
    assert_eq!(hosts(SidebarScope::Account(home), ""), ["nas"]);
    assert_eq!(hosts(SidebarScope::Account(work), ""), ["jira"]);
    assert_eq!(hosts(SidebarScope::Local, ""), ["printer"]);
    // Search follows the scope.
    assert!(hosts(SidebarScope::Account(home), "jira").is_empty());
    assert_eq!(hosts(SidebarScope::All, "jira"), ["jira"]);
    // ...and says what it leaves out (#90).
    assert_eq!(
        hidden_matches(&d.views(), SidebarScope::Account(home), "jira"),
        1
    );
    assert_eq!(
        hidden_matches(&d.views(), SidebarScope::Account(home), "nas"),
        0
    );
    assert_eq!(hidden_matches(&d.views(), SidebarScope::All, "jira"), 0);
    assert_eq!(hidden_matches(&d.views(), SidebarScope::Local, ""), 0);

    // Switching scope touched nothing else.
    assert!(d.is_unlocked(home_ws) && d.is_unlocked(work_ws) && d.is_unlocked(local));
    assert_eq!(d.account_status(home), Some(ServerStatus::SignedIn));
    assert!(d.account_session(work).unwrap().is_some());

    // Account sections: a header over each account's workspaces.
    let rows = build_rows(&d.views(), "", &HashSet::new());
    let headers: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            Row::AccountHeader { email, host, .. } => Some(format!("{email} {host}")),
            _ => None,
        })
        .collect();
    assert_eq!(headers.len(), 2);
    assert!(headers.contains(&"home@example.com opnterm.example.net".to_string()));

    // The switcher lists All, each account, Local; the choice is kept.
    let labels = d
        .views()
        .into_iter()
        .filter_map(|v| v.account)
        .collect::<Vec<_>>();
    let choices = scope_choices(&labels[..1]);
    assert_eq!(choices.first().unwrap().0, SidebarScope::All);
    assert_eq!(choices.last().unwrap().0, SidebarScope::Local);
    assert_eq!(
        choices.last().unwrap().1,
        opnterm_core::words::THIS_COMPUTER_TITLE
    );
    for scope in [
        SidebarScope::All,
        SidebarScope::Local,
        SidebarScope::Account(work),
    ] {
        let mut f = SettingsFile::default();
        f.settings.sidebar_scope = scope;
        assert_eq!(
            SettingsFile::parse(&f.to_json()).settings.sidebar_scope,
            scope
        );
    }
    assert_eq!(
        SidebarScope::from_key("account:nonsense"),
        SidebarScope::All
    );
}

#[test]
fn local_workspaces_have_no_account() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (vault, header, _rk) = create_vault("pw", KDF).unwrap();
    let ws = d
        .add_workspace("Local", WorkspaceKind::Local, vault, header.clone())
        .unwrap();
    assert_eq!(d.account_of(ws), None);
    d.lock(ws);
    d.unlock_with(ws, header.unlock("pw").unwrap()).unwrap();
    assert!(d.is_unlocked(ws));
    assert!(d.accounts().is_empty());
}

#[test]
fn a_host_already_in_another_unlocked_workspace_is_found() {
    let kdf = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (home, _) = d
        .create_local_workspace("Home", "home password!", kdf)
        .unwrap();
    let (work, _) = d
        .create_local_workspace("Work", "work password!", kdf)
        .unwrap();
    let web = host(home, "web");
    d.save_host(&web).unwrap();
    let draft = Host {
        name: "web again".into(),
        ..host(work, "x")
    };
    let found = d.same_machine_elsewhere(work, &draft);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].workspace, found[0].host), (home, web.id));
    // Its own workspace doesn't count; another address matches nothing.
    assert!(
        d.same_machine_elsewhere(
            home,
            &Host {
                workspace: home,
                ..draft.clone()
            }
        )
        .is_empty()
    );
    let other = Host {
        address: "10.0.0.9".into(),
        ..draft
    };
    assert!(d.same_machine_elsewhere(work, &other).is_empty());
}

#[test]
fn an_import_row_already_in_another_workspace_is_found() {
    let kdf = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (home, _) = d
        .create_local_workspace("Home", "home password!", kdf)
        .unwrap();
    let (work, _) = d
        .create_local_workspace("Work", "work password!", kdf)
        .unwrap();
    d.save_host(&host(home, "web")).unwrap();
    assert_eq!(
        d.also_in(work, Protocol::Ssh, "10.0.0.1", None, ""),
        vec!["Home".to_string()]
    );
    assert!(
        d.also_in(home, Protocol::Ssh, "10.0.0.1", None, "")
            .is_empty()
    );
    assert!(
        d.also_in(work, Protocol::Ssh, "10.0.0.1", Some(2222), "")
            .is_empty()
    );
}

#[test]
fn host_views_link_the_same_machine_across_workspaces() {
    use opnterm_state::dashboard::{Scope, host_views};
    let kdf = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (home, _) = d
        .create_local_workspace("Home", "home password!", kdf)
        .unwrap();
    let (work, _) = d
        .create_local_workspace("Work", "work password!", kdf)
        .unwrap();
    let first = host(home, "web");
    d.save_host(&first).unwrap();
    d.save_host(&host(work, "web copy")).unwrap();
    d.save_host(&Host {
        address: "10.0.0.2".into(),
        ..host(work, "db")
    })
    .unwrap();
    let all = Scope {
        name: String::new(),
        workspaces: vec![home, work],
    };
    let v = host_views(&d, &all);
    let by = |n: &str| v.iter().find(|h| h.name == n).unwrap();
    assert_eq!(by("web").same_as, None);
    assert_eq!(by("web copy").same_as, Some(first.id));
    assert_eq!(by("db").same_as, None);
}

#[test]
fn hosts_move_to_another_workspace_and_leave_this_one() {
    use opnterm_core::export::Selection;
    let kdf = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (home, _) = d
        .create_local_workspace("Home", "home password!", kdf)
        .unwrap();
    let (work, _) = d
        .create_local_workspace("Work", "work password!", kdf)
        .unwrap();
    let (web, db) = (host(home, "web"), host(home, "db"));
    d.save_host(&web).unwrap();
    d.save_host(&db).unwrap();
    let moved = d
        .move_to(
            home,
            work,
            &Selection {
                folders: vec![],
                hosts: vec![web.id],
            },
            None,
        )
        .unwrap();
    assert_eq!(moved, 1);
    let names = |w| -> Vec<String> {
        d.snapshot(w)
            .unwrap()
            .hosts
            .iter()
            .map(|h| h.name.clone())
            .collect()
    };
    assert_eq!(names(home), vec!["db".to_string()]);
    assert_eq!(names(work), vec!["web".to_string()]);
    // Not into itself.
    assert!(d.move_to(home, home, &Selection::default(), None).is_err());
}

#[test]
fn a_folder_tree_moves_whole() {
    use opnterm_core::export::Selection;
    use opnterm_core::ids::FolderId;
    use opnterm_core::model::{Folder, SortMode};
    let kdf = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (home, _) = d
        .create_local_workspace("Home", "home password!", kdf)
        .unwrap();
    let (work, _) = d
        .create_local_workspace("Work", "work password!", kdf)
        .unwrap();
    let folder = |parent, name: &str| Folder {
        id: FolderId::new(),
        workspace: home,
        parent,
        name: name.into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    };
    let lab = folder(None, "Lab");
    let inner = folder(Some(lab.id), "Inner");
    d.save_folder(&lab).unwrap();
    d.save_folder(&inner).unwrap();
    d.save_host(&Host {
        folder: Some(inner.id),
        ..host(home, "deep")
    })
    .unwrap();
    d.save_host(&host(home, "stays")).unwrap();
    let n = d
        .move_to(
            home,
            work,
            &Selection {
                folders: vec![lab.id],
                hosts: vec![],
            },
            None,
        )
        .unwrap();
    assert_eq!(n, 1);
    let h = d.snapshot(home).unwrap();
    assert!(h.folders.is_empty());
    assert_eq!(h.hosts.len(), 1);
    let w = d.snapshot(work).unwrap();
    assert_eq!(w.folders.len(), 2);
    let deep = w.hosts.iter().find(|x| x.name == "deep").unwrap();
    let inner_there = w.folders.iter().find(|f| f.name == "Inner").unwrap();
    assert_eq!(deep.folder, Some(inner_there.id));
}

#[test]
fn the_account_keeps_one_look_and_its_skins_outside_any_workspace() {
    use opnterm_core::look::{Look, SyncedSkin, account_look_workspace};
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (a, first, _) = account(&mut d, URL, "me@example.com", "pw");
    assert_eq!(d.account_look(a).unwrap(), None);
    let look = Look {
        theme: "nord".into(),
        accent: Some("#3d7fe0".into()),
        ..Look::default()
    };
    d.take_changed_accounts();
    d.save_account_look(a, &look).unwrap();
    assert_eq!(d.account_look(a).unwrap(), Some(look.clone()));
    assert_eq!(d.take_changed_accounts(), vec![a]);
    // Saving the same look again changes nothing.
    d.save_account_look(a, &look).unwrap();
    assert!(d.take_changed_accounts().is_empty());

    let skin = SyncedSkin {
        id: "mine".into(),
        skin_toml: "[manifest]".into(),
        strings_toml: None,
        summary: None,
    };
    assert!(d.save_account_skin(a, &skin).unwrap());
    let huge = SyncedSkin {
        id: "huge".into(),
        skin_toml: "x".repeat(opnterm_core::look::MAX_SKIN_BYTES + 1),
        strings_toml: None,
        summary: None,
    };
    assert!(!d.save_account_skin(a, &huge).unwrap(), "too large to sync");
    assert_eq!(d.account_skins(a).unwrap(), vec![skin]);
    d.delete_account_skin(a, "mine").unwrap();
    assert!(d.account_skins(a).unwrap().is_empty());

    // Not a workspace: the account still lists only its own, and its
    // hidden id syncs with them.
    assert_eq!(d.workspaces_of(a), vec![first]);
    let (store, _) = d.account_store(a).unwrap();
    assert!(store.workspaces.contains(&account_look_workspace(a)));
    drop(store);
    // Gone with the account.
    d.remove_account(a).unwrap();
    assert!(d.account_look(a).is_err(), "locked: no account");
}

#[test]
fn computer_login_unlock_lists_local_workspaces_and_one_entry_per_account() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (vault, header, _rk) = create_vault("pw", KDF).unwrap();
    let local = d
        .add_workspace("Local", WorkspaceKind::Local, vault, header)
        .unwrap();
    let (a, first, _) = account(&mut d, URL, "me@example.com", "pw");
    d.save_host(&host(first, "web")).unwrap();
    let second = WorkspaceId::new();
    d.adopt_remote_workspaces(
        a,
        &[RemoteWorkspace {
            id: second,
            name: "Work".into(),
        }],
    )
    .unwrap();
    // Both of the account's workspaces use one keychain item.
    assert_eq!(d.login_unlock_key(second), first);
    assert_eq!(d.login_unlock_key(local), local);
    assert_eq!(d.login_unlock_workspaces(&[]), vec![local, first]);
    assert_eq!(d.login_unlock_workspaces(&[first]), vec![local]);
    assert!(d.login_unlock_label(first).ends_with(", Work"));
}
