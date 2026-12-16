// SPDX-License-Identifier: GPL-3.0-or-later
//! The same machine in several workspaces (#89, #59): matched on address
//! (any case), port, user and route, never on names or ids.
use opnterm_core::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, Folder, Host, HostSettings, Inheritable,
    Protocol, SortMode, Workspace, WorkspaceKind,
};
use opnterm_core::order::OrderKey;
use opnterm_core::same_machine::{
    Space, elsewhere_text, find_elsewhere, find_target_elsewhere, host_detail, machine_key, twins,
};

struct W {
    ws: Workspace,
    folders: Vec<Folder>,
    hosts: Vec<Host>,
    creds: Vec<Credential>,
}

impl W {
    fn new(name: &str) -> W {
        W {
            ws: Workspace {
                id: WorkspaceId::new(),
                name: name.into(),
                kind: WorkspaceKind::Local,
                defaults: HostSettings::default(),
            },
            folders: vec![],
            hosts: vec![],
            creds: vec![],
        }
    }
    fn space(&self) -> Space<'_> {
        Space {
            workspace: &self.ws,
            folders: &self.folders,
            hosts: &self.hosts,
            credentials: &self.creds,
        }
    }
    fn folder(&mut self, name: &str) -> FolderId {
        let f = Folder {
            id: FolderId::new(),
            workspace: self.ws.id,
            parent: None,
            name: name.into(),
            sort_mode: SortMode::Custom,
            order_key: OrderKey::first(),
            defaults: HostSettings::default(),
        };
        let id = f.id;
        self.folders.push(f);
        id
    }
    fn host(
        &mut self,
        name: &str,
        address: &str,
        port: Option<u16>,
        user: &str,
        folder: Option<FolderId>,
    ) -> HostId {
        let cred = Credential {
            notes: String::new(),
            id: CredentialId::new(),
            workspace: self.ws.id,
            name: user.into(),
            username: user.into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: "pw".into(),
            },
        };
        let h = Host {
            id: HostId::new(),
            workspace: self.ws.id,
            folder,
            name: name.into(),
            protocol: Protocol::Ssh,
            address: address.into(),
            port,
            order_key: OrderKey::first(),
            settings: HostSettings {
                credential: CredentialChoice::Saved(cred.id),
                ..HostSettings::default()
            },
        };
        self.creds.push(cred);
        let id = h.id;
        self.hosts.push(h);
        id
    }
    fn get(&self, id: HostId) -> &Host {
        self.hosts.iter().find(|h| h.id == id).unwrap()
    }
}

#[test]
fn the_same_address_port_and_user_is_the_same_machine() {
    let (mut home, mut local) = (W::new("Home"), W::new("Local workspace"));
    let lab = home.folder("Lab");
    let a = home.host("switch-1", "10.0.0.2", None, "admin", Some(lab));
    // Another name, the address in capitals, port 22 written out.
    let b = local.host("sw1", " 10.0.0.2 ", Some(22), "admin", None);
    let ka = machine_key(&home.space(), home.get(a));
    let kb = machine_key(&local.space(), local.get(b));
    assert_eq!(ka, kb);
    let mut caps = W::new("Caps");
    let c = caps.host("x", "NAS.lan", None, "admin", None);
    let mut low = W::new("Low");
    let d = low.host("y", "nas.lan", None, "admin", None);
    assert_eq!(
        machine_key(&caps.space(), caps.get(c)),
        machine_key(&low.space(), low.get(d))
    );
}

#[test]
fn another_user_port_or_route_is_another_machine() {
    let mut w = W::new("W");
    let base = w.host("a", "10.0.0.2", None, "admin", None);
    let user = w.host("b", "10.0.0.2", None, "root", None);
    let port = w.host("c", "10.0.0.2", Some(2222), "admin", None);
    let bastion = w.host("bastion", "bastion.lan", None, "jump", None);
    let routed = w.host("d", "10.0.0.2", None, "admin", None);
    w.hosts
        .iter_mut()
        .find(|h| h.id == routed)
        .unwrap()
        .settings
        .jump_host = Inheritable::Value(Some(bastion));
    let key = |id| machine_key(&w.space(), w.get(id));
    for other in [user, port, routed] {
        assert_ne!(key(base), key(other));
    }
}

