// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::{Folder, Host, HostSettings, Protocol, SortMode};
use opnterm_core::order::{NodeRef, OrderKey, natural_cmp, sorted_children};

fn folder(name: &str, parent: Option<FolderId>, key: OrderKey) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: WorkspaceId::new(),
        parent,
        name: name.into(),
        sort_mode: SortMode::Custom,
        order_key: key,
        defaults: HostSettings::default(),
    }
}

fn host(name: &str, folder: Option<FolderId>, key: OrderKey) -> Host {
    Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: "example.com".into(),
        port: None,
        order_key: key,
        settings: HostSettings::default(),
    }
}

fn host_names(hosts: &[Host], refs: &[NodeRef]) -> Vec<String> {
    refs.iter()
        .map(|r| match r {
            NodeRef::Host(id) => hosts.iter().find(|h| h.id == *id).unwrap().name.clone(),
            NodeRef::Folder(_) => panic!("unexpected folder"),
        })
        .collect()
}

#[test]
fn between_orders_strictly() {
    // front
    let mut next = OrderKey::first();
    for _ in 0..200 {
        let k = OrderKey::between(None, Some(&next));
        assert!(k < next);
        next = k;
    }
    // end
    let mut prev = OrderKey::first();
    for _ in 0..200 {
        let k = OrderKey::between(Some(&prev), None);
        assert!(k > prev);
        prev = k;
    }
    // middle: always insert right after `a`, squeezing towards `b`
    let a = OrderKey::first();
    let b = OrderKey::between(Some(&a), None);
    let mut hi = b.clone();
    for _ in 0..200 {
        let k = OrderKey::between(Some(&a), Some(&hi));
        assert!(a < k && k < hi);
        hi = k;
    }
    // middle: squeeze towards `b` from below
    let mut lo = a.clone();
    for _ in 0..200 {
        let k = OrderKey::between(Some(&lo), Some(&b));
        assert!(lo < k && k < b);
        lo = k;
    }
}

#[test]
fn natural_sort() {
    let mut names = vec!["sw10", "Core", "sw2", "core-b", "SW1"];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(names, vec!["Core", "core-b", "SW1", "sw2", "sw10"]);
}

#[test]
fn alphabetical_keeps_custom_keys() {
    let k1 = OrderKey::first();
    let k2 = OrderKey::between(Some(&k1), None);
    let k3 = OrderKey::between(Some(&k2), None);
    // custom order: zeta, alpha, mid
    let hosts = vec![
        host("zeta", None, k1),
        host("alpha", None, k2),
        host("mid", None, k3),
    ];
    let custom = sorted_children(&[], &hosts, None, SortMode::Custom);
    assert_eq!(host_names(&hosts, &custom), ["zeta", "alpha", "mid"]);
    let alpha = sorted_children(&[], &hosts, None, SortMode::Alphabetical);
    assert_eq!(host_names(&hosts, &alpha), ["alpha", "mid", "zeta"]);
    let again = sorted_children(&[], &hosts, None, SortMode::Custom);
    assert_eq!(custom, again);
}

#[test]
fn folders_before_hosts() {
    let k1 = OrderKey::first();
    let k2 = OrderKey::between(Some(&k1), None);
    let f = folder("zzz", None, k2.clone());
    let sub = folder("sub", Some(f.id), k1.clone());
    let h_root = host("aaa", None, k1.clone());
    let h_in = host("inner", Some(f.id), k1);
    let folders = vec![f.clone(), sub.clone()];
    let hosts = vec![h_root.clone(), h_in.clone()];
    for mode in [SortMode::Custom, SortMode::Alphabetical] {
        assert_eq!(
            sorted_children(&folders, &hosts, None, mode),
            vec![NodeRef::Folder(f.id), NodeRef::Host(h_root.id)]
        );
        assert_eq!(
            sorted_children(&folders, &hosts, Some(f.id), mode),
            vec![NodeRef::Folder(sub.id), NodeRef::Host(h_in.id)]
        );
    }
}
