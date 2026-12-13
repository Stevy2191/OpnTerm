// SPDX-License-Identifier: GPL-3.0-or-later
//! Fill sudo on a host whose sudo password comes from its folder (Review
//! Focus 5). A session offers the password in `Opened::sudo_password`,
//! which `opnterm_connect::open` and the server route read from the
//! connect plan's host. So this checks what a phone connects with: the
//! plan for a host with no sudo password of its own, inside a folder that
//! has one. (The session fixtures need an SSH server; this needs none.)

use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::secret::Secret;
use opnterm_state::connect_plan;

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "w".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn folder(w: &Workspace, parent: Option<FolderId>, sudo: Option<&str>) -> Folder {
    let mut defaults = HostSettings::default();
    defaults.about.sudo_password = sudo.map(Secret::from);
    Folder {
        id: FolderId::new(),
        workspace: w.id,
        parent,
        name: "f".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults,
    }
}

fn host(w: &Workspace, folder: Option<FolderId>, sudo: Option<&str>) -> Host {
    let mut settings = HostSettings::default();
    settings.about.sudo_password = sudo.map(Secret::from);
    Host {
        id: HostId::new(),
        workspace: w.id,
        folder,
        name: "h".into(),
        protocol: Protocol::Ssh,
        address: "h.example".into(),
        port: None,
        order_key: OrderKey::first(),
        settings,
    }
}

fn sudo_of(h: &Host, folders: Vec<Folder>, w: &Workspace) -> Option<String> {
    let snap = WorkspaceSnapshot {
        folders,
        hosts: vec![h.clone()],
        ..Default::default()
    };
    connect_plan(h, &snap, w)
        .host
        .settings
        .about
        .sudo_password
        .map(|s| s.expose().to_string())
}

#[test]
fn a_host_gets_its_folders_sudo_password() {
    let w = ws();
    let f = folder(&w, None, Some("from-folder"));
    let h = host(&w, Some(f.id), None);
    assert_eq!(sudo_of(&h, vec![f], &w).as_deref(), Some("from-folder"));
}

#[test]
fn the_nearest_folder_wins_and_the_host_beats_both() {
    let w = ws();
    let outer = folder(&w, None, Some("outer"));
    let inner = folder(&w, Some(outer.id), Some("inner"));
    let h = host(&w, Some(inner.id), None);
    assert_eq!(
        sudo_of(&h, vec![outer.clone(), inner.clone()], &w).as_deref(),
        Some("inner")
    );
    let own = host(&w, Some(inner.id), Some("own"));
    assert_eq!(
        sudo_of(&own, vec![outer, inner], &w).as_deref(),
        Some("own")
    );
}

#[test]
fn a_folder_further_up_passes_it_down_and_no_folder_means_none() {
    let w = ws();
    let outer = folder(&w, None, Some("outer"));
    let inner = folder(&w, Some(outer.id), None);
    let h = host(&w, Some(inner.id), None);
    assert_eq!(
        sudo_of(&h, vec![outer, inner], &w).as_deref(),
        Some("outer")
    );
    assert_eq!(sudo_of(&host(&w, None, None), vec![], &w), None);
}
