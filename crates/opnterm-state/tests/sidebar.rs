// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::*;
use opnterm_core::order::{NodeRef, OrderKey};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_state::*;
use std::collections::HashSet;

fn key(n: u32) -> OrderKey {
    let mut k = OrderKey::first();
    for _ in 1..n {
        k = OrderKey::between(Some(&k), None);
    }
    k
}

fn folder(ws: WorkspaceId, parent: Option<FolderId>, name: &str, sort: SortMode, k: u32) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: ws,
        parent,
        name: name.into(),
        sort_mode: sort,
        order_key: key(k),
        defaults: HostSettings::default(),
    }
}

fn host(ws: WorkspaceId, folder: Option<FolderId>, name: &str, addr: &str, k: u32) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: addr.into(),
        port: None,
        order_key: key(k),
        settings: HostSettings::default(),
    }
}

fn ws(name: &str, kind: WorkspaceKind) -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: name.into(),
        kind,
        defaults: HostSettings::default(),
    }
}

fn view(w: &Workspace, snap: WorkspaceSnapshot) -> WorkspaceView {
    WorkspaceView {
        workspace: w.clone(),
        locked: false,
        snapshot: Some(snap),
        account: None,
    }
}

fn names(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::AccountHeader { email, host, .. } => format!("A:{email} \u{b7} {host}"),
            Row::WorkspaceHeader { name, .. } => format!("W:{name}"),
            Row::Locked { .. } => "locked".into(),
            Row::Folder { name, depth, .. } => format!("{depth}F:{name}"),
            Row::Host { name, depth, .. } => format!("{depth}H:{name}"),
        })
        .collect()
}

#[test]
fn rows_follow_sort_modes() {
    let w = ws("Local", WorkspaceKind::Local);
    let fa = folder(w.id, None, "zeta", SortMode::Custom, 1);
    let fb = folder(w.id, None, "alpha", SortMode::Custom, 2);
    let h_in_a = [
        host(w.id, Some(fa.id), "b10", "x", 1),
        host(w.id, Some(fa.id), "b9", "x", 2),
        host(w.id, Some(fa.id), "a1", "x", 3),
    ];
    let h_in_b = [
        host(w.id, Some(fb.id), "b10", "x", 1),
        host(w.id, Some(fb.id), "b9", "x", 2),
    ];
    let root_host = host(w.id, None, "root", "x", 1);
    let mut fa = fa;
    fa.sort_mode = SortMode::Alphabetical;
    let mut hosts = h_in_a.to_vec();
    hosts.extend(h_in_b);
    hosts.push(root_host);
    let snap = WorkspaceSnapshot {
        folders: vec![fa.clone(), fb.clone()],
        hosts,
        ..Default::default()
    };
    let expanded: HashSet<_> = [fa.id, fb.id].into();
    let rows = build_rows(&[view(&w, snap)], "", &expanded);
    assert_eq!(
        names(&rows),
        vec![
            "W:Local", "0F:zeta", "1H:a1", "1H:b9", "1H:b10", "0F:alpha", "1H:b10", "1H:b9",
            "0H:root"
        ]
    );
    assert!(matches!(
        rows[0],
        Row::WorkspaceHeader { subtitle: None, .. }
    ));
}

#[test]
fn server_header_subtitle_is_host() {
    let w = ws(
        "Team",
        WorkspaceKind::Server {
            url: "https://term.example.net".into(),
        },
    );
    let rows = build_rows(
        &[view(&w, WorkspaceSnapshot::default())],
        "",
        &HashSet::new(),
    );
    match &rows[0] {
        Row::WorkspaceHeader { subtitle, .. } => {
            assert_eq!(subtitle.as_deref(), Some("term.example.net"))
        }
        _ => panic!(),
    }
}

#[test]
fn collapsed_folder_hides_children() {
    let w = ws("Local", WorkspaceKind::Local);
    let f = folder(w.id, None, "f", SortMode::Custom, 1);
    let h = host(w.id, Some(f.id), "inside", "x", 1);
    let snap = WorkspaceSnapshot {
        folders: vec![f.clone()],
        hosts: vec![h],
        ..Default::default()
    };
    let v = [view(&w, snap)];
    let rows = build_rows(&v, "", &HashSet::new());
    assert_eq!(names(&rows), vec!["W:Local", "0F:f"]);
    assert!(matches!(
        rows[1],
        Row::Folder {
            expanded: false,
            ..
        }
    ));
    let rows = build_rows(&v, "", &[f.id].into());
    assert_eq!(names(&rows), vec!["W:Local", "0F:f", "1H:inside"]);
}

