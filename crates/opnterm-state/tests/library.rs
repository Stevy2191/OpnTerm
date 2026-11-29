// SPDX-License-Identifier: GPL-3.0-or-later
mod common;
use common::*;
use opnterm_core::model::*;
use opnterm_core::order::{NodeRef, OrderKey, sorted_children};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_state::*;

fn order(snap: &WorkspaceSnapshot, parent: Option<opnterm_core::ids::FolderId>) -> Vec<String> {
    let mode = parent
        .and_then(|p| snap.folders.iter().find(|f| f.id == p))
        .map_or(SortMode::Custom, |f| f.sort_mode);
    sorted_children(&snap.folders, &snap.hosts, parent, mode)
        .into_iter()
        .map(|n| match n {
            NodeRef::Folder(id) => snap
                .folders
                .iter()
                .find(|f| f.id == id)
                .unwrap()
                .name
                .clone(),
            NodeRef::Host(id) => snap.hosts.iter().find(|h| h.id == id).unwrap().name.clone(),
        })
        .collect()
}

fn apply(snap: &mut WorkspaceSnapshot, r: Record) {
    match r {
        Record::Folder(f) => {
            let slot = snap.folders.iter_mut().find(|x| x.id == f.id).unwrap();
            *slot = f;
        }
        Record::Host(h) => {
            let slot = snap.hosts.iter_mut().find(|x| x.id == h.id).unwrap();
            *slot = h;
        }
    }
}

#[test]
fn next_order_key_appends_after_last_of_kind() {
    let w = ws();
    let net = folder(&w, None, "Network", 1);
    let a = host(&w, Some(net.id), "a", 3);
    let b = host(&w, Some(net.id), "b", 1);
    let root = host(&w, None, "r", 9);
    let snap = WorkspaceSnapshot {
        folders: vec![net.clone()],
        hosts: vec![a.clone(), b, root.clone()],
        ..Default::default()
    };
    let k = next_order_key(&snap, Some(net.id), false);
    assert!(k > a.order_key, "after the folder's last host");
    // Empty parent: some key; a folder key ignores hosts.
    let empty = next_order_key(&snap, Some(opnterm_core::ids::FolderId::new()), false);
    assert_eq!(empty, OrderKey::between(None, None));
    let fk = next_order_key(&snap, None, true);
    assert!(fk > net.order_key);
}

#[test]
fn drop_place_thresholds() {
    assert_eq!(drop_place(0.1, true), DropPlace::Before);
    assert_eq!(drop_place(0.5, true), DropPlace::Into);
    assert_eq!(drop_place(0.9, true), DropPlace::After);
    assert_eq!(drop_place(0.4, false), DropPlace::Before);
    assert_eq!(drop_place(0.6, false), DropPlace::After);
}

#[test]
fn drag_reorders_hosts_in_custom_folder() {
    let w = ws();
    let net = folder(&w, None, "Network", 1);
    let a = host(&w, Some(net.id), "a", 1);
    let b = host(&w, Some(net.id), "b", 2);
    let c = host(&w, Some(net.id), "c", 3);
    let mut snap = WorkspaceSnapshot {
        folders: vec![net.clone()],
        hosts: vec![a.clone(), b.clone(), c.clone()],
        ..Default::default()
    };
    // c before a
    let r = plan_move(
        &snap,
        NodeRef::Host(c.id),
        DropTarget::Node(NodeRef::Host(a.id), DropPlace::Before),
    )
    .unwrap()
    .unwrap();
    apply(&mut snap, r);
    assert_eq!(order(&snap, Some(net.id)), ["c", "a", "b"]);
    // c after b
    let r = plan_move(
        &snap,
        NodeRef::Host(c.id),
        DropTarget::Node(NodeRef::Host(b.id), DropPlace::After),
    )
    .unwrap()
    .unwrap();
    apply(&mut snap, r);
    assert_eq!(order(&snap, Some(net.id)), ["a", "b", "c"]);
    // onto itself: nothing
    assert_eq!(
        plan_move(
            &snap,
            NodeRef::Host(c.id),
            DropTarget::Node(NodeRef::Host(c.id), DropPlace::Before)
        ),
        Ok(None)
    );
}

