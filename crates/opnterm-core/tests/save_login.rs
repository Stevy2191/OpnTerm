// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving the login typed when a host asks for it.

use opnterm_core::hub_target::{TargetUse, target_for};
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::save_login::*;
use opnterm_core::secret::Secret;

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Lab".into(),
        kind: WorkspaceKind::Server {
            url: "https://opnterm.example.test".into(),
        },
        defaults: HostSettings::default(),
    }
}

fn folder(w: &Workspace) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: w.id,
        parent: None,
        name: "Rack".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    }
}

fn host(w: &Workspace, name: &str, address: &str) -> Host {
    Host {
        id: HostId::new(),
        workspace: w.id,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: address.into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn credential(w: &Workspace, kind: CredentialKind) -> Credential {
    Credential {
        id: CredentialId::new(),
        workspace: w.id,
        name: "ops login".into(),
        username: "ops".into(),
        domain: None,
        kind,
        notes: String::new(),
    }
}

fn password() -> CredentialKind {
    CredentialKind::VaultPassword {
        password: Secret::from("pw-made-up-1"),
    }
}

fn typed(host: HostId, save: SaveFor) -> TypedLogin {
    TypedLogin {
        host,
        save,
        username: "root".into(),
        password: Secret::from("pw-made-up-2"),
    }
}

/// Two hosts without a login, in a folder without one.
fn rack(w: &Workspace) -> WorkspaceSnapshot {
    let f = folder(w);
    let mut a = host(w, "web1", "192.0.2.11");
    let mut b = host(w, "web2", "192.0.2.12");
    a.folder = Some(f.id);
    b.folder = Some(f.id);
    WorkspaceSnapshot {
        folders: vec![f],
        hosts: vec![a, b],
        ..Default::default()
    }
}

#[test]
fn a_host_without_a_login_offers_itself_and_its_folder() {
    let w = ws();
    let s = rack(&w);
    let o = offer(s.hosts[0].id, &s.hosts, &s.folders, &w).unwrap();
    assert_eq!(o.start, SaveFor::Host);
    let labels: Vec<String> = o.choices().into_iter().map(|c| c.1).collect();
    assert_eq!(labels, ["This host", "All of Rack", "Don\u{2019}t save"]);
}

#[test]
fn a_powershell_host_offers_it_too_and_telnet_does_not() {
    let w = ws();
    let mut s = rack(&w);
    s.hosts[0].protocol = Protocol::WinRm;
    assert!(offer(s.hosts[0].id, &s.hosts, &s.folders, &w).is_some());
    s.hosts[0].protocol = Protocol::Telnet;
    assert!(offer(s.hosts[0].id, &s.hosts, &s.folders, &w).is_none());
}

#[test]
fn a_host_set_to_ask_starts_from_not_saving() {
    let w = ws();
    let mut s = rack(&w);
    s.hosts[0].settings.credential =
        CredentialChoice::Own(Box::new(credential(&w, CredentialKind::AskEveryTime)));
    let o = offer(s.hosts[0].id, &s.hosts, &s.folders, &w).unwrap();
    assert_eq!((o.start, o.folder), (SaveFor::Nothing, None));
    // So does one whose folder is set to ask.
    s.folders[0].defaults.credential =
        CredentialChoice::Own(Box::new(credential(&w, CredentialKind::AskEveryTime)));
    let o = offer(s.hosts[1].id, &s.hosts, &s.folders, &w).unwrap();
    assert_eq!((o.start, o.folder), (SaveFor::Nothing, None));
}

#[test]
fn nothing_is_offered_where_it_could_not_be_saved() {
    let w = ws();
    let mut s = rack(&w);
    // Typed in the search, never saved.
    assert_eq!(offer(HostId::new(), &s.hosts, &s.folders, &w), None);
    // A shared credential whose password is missing has its own page.
    let c = credential(&w, password());
    s.hosts[0].settings.credential = CredentialChoice::Saved(c.id);
    assert_eq!(offer(s.hosts[0].id, &s.hosts, &s.folders, &w), None);
}

#[test]
fn a_login_saved_on_the_host_lets_the_server_sign_in() {
    let w = ws();
    let mut s = rack(&w);
    let id = s.hosts[0].id;
    assert!(target_for(&s.hosts[0], &s, &w, TargetUse::Unattended).is_err());
    let Some(Changed::Host(h)) = with_login(&typed(id, SaveFor::Host), &s.hosts, &s.folders) else {
        panic!("the host");
    };
    s.hosts[0] = *h;
    let t = target_for(&s.hosts[0], &s, &w, TargetUse::Unattended).unwrap();
    assert_eq!(t.username, "root");
    assert!(target_for(&s.hosts[1], &s, &w, TargetUse::Unattended).is_err());
}

#[test]
fn a_login_saved_on_the_folder_is_for_every_host_in_it() {
    let w = ws();
    let mut s = rack(&w);
    let id = s.hosts[0].id;
    let Some(Changed::Folder(f)) = with_login(&typed(id, SaveFor::Folder), &s.hosts, &s.folders)
    else {
        panic!("the folder");
    };
    s.folders[0] = *f;
    for h in &s.hosts {
        assert!(target_for(h, &s, &w, TargetUse::Unattended).is_ok());
    }
    assert_eq!(
        with_login(&typed(id, SaveFor::Nothing), &s.hosts, &s.folders),
        None
    );
}