#[test]
fn filter_shows_ancestors() {
    let w = ws("Local", WorkspaceKind::Local);
    let outer = folder(w.id, None, "outer", SortMode::Custom, 1);
    let inner = folder(w.id, Some(outer.id), "inner", SortMode::Custom, 1);
    let other = folder(w.id, None, "other", SortMode::Custom, 2);
    let hits = host(w.id, Some(inner.id), "web", "Needle.example.com", 1);
    let miss = host(w.id, Some(inner.id), "db", "db.example.com", 2);
    let snap = WorkspaceSnapshot {
        folders: vec![outer, inner, other],
        hosts: vec![hits, miss, host(w.id, None, "nope", "z", 1)],
        ..Default::default()
    };
    let rows = build_rows(&[view(&w, snap)], "  needle ", &HashSet::new());
    assert_eq!(
        names(&rows),
        vec!["W:Local", "0F:outer", "1F:inner", "2H:web"]
    );
    assert!(matches!(rows[1], Row::Folder { expanded: true, .. }));
}

#[test]
fn locked_workspace_shows_locked_row_only() {
    let w = ws(
        "Team",
        WorkspaceKind::Server {
            url: "https://a".into(),
        },
    );
    let v = WorkspaceView {
        workspace: w.clone(),
        locked: true,
        snapshot: None,
        account: None,
    };
    let rows = build_rows(&[v], "", &HashSet::new());
    assert_eq!(names(&rows), vec!["W:Team", "locked"]);
    assert!(matches!(rows[1], Row::Locked { workspace } if workspace == w.id));
}

#[test]
fn drop_between_two_hosts_gets_key_between() {
    let w = ws("Local", WorkspaceKind::Local);
    let a = host(w.id, None, "a", "x", 1);
    let b = host(w.id, None, "b", "x", 9);
    let d = host(w.id, None, "d", "x", 5);
    let snap = WorkspaceSnapshot {
        hosts: vec![a.clone(), b.clone(), d.clone()],
        ..Default::default()
    };
    // children excluding dragged: a, b; index 1 => between a and b
    let plan = plan_drop(&snap, NodeRef::Host(d.id), None, 1).unwrap();
    assert_eq!(plan.parent, None);
    assert!(plan.order_key > a.order_key && plan.order_key < b.order_key);
    let plan = plan_drop(&snap, NodeRef::Host(d.id), None, 99).unwrap();
    assert!(plan.order_key > b.order_key);
    let plan = plan_drop(&snap, NodeRef::Host(d.id), None, 0).unwrap();
    assert!(plan.order_key < a.order_key);
}

#[test]
fn drop_folder_into_descendant_rejected() {
    let w = ws("Local", WorkspaceKind::Local);
    let outer = folder(w.id, None, "outer", SortMode::Custom, 1);
    let inner = folder(w.id, Some(outer.id), "inner", SortMode::Custom, 1);
    let snap = WorkspaceSnapshot {
        folders: vec![outer.clone(), inner.clone()],
        ..Default::default()
    };
    assert_eq!(
        plan_drop(&snap, NodeRef::Folder(outer.id), Some(inner.id), 0),
        Err(DropError::IntoOwnDescendant)
    );
    assert_eq!(
        plan_drop(&snap, NodeRef::Folder(outer.id), Some(outer.id), 0),
        Err(DropError::IntoOwnDescendant)
    );
    assert!(plan_drop(&snap, NodeRef::Folder(inner.id), None, 0).is_ok());
}

#[test]
fn reorder_inside_alphabetical_rejected() {
    let w = ws("Local", WorkspaceKind::Local);
    let az = folder(w.id, None, "az", SortMode::Alphabetical, 1);
    let a = host(w.id, Some(az.id), "a", "x", 1);
    let b = host(w.id, Some(az.id), "b", "x", 2);
    let outside = host(w.id, None, "o", "x", 1);
    let snap = WorkspaceSnapshot {
        folders: vec![az.clone()],
        hosts: vec![a, b.clone(), outside.clone()],
        ..Default::default()
    };
    assert_eq!(
        plan_drop(&snap, NodeRef::Host(b.id), Some(az.id), 0),
        Err(DropError::AlphabeticalFolder)
    );
    let plan = plan_drop(&snap, NodeRef::Host(outside.id), Some(az.id), 0).unwrap();
    assert_eq!(plan.parent, Some(az.id));
    assert!(plan.order_key > b.order_key);
}