#[test]
fn drag_into_folder_and_to_root() {
    let w = ws();
    let net = folder(&w, None, "Network", 1);
    let srv = folder(&w, None, "Servers", 2);
    let a = host(&w, Some(net.id), "a", 1);
    let x = host(&w, Some(srv.id), "x", 1);
    let mut snap = WorkspaceSnapshot {
        folders: vec![net.clone(), srv.clone()],
        hosts: vec![a.clone(), x],
        ..Default::default()
    };
    let r = plan_move(
        &snap,
        NodeRef::Host(a.id),
        DropTarget::Node(NodeRef::Folder(srv.id), DropPlace::Into),
    )
    .unwrap()
    .unwrap();
    apply(&mut snap, r);
    assert_eq!(order(&snap, Some(srv.id)), ["x", "a"]);
    let r = plan_move(&snap, NodeRef::Host(a.id), DropTarget::Root)
        .unwrap()
        .unwrap();
    apply(&mut snap, r);
    assert_eq!(order(&snap, None), ["Network", "Servers", "a"]);
    // A folder cannot go into itself.
    assert_eq!(
        plan_move(
            &snap,
            NodeRef::Folder(net.id),
            DropTarget::Node(NodeRef::Folder(net.id), DropPlace::Into)
        ),
        Ok(None)
    );
    // Folder before another folder.
    let r = plan_move(
        &snap,
        NodeRef::Folder(srv.id),
        DropTarget::Node(NodeRef::Folder(net.id), DropPlace::Before),
    )
    .unwrap()
    .unwrap();
    apply(&mut snap, r);
    assert_eq!(order(&snap, None), ["Servers", "Network", "a"]);
}

#[test]
fn drop_into_descendant_is_refused() {
    let w = ws();
    let net = folder(&w, None, "Network", 1);
    let leg = folder(&w, Some(net.id), "Legacy", 1);
    let snap = WorkspaceSnapshot {
        folders: vec![net.clone(), leg.clone()],
        ..Default::default()
    };
    assert_eq!(
        plan_move(
            &snap,
            NodeRef::Folder(net.id),
            DropTarget::Node(NodeRef::Folder(leg.id), DropPlace::Into)
        ),
        Err(DropError::IntoOwnDescendant)
    );
}

#[test]
fn alphabetical_folder_sorts_naturally() {
    let w = ws();
    let mut sw = folder(&w, None, "Switches", 1);
    sw.sort_mode = SortMode::Alphabetical;
    let snap = WorkspaceSnapshot {
        hosts: vec![
            host(&w, Some(sw.id), "sw10", 1),
            host(&w, Some(sw.id), "sw2", 2),
            host(&w, Some(sw.id), "SW1", 3),
        ],
        folders: vec![sw.clone()],
        ..Default::default()
    };
    assert_eq!(order(&snap, Some(sw.id)), ["SW1", "sw2", "sw10"]);
    let back = toggled_sort(&sw);
    assert_eq!(back.sort_mode, SortMode::Custom);
    assert_eq!(sort_label(SortMode::Alphabetical), "A\u{2013}Z");
}

#[test]
fn subtree_paths_and_choices() {
    let w = ws();
    let net = folder(&w, None, "Network", 1);
    let leg = folder(&w, Some(net.id), "Legacy", 1);
    let srv = folder(&w, None, "Servers", 2);
    let h1 = host(&w, Some(net.id), "a", 1);
    let h2 = host(&w, Some(leg.id), "b", 1);
    let h3 = host(&w, Some(srv.id), "c", 1);
    let snap = WorkspaceSnapshot {
        folders: vec![srv.clone(), leg.clone(), net.clone()],
        hosts: vec![h1.clone(), h2.clone(), h3],
        ..Default::default()
    };
    let (fs, hs) = subtree(&snap, net.id);
    assert_eq!(fs, vec![net.id, leg.id]);
    assert_eq!(hs.len(), 2);
    assert!(hs.contains(&h1.id) && hs.contains(&h2.id));
    assert_eq!(
        folder_path(&snap, "Home", Some(leg.id)),
        "Home \u{203a} Network \u{203a} Legacy"
    );
    assert_eq!(folder_path(&snap, "Home", None), "Home");
    let names: Vec<String> = folder_choices(&snap).into_iter().map(|(_, n)| n).collect();
    assert_eq!(names, ["Network", "Network \u{203a} Legacy", "Servers"]);
}

#[test]
fn device_types_and_export_names() {
    let c = device_choices();
    assert_eq!(c[0], DeviceProfile::Auto);
    assert_eq!(device_label(&c[1]), "Cisco IOS");
    assert_eq!(export_file_name("Home/Network"), "Home_Network.opnterm");
    assert_eq!(export_file_name("  "), "export.opnterm");
    let s = export_selection(NodeRef::Host(opnterm_core::ids::HostId::new()));
    assert!(s.folders.is_empty() && s.hosts.len() == 1);
}

#[test]
fn new_folders_nest_and_go_last() {
    let w = ws();
    let mut snap = opnterm_core::repo::WorkspaceSnapshot::default();
    let top = new_folder(&snap, w.id, None, "  Network ").unwrap();
    assert_eq!(top.name, "Network");
    assert_eq!(top.parent, None);
    snap.folders.push(top.clone());
    let second = new_folder(&snap, w.id, None, "Servers").unwrap();
    assert!(top.order_key < second.order_key);
    // Nested inside "Network".
    let child = new_folder(&snap, w.id, Some(top.id), "Legacy gear").unwrap();
    assert_eq!(child.parent, Some(top.id));
    assert_eq!(child.workspace, w.id);
    assert_eq!(
        new_folder(&snap, w.id, None, "   ").unwrap_err(),
        "Enter a name for the folder."
    );
}