#[test]
fn matches_are_found_in_other_workspaces_only() {
    let (mut home, mut local) = (W::new("Home"), W::new("Local workspace"));
    let lab = home.folder("Lab");
    let a = home.host("switch-1", "10.0.0.2", None, "admin", Some(lab));
    home.host("twin", "10.0.0.2", None, "admin", None);
    let b = local.host("sw1", "10.0.0.2", None, "admin", None);
    let key = machine_key(&local.space(), local.get(b));
    let found = find_elsewhere(&[home.space(), local.space()], local.ws.id, &key);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].workspace, home.ws.id);
    assert_eq!(found[0].host, a);
    assert_eq!(found[0].path, "Lab > switch-1");
    assert_eq!(
        elsewhere_text(&found),
        "This host is already in Home (Lab > switch-1, twin)."
    );
    // Its own workspace doesn't count.
    let key = machine_key(&home.space(), home.get(a));
    assert!(find_elsewhere(&[home.space()], home.ws.id, &key).is_empty());
    assert_eq!(elsewhere_text(&[]), "");
}

#[test]
fn an_imported_address_is_matched_by_address_port_and_user() {
    let mut home = W::new("Home");
    let a = home.host("nas", "NAS.lan", None, "admin", None);
    let spaces = [home.space()];
    let other = WorkspaceId::new();
    let found = find_target_elsewhere(&spaces, other, Protocol::Ssh, "nas.lan", Some(22), "admin");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].host, a);
    assert!(
        find_target_elsewhere(
            &spaces,
            other,
            Protocol::Ssh,
            "nas.lan",
            Some(2222),
            "admin"
        )
        .is_empty()
    );
    assert!(
        find_target_elsewhere(&spaces, other, Protocol::Ssh, "nas.lan", None, "root").is_empty()
    );
    assert!(
        find_target_elsewhere(&spaces, home.ws.id, Protocol::Ssh, "nas.lan", None, "admin")
            .is_empty()
    );
}

#[test]
fn ask_every_time_keeps_its_user_for_matching() {
    let (mut a, mut b) = (W::new("A"), W::new("B"));
    let x = a.host("x", "nas.lan", None, "admin", None);
    let y = b.host("y", "nas.lan", None, "admin", None);
    let z = b.host("z", "nas.lan", None, "root", None);
    for c in a.creds.iter_mut().chain(b.creds.iter_mut()) {
        c.kind = CredentialKind::AskEveryTime;
    }
    let ka = machine_key(&a.space(), a.get(x));
    assert_eq!(ka, machine_key(&b.space(), b.get(y)));
    assert_ne!(ka, machine_key(&b.space(), b.get(z)));
}

#[test]
fn twins_point_at_the_first_copy_in_another_workspace() {
    let (mut a, mut b) = (W::new("A"), W::new("B"));
    let x = a.host("x", "nas.lan", None, "admin", None);
    let same_ws = a.host("x again", "nas.lan", None, "admin", None);
    let y = b.host("y", "nas.lan", None, "admin", None);
    let other = b.host("z", "db.lan", None, "admin", None);
    let items = [(&a, x), (&a, same_ws), (&b, y), (&b, other)]
        .map(|(w, id)| (id, w.ws.id, machine_key(&w.space(), w.get(id))));
    let t = twins(items);
    assert_eq!(t.get(&y), Some(&x));
    // A second record in the same workspace is the user's own: kept.
    assert_eq!(t.get(&same_ws), None);
    assert_eq!(t.get(&other), None);
    assert_eq!(t.len(), 1);
}

#[test]
fn a_hosts_detail_names_its_folders_only_when_it_has_some() {
    let mut home = W::new("Home");
    let lab = home.folder("Lab");
    let a = home.host("switch-1", "10.0.0.2", None, "admin", Some(lab));
    let b = home.host("nas", "nas.lan", None, "admin", None);
    assert_eq!(
        host_detail(&home.space(), home.get(a)),
        "Home \u{b7} Lab \u{b7} 10.0.0.2"
    );
    assert_eq!(
        host_detail(&home.space(), home.get(b)),
        "Home \u{b7} nas.lan"
    );
}