/// A host the server can sign in to by itself.
fn with_login(mut h: Host) -> Host {
    h.settings.credential = CredentialChoice::Own(Box::new(Credential {
        notes: String::new(),
        id: opnterm_core::ids::CredentialId::new(),
        workspace: h.workspace,
        name: "ops".into(),
        username: "ops".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: "made-up".into(),
        },
    }));
    h
}

/// In a server workspace a host's terminals go through the server, except
/// where the server can't: it can't ask for a login, and port forwards end
/// on the device.
#[test]
fn hosts_of_a_server_workspace_go_through_it() {
    let runs = |kind: WorkspaceKind| {
        let w = ws("Team", kind);
        let mut old = with_login(host(w.id, None, "old", "x", 1));
        // An older version's Connect from changes nothing.
        old.settings.route = Inheritable::Value(Route::Direct);
        let asks = host(w.id, None, "asks", "x", 2);
        let mut forwards = with_login(host(w.id, None, "forwards", "x", 3));
        forwards.settings.forwards = vec![opnterm_core::forward::PortForward::local(
            8080,
            "localhost",
            80,
        )];
        let snap = WorkspaceSnapshot {
            hosts: vec![old, asks, forwards],
            ..Default::default()
        };
        snap.hosts
            .iter()
            .filter(|h| opnterm_state::host_draft::connect_plan(h, &snap, &w).terminal_on_server())
            .map(|h| h.name.clone())
            .collect::<Vec<_>>()
    };
    let server = WorkspaceKind::Server {
        url: "https://opnterm.example.test".into(),
    };
    assert_eq!(runs(server), ["old"]);
    assert!(runs(WorkspaceKind::Local).is_empty());
}

