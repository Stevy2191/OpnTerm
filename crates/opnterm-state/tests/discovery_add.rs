// SPDX-License-Identifier: GPL-3.0-or-later
//! Discovery "Add N hosts" into a folder (page 6, Review Focus 6): each
//! host once, hosts already saved skipped, and the new ones sync.
mod sync_common;

use opnterm_core::ids::AccountId;
use opnterm_state::{FoundDevice, add_found_hosts};
use opnterm_vault::create_server_vault;
use sync_common::*;
use uuid::Uuid;

fn found(addr: &str, name: Option<&str>, ports: &[u16]) -> FoundDevice {
    FoundDevice {
        addr: addr.parse().unwrap(),
        name: name.map(str::to_string),
        names: Vec::new(),
        model: None,
        host_names: Vec::new(),
        ping: true,
        open_ports: ports.to_vec(),
        mac: None,
        vendor: None,
        arp_only: false,
    }
}

#[test]
fn adds_each_host_once_skips_saved_and_syncs() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut a, ws) = device(&header, user, "Home");
    let lab = opnterm_core::model::Folder {
        id: opnterm_core::ids::FolderId::new(),
        workspace: ws,
        parent: None,
        name: "Lab".into(),
        order_key: opnterm_core::order::OrderKey::first(),
        sort_mode: opnterm_core::model::SortMode::Custom,
        defaults: Default::default(),
    };
    a.save_folder(&lab).unwrap();
    let mut saved = host(ws, "nas01");
    saved.address = "10.1.80.40".into();
    a.save_host(&saved).unwrap();
    round(&mut a, acct, &server);

    let devices = vec![
        found("10.1.80.15", Some("sandbox"), &[22, 80]),
        found("10.1.80.40", Some("nas01"), &[22, 443]),
        found("10.1.80.2", Some("switch-core"), &[22, 161]),
        // The same device twice in the list counts once.
        found("10.1.80.15", Some("sandbox"), &[22, 80]),
    ];
    let r = add_found_hosts(&mut a, ws, Some(lab.id), &devices).unwrap();
    assert_eq!(r.added.len(), 2);
    assert_eq!(r.skipped, 1);
    {
        let snap = a.snapshot(ws).unwrap();
        let mut in_lab: Vec<&str> = snap
            .hosts
            .iter()
            .filter(|h| h.folder == Some(lab.id))
            .map(|h| h.address.as_str())
            .collect();
        in_lab.sort();
        assert_eq!(in_lab, ["10.1.80.15", "10.1.80.2"]);
        // The saved one stayed where it was, and nothing was duplicated.
        assert_eq!(snap.hosts.len(), 3);
        assert!(
            snap.hosts
                .iter()
                .any(|h| h.address == "10.1.80.40" && h.folder.is_none())
        );
    }

    // Adding the same list again adds nothing.
    let again = add_found_hosts(&mut a, ws, Some(lab.id), &devices).unwrap();
    assert!(again.added.is_empty());
    assert_eq!(again.skipped, 3);
    assert_eq!(a.snapshot(ws).unwrap().hosts.len(), 3);

    // The new hosts are dirty records, and another device receives them.
    round(&mut a, acct, &server);
    let (mut b, _) = device(&header, user, "Work");
    round(&mut b, acct, &server);
    let snap = b.snapshot(ws).unwrap();
    assert_eq!(snap.hosts.len(), 3);
    assert_eq!(
        snap.hosts
            .iter()
            .filter(|h| h.folder == Some(lab.id))
            .count(),
        2
    );
}

#[test]
fn a_missing_folder_adds_nothing() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let (mut a, ws) = device(&header, Uuid::new_v4(), "Home");
    let gone = opnterm_core::ids::FolderId::new();
    assert!(add_found_hosts(&mut a, ws, Some(gone), &[found("10.0.0.1", None, &[22])]).is_err());
    assert!(a.snapshot(ws).unwrap().hosts.is_empty());
}
