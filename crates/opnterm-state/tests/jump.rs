// SPDX-License-Identifier: GPL-3.0-or-later
//! Jump hosts in connection plans: set on a host or a folder, inherited,
//! each hop with its own settings.

use opnterm_core::ids::*;
use opnterm_core::jump::JumpError;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_state::*;

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "w".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn host(w: &Workspace, name: &str, protocol: Protocol, folder: Option<FolderId>) -> Host {
    Host {
        id: HostId::new(),
        workspace: w.id,
        folder,
        name: name.into(),
        protocol,
        address: format!("{name}.example"),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

/// A "Network" folder whose hosts go through its bastion, which lives in
/// the same folder; and an edge host the bastion goes through.
fn network() -> (Workspace, WorkspaceSnapshot) {
    let w = ws();
    let folder = Folder {
        id: FolderId::new(),
        workspace: w.id,
        parent: None,
        name: "Network".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    };
    let switch = host(&w, "switch", Protocol::Telnet, Some(folder.id));
    let bastion = host(&w, "bastion", Protocol::Ssh, Some(folder.id));
    let edge = host(&w, "edge", Protocol::Ssh, None);
    let mut folder = folder;
    folder.defaults.jump_host = Inheritable::Value(Some(bastion.id));
    let snap = WorkspaceSnapshot {
        folders: vec![folder],
        hosts: vec![switch, bastion, edge],
        ..Default::default()
    };
    (w, snap)
}

fn plan_of(name: &str, w: &Workspace, snap: &WorkspaceSnapshot) -> ConnectPlan {
    let h = snap.hosts.iter().find(|h| h.name == name).unwrap();
    connect_plan(h, snap, w)
}

#[test]
fn folder_hosts_go_through_their_bastion() {
    let (w, snap) = network();
    // The switch inherits the folder's jump host.
    assert_eq!(plan_of("switch", &w, &snap).via(), ["bastion"]);
    // The bastion inherits it too, and so connects directly.
    assert!(plan_of("bastion", &w, &snap).via().is_empty());
    assert!(plan_of("edge", &w, &snap).via().is_empty());
}

#[test]
fn a_hop_uses_its_own_settings_and_jump_host() {
    let (w, mut snap) = network();
    let edge = snap.hosts[2].id;
    // The bastion is only reachable through edge, and has its own login.
    let bastion = &mut snap.hosts[1];
    bastion.settings.jump_host = Inheritable::Value(Some(edge));
    bastion.settings.keepalive_secs = Inheritable::Value(5);
    let plan = plan_of("switch", &w, &snap);
    assert_eq!(plan.via(), ["edge", "bastion"]);
    let hops = plan.jumps.unwrap();
    assert_eq!(hops[1].settings.keepalive_secs.value, 5);
    assert_eq!(hops[0].settings.keepalive_secs.value, 30);
}

#[test]
fn a_host_can_opt_out_or_go_elsewhere() {
    let (w, mut snap) = network();
    let edge = snap.hosts[2].id;
    snap.hosts[0].settings.jump_host = Inheritable::Value(None);
    assert!(plan_of("switch", &w, &snap).via().is_empty());
    snap.hosts[0].settings.jump_host = Inheritable::Value(Some(edge));
    assert_eq!(plan_of("switch", &w, &snap).via(), ["edge"]);
}

#[test]
fn problems_reach_the_plan() {
    let (w, mut snap) = network();
    // The bastion is removed: hosts behind it cannot connect.
    snap.hosts.remove(1);
    assert_eq!(plan_of("switch", &w, &snap).jumps, Err(JumpError::Missing));
}

#[test]
fn the_editor_sees_loops_before_saving() {
    let (w, snap) = network();
    // Editing edge to go through the switch: fine (switch is behind the
    // bastion, which connects directly)...
    let mut edge = snap.hosts[2].clone();
    edge.settings.jump_host = Inheritable::Value(Some(snap.hosts[1].id));
    assert_eq!(jump_preview(&edge, &snap, &w), Ok(vec!["bastion".into()]));
    // ...but the bastion going through edge while edge goes through the
    // bastion is a circle.
    let mut snap2 = snap.clone();
    snap2.hosts[2] = edge;
    let mut bastion = snap2.hosts[1].clone();
    bastion.settings.jump_host = Inheritable::Value(Some(snap2.hosts[2].id));
    match jump_preview(&bastion, &snap2, &w) {
        Err(JumpError::Loop(names)) => assert_eq!(names, ["bastion", "edge", "bastion"]),
        other => panic!("{other:?}"),
    }
    // A Telnet host cannot be gone through.
    let mut edge = snap.hosts[2].clone();
    edge.settings.jump_host = Inheritable::Value(Some(snap.hosts[0].id));
    assert_eq!(
        jump_preview(&edge, &snap, &w),
        Err(JumpError::NotSsh("switch".into()))
    );
}

#[test]
fn a_proxy_command_shows_where_it_is_used() {
    let (w, mut snap) = network();
    // Set on the folder: the bastion (reached directly) uses it, and the
    // switch behind the bastion goes through the bastion's.
    snap.folders[0].defaults.proxy_command = Inheritable::Value(Some("nc %h %p".into()));
    assert_eq!(plan_of("bastion", &w, &snap).via(), ["proxy command"]);
    assert_eq!(
        plan_of("switch", &w, &snap).via(),
        ["proxy command", "bastion"]
    );
    // The edge host is outside the folder.
    assert!(plan_of("edge", &w, &snap).via().is_empty());
    // The bastion opts out: only its own setting counts for the first hop.
    snap.hosts[1].settings.proxy_command = Inheritable::Value(None);
    assert_eq!(plan_of("switch", &w, &snap).via(), ["bastion"]);
}