#[test]
fn host_rows_show_user_at_address() {
    let w = ws("Home", WorkspaceKind::Local);
    let cred = Credential {
        notes: String::new(),
        id: opnterm_core::ids::CredentialId::new(),
        workspace: w.id,
        name: "netadmin".into(),
        username: "netadmin".into(),
        domain: None,
        kind: CredentialKind::AskEveryTime,
    };
    let mut net = folder(w.id, None, "Network", SortMode::Custom, 1);
    net.defaults.credential = CredentialChoice::Saved(cred.id);
    // Inherits the folder's credential; default port.
    let sw = host(w.id, Some(net.id), "core-sw-01", "10.0.0.2", 1);
    // Its own user, and a port that is not SSH's default.
    let mut lab = host(w.id, None, "lab", "192.168.1.70", 2);
    lab.port = Some(2222);
    lab.settings.credential = CredentialChoice::Own(Box::new(Credential {
        notes: String::new(),
        id: opnterm_core::ids::CredentialId::new(),
        workspace: w.id,
        name: String::new(),
        username: "sysadmin".into(),
        domain: None,
        kind: CredentialKind::AskEveryTime,
    }));
    // No user anywhere; IPv6 with a port gets brackets.
    let mut v6 = host(w.id, None, "v6", "fd00::5", 3);
    v6.port = Some(2200);
    // Port 22 written out is still the default.
    let mut p22 = host(w.id, None, "p22", "web.example.net", 4);
    p22.port = Some(22);
    let snap = WorkspaceSnapshot {
        scripts: Vec::new(),
        destinations: Vec::new(),
        folders: vec![net],
        hosts: vec![sw, lab, v6, p22],
        credentials: vec![cred],
        known_hosts: Vec::new(),
        snippets: Vec::new(),
        networks: Vec::new(),
    };
    let lines: Vec<String> = snap
        .hosts
        .iter()
        .map(|h| host_address_line(h, &snap, &w))
        .collect();
    assert_eq!(
        lines,
        vec![
            "netadmin@10.0.0.2",
            "sysadmin@192.168.1.70:2222",
            "[fd00::5]:2200",
            "web.example.net",
        ]
    );
    // A serial console has no address and nobody to sign in as.
    let mut console = snap.hosts[0].clone();
    console.protocol = opnterm_core::model::Protocol::Serial;
    console.address = String::new();
    assert_eq!(
        host_address_line(&console, &snap, &w),
        "Any USB serial adapter"
    );
    // The rows carry it, and searching part of an IP finds the host.
    let rows = build_rows(&[view(&w, snap)], "1.70", &HashSet::new());
    let found: Vec<String> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Host { address, .. } => Some(address.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(found, vec!["sysadmin@192.168.1.70:2222"]);
}

#[test]
fn hosts_show_under_their_parent_host_and_tags_filter() {
    let w = ws("Local", WorkspaceKind::Local);
    let lab = folder(w.id, None, "lab", SortMode::Custom, 1);
    let pve = host(w.id, Some(lab.id), "pve", "10.0.0.2", 1);
    let mut vm1 = host(w.id, None, "vm1", "10.0.0.11", 2);
    let mut vm2 = host(w.id, Some(lab.id), "vm2", "10.0.0.12", 3);
    let mut web = host(w.id, None, "web", "10.0.0.20", 4);
    vm1.settings.about.parent = Some(pve.id);
    vm2.settings.about.parent = Some(pve.id);
    vm2.settings.about.tags = vec!["prod".into()];
    web.settings.about.tags = vec!["production-ish".into(), "web".into()];
    // A circle of parents is shown flat.
    let mut a = host(w.id, None, "a", "x", 5);
    let mut b = host(w.id, None, "b", "x", 6);
    a.settings.about.parent = Some(b.id);
    b.settings.about.parent = Some(a.id);
    let snap = WorkspaceSnapshot {
        folders: vec![lab.clone()],
        hosts: vec![pve, vm1, vm2, web, a, b],
        ..Default::default()
    };
    let expanded: HashSet<_> = [lab.id].into();
    let v = [view(&w, snap)];
    let rows = build_rows(&v, "", &expanded);
    assert_eq!(
        names(&rows),
        [
            "W:Local", "0F:lab", "1H:pve", "2H:vm1", "2H:vm2", "0H:web", "0H:a", "0H:b"
        ]
    );
    assert!(matches!(&rows[3], Row::Host { nested: true, .. }));
    // A tag matches as text, and "#" matches tags only, from the start.
    let rows = build_rows(&v, "#prod", &HashSet::new());
    assert_eq!(
        names(&rows),
        ["W:Local", "0F:lab", "1H:pve", "2H:vm2", "0H:web"]
    );
    let rows = build_rows(&v, "#web", &HashSet::new());
    assert_eq!(names(&rows), ["W:Local", "0H:web"]);
    let rows = build_rows(&v, "tag:prod", &HashSet::new());
    assert_eq!(
        names(&rows),
        ["W:Local", "0F:lab", "1H:pve", "2H:vm2", "0H:web"]
    );
    let Row::Host { look, .. } = &rows[3] else {
        panic!()
    };
    assert_eq!(look.tags, ["prod"]);
}

fn in_account(
    mut v: WorkspaceView,
    email: &str,
    id: opnterm_core::ids::AccountId,
) -> WorkspaceView {
    v.account = Some(AccountLabel {
        id,
        email: email.into(),
        host: "opnterm.example.org".into(),
    });
    v
}

/// Two Local workspaces, two of one server account (listed first) and a
/// server workspace not tied to an account.
fn mixed() -> Vec<WorkspaceView> {
    let acct = opnterm_core::ids::AccountId(uuid::Uuid::new_v4());
    let server = WorkspaceKind::Server {
        url: "https://opnterm.example.org".into(),
    };
    let old = WorkspaceKind::Server {
        url: "https://old.example.org/".into(),
    };
    let snap = WorkspaceSnapshot::default;
    vec![
        in_account(
            view(&ws("Team", server.clone()), snap()),
            "me@example.org",
            acct,
        ),
        view(&ws("Home", WorkspaceKind::Local), snap()),
        in_account(view(&ws("Lab", server), snap()), "me@example.org", acct),
        view(&ws("Legacy", old), snap()),
        view(&ws("Work", WorkspaceKind::Local), snap()),
    ]
}

#[test]
fn the_workspace_picker_groups_this_computer_then_accounts() {
    let views = mixed();
    let groups: Vec<(String, Vec<String>)> = workspace_groups(&views)
        .into_iter()
        .map(|g| (g.title, g.workspaces.into_iter().map(|(_, n)| n).collect()))
        .collect();
    assert_eq!(
        groups,
        vec![
            (
                opnterm_core::words::THIS_COMPUTER_TITLE.to_string(),
                vec!["Home".to_string(), "Work".to_string()]
            ),
            (
                "me@example.org \u{b7} opnterm.example.org".to_string(),
                vec!["Team".to_string(), "Lab".to_string()]
            ),
            ("old.example.org".to_string(), vec!["Legacy".to_string()]),
        ]
    );
}

#[test]
fn the_shown_workspace_falls_back_to_the_first_when_gone() {
    let views = mixed();
    let home = views[1].workspace.id;
    let lab = views[2].workspace.id;
    assert_eq!(shown_workspace(&views, Some(lab)), Some(lab));
    // Deleted, or its account signed out: the picker's first.
    assert_eq!(
        shown_workspace(&views, Some(WorkspaceId::new())),
        Some(home)
    );
    assert_eq!(shown_workspace(&views, None), Some(home));
    assert_eq!(shown_workspace(&[], Some(lab)), None);
}

/// A locked local vault doesn't come up in place of a workspace that is
/// gone while an account is unlocked.
#[test]
fn a_shown_workspace_that_is_gone_gives_way_to_an_unlocked_account() {
    let mut views = mixed();
    let gone = Some(WorkspaceId::new());
    for v in &mut views {
        v.locked = true;
    }
    let i = views.iter().position(|v| v.account.is_some()).unwrap();
    views[i].locked = false;
    assert_eq!(shown_workspace(&views, gone), Some(views[i].workspace.id));
    // Nothing was picked yet, or the account is locked too: the first.
    let first = shown_workspace(&views, None);
    assert_ne!(first, Some(views[i].workspace.id));
    views[i].locked = true;
    assert_eq!(shown_workspace(&views, gone), first);
}

/// The workspace made at sign-in is replaced by the account's own at the
/// first sync: the account stays open, also with an unlocked local vault.
#[test]
fn an_account_stays_open_when_its_workspace_is_replaced() {
    let mut views = mixed();
    let i = views.iter().position(|v| v.account.is_some()).unwrap();
    let account = views[i].account.as_ref().unwrap().id;
    assert_eq!(
        same_account_workspace(&views, account),
        Some(views[i].workspace.id)
    );
    let other = opnterm_core::ids::AccountId(uuid::Uuid::new_v4());
    assert_eq!(same_account_workspace(&views, other), None);
    for v in &mut views {
        v.locked = true;
    }
    assert_eq!(same_account_workspace(&views, account), None);
}

#[test]
fn one_workspace_shows_only_it_but_search_looks_everywhere() {
    let w1 = ws("Home", WorkspaceKind::Local);
    let w2 = ws("Work", WorkspaceKind::Local);
    let a = host(w1.id, None, "router", "10.0.0.1", 1);
    let b = host(w2.id, None, "router-2", "10.0.1.1", 1);
    let views = vec![
        view(
            &w1,
            WorkspaceSnapshot {
                hosts: vec![a],
                ..Default::default()
            },
        ),
        view(
            &w2,
            WorkspaceSnapshot {
                hosts: vec![b],
                ..Default::default()
            },
        ),
    ];
    let shown = |filter: &str| {
        let v = sidebar_views(views.clone(), Some(w2.id), filter);
        names(&build_rows(&v, filter, &HashSet::new()))
    };
    assert_eq!(shown(""), vec!["W:Work", "0H:router-2"]);
    // Searching: every workspace, under its header (which says where).
    assert_eq!(
        shown("router"),
        vec!["W:Home", "0H:router", "W:Work", "0H:router-2"]
    );
}

#[test]
fn menu_lists_local_workspaces_then_actions() {
    let views = mixed();
    let [team, home, lab, legacy, work] = [0, 1, 2, 3, 4].map(|i| &views[i]);
    let item = |v: &WorkspaceView| WorkspaceMenuItem::Workspace {
        id: v.workspace.id,
        name: v.workspace.name.clone(),
        locked: v.locked,
    };
    // Local stands for the local workspace (Home), which is not listed twice.
    assert_eq!(
        workspace_menu(&views),
        vec![
            WorkspaceMenuItem::Local,
            item(team),
            item(lab),
            item(legacy),
            item(work),
            WorkspaceMenuItem::NewWorkspace,
            WorkspaceMenuItem::Manage,
        ]
    );
    assert!(!workspace_menu(&views).contains(&item(home)));
    // No local workspace: no Local entry; the actions stay.
    let server_only = vec![views[0].clone()];
    assert_eq!(
        workspace_menu(&server_only),
        vec![
            item(team),
            WorkspaceMenuItem::NewWorkspace,
            WorkspaceMenuItem::Manage
        ]
    );
}

#[test]
fn picking_a_menu_entry_opens_its_workspace() {
    let mut views = mixed();
    views[0].locked = true;
    let (team, home) = (views[0].workspace.id, views[1].workspace.id);
    // Local has no id of its own: it stands for the local workspace.
    assert_eq!(local_workspace(&views), Some(home));
    assert_eq!(
        menu_pick(&views, &WorkspaceMenuItem::Local),
        Some(MenuPick {
            workspace: home,
            unlock: false
        })
    );
    // A locked workspace asks to unlock (once, by the caller).
    let menu = workspace_menu(&views);
    let team_item = menu
        .iter()
        .find(|i| matches!(i, WorkspaceMenuItem::Workspace { id, .. } if *id == team))
        .expect("listed");
    assert_eq!(
        menu_pick(&views, team_item),
        Some(MenuPick {
            workspace: team,
            unlock: true
        })
    );
    // The actions open no workspace.
    assert_eq!(menu_pick(&views, &WorkspaceMenuItem::NewWorkspace), None);
    assert_eq!(menu_pick(&views, &WorkspaceMenuItem::Manage), None);
    // A locked local workspace asks too; none at all: Local picks nothing.
    views[1].locked = true;
    assert_eq!(
        menu_pick(&views, &WorkspaceMenuItem::Local).map(|p| p.unlock),
        Some(true)
    );
    let server_only = vec![views[0].clone()];
    assert_eq!(local_workspace(&server_only), None);
    assert_eq!(menu_pick(&server_only, &WorkspaceMenuItem::Local), None);
}

#[test]
fn missing_saved_workspace_falls_back() {
    let views = mixed();
    let menu = workspace_menu(&views);
    assert_eq!(menu[0], WorkspaceMenuItem::Local);
    // The local workspace when there is one.
    assert_eq!(
        shown_workspace(&views, Some(WorkspaceId::new())),
        Some(views[1].workspace.id)
    );
    // Else the first workspace.
    let server_only = vec![views[0].clone(), views[2].clone()];
    assert_eq!(
        shown_workspace(&server_only, Some(WorkspaceId::new())),
        Some(views[0].workspace.id)
    );
}

#[test]
fn new_hosts_go_into_the_shown_workspace() {
    let (a, b, c) = (WorkspaceId::new(), WorkspaceId::new(), WorkspaceId::new());
    let all = [a, b, c];
    let unlocked = |w: WorkspaceId| w != c;
    // A selection wins.
    assert_eq!(target_workspace(Some(a), Some(b), &all, unlocked), Some(a));
    // None: the shown workspace.
    assert_eq!(target_workspace(None, Some(b), &all, unlocked), Some(b));
    // The shown one is locked: the first unlocked one.
    assert_eq!(target_workspace(None, Some(c), &all, unlocked), Some(a));
    // A locked selection is passed over.
    assert_eq!(target_workspace(Some(c), Some(b), &all, unlocked), Some(b));
    assert_eq!(target_workspace(None, None, &all, |_| false), None);
}

#[test]
fn a_host_of_a_newer_type_says_to_update_and_stays_put() {
    let w = ws("Local", WorkspaceKind::Local);
    let f = folder(w.id, None, "f", SortMode::Custom, 1);
    let mut newer = host(w.id, None, "n", "x", 1);
    newer.protocol = Protocol::Unknown;
    let snap = WorkspaceSnapshot {
        folders: vec![f.clone()],
        hosts: vec![newer.clone()],
        ..Default::default()
    };
    assert_eq!(
        host_address_line(&newer, &snap, &w),
        "Update OpnTerm to open this host"
    );
    assert_eq!(
        plan_drop(&snap, NodeRef::Host(newer.id), Some(f.id), 0),
        Err(DropError::NewerHost)
    );
}
