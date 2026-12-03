// SPDX-License-Identifier: GPL-3.0-or-later
//! WireGuard networks as records: stored per workspace, synced without
//! their keys, inherited by hosts, and carried through exports.
#![cfg(feature = "sqlite")]

use opnterm_core::export::{ConflictPolicy, Selection, apply_import, export_bundle};
use opnterm_core::ids::*;
use opnterm_core::inherit::{folder_chain, resolve};
use opnterm_core::model::*;
use opnterm_core::network::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceRepo;
use opnterm_core::store::{RecordKind, Store};
use opnterm_core::sync_store::Applied;
use opnterm_vault::{KdfParams, UnlockedVault, VaultHeader, create_vault};

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
// Throwaway keys made with `wg genkey` / `wg pubkey` for these tests.
const PEER_PUBLIC: &str = "Zj/tKXFkFz4HdsNF/RNDQJ5YpvxoeMEhB5jHIxXJLTM=";
const DEVICE_A_KEY: &str = "EIYE2SpgrJSYDoF0J9hRx3oyCz0rRk8jI1uSVXASv2k=";
const DEVICE_B_KEY: &str = "YIfukZIjHh0zXbGM5688amfU65k1wjBeZOOmvS2iFVY=";

fn workspace(id: WorkspaceId) -> Workspace {
    Workspace {
        id,
        name: "w".into(),
        kind: WorkspaceKind::Server {
            url: "https://example.test".into(),
        },
        defaults: HostSettings::default(),
    }
}

/// A store with one workspace; the vault and header to open it on
/// another store (another device of the same account).
fn setup() -> (Store, WorkspaceId, UnlockedVault, VaultHeader) {
    let store = Store::open_in_memory().unwrap();
    let (vault, header, _rk) = create_vault("correct horse battery", KDF).unwrap();
    let ws = WorkspaceId::new();
    store.create_workspace(&workspace(ws), &header).unwrap();
    (store, ws, vault, header)
}

fn home(ws: WorkspaceId) -> Network {
    Network {
        id: NetworkId::new(),
        workspace: ws,
        name: "Home".into(),
        addresses: vec!["10.10.10.2/32".parse().unwrap()],
        dns: vec!["10.10.10.1".parse().unwrap()],
        mtu: DEFAULT_MTU,
        peer: Peer {
            public_key: PEER_PUBLIC.into(),
            endpoint: "vpn.example.com:51820".into(),
            allowed_ips: vec!["192.168.1.0/24".parse().unwrap()],
            persistent_keepalive: Some(DEFAULT_KEEPALIVE),
        },
        use_when: UseNetwork::OnlyWhenAway,
    }
}

fn host(ws: WorkspaceId, name: &str, folder: Option<FolderId>) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: "192.168.1.10".into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

#[test]
fn networks_are_saved_listed_and_deleted() {
    let (store, ws, vault, _) = setup();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    let mut work = home(ws);
    work.name = "work".into();
    let home = home(ws);
    repo.save_network(&work).unwrap();
    repo.save_network(&home).unwrap();
    // By name, case ignored.
    assert_eq!(repo.networks().unwrap(), [home.clone(), work.clone()]);
    assert_eq!(
        repo.snapshot().unwrap().networks,
        [home.clone(), work.clone()]
    );

    // Another workspace's network is refused.
    let other = Network {
        workspace: WorkspaceId::new(),
        ..home.clone()
    };
    assert!(repo.save_network(&other).is_err());

    repo.save_network_key(&NetworkKey {
        network: home.id,
        private_key: DEVICE_A_KEY.into(),
        preshared_key: None,
        addresses: Vec::new(),
    })
    .unwrap();
    repo.delete_network(home.id).unwrap();
    assert_eq!(repo.networks().unwrap(), [work]);
    // Its key went with it.
    assert_eq!(repo.network_key(home.id).unwrap(), None);
}

#[test]
fn key_is_device_local() {
    let (a, ws, vault, header) = setup();
    let repo_a = WorkspaceRepo {
        store: &a,
        vault: &vault,
        workspace: ws,
    };
    let net = home(ws);
    repo_a.save_network(&net).unwrap();
    let key_a = NetworkKey {
        network: net.id,
        private_key: DEVICE_A_KEY.into(),
        preshared_key: Some("bm90IGEgcmVhbCBwcmVzaGFyZWQga2V5IGF0IGFsbCE=".into()),
        addresses: Vec::new(),
    };
    repo_a.save_network_key(&key_a).unwrap();
    assert_eq!(repo_a.network_key(net.id).unwrap(), Some(key_a.clone()));

    // What sync would send: the network, never the key.
    let dirty = a.dirty_records(&vault, &[ws]).unwrap();
    assert_eq!(
        dirty.iter().map(|r| r.kind).collect::<Vec<_>>(),
        [RecordKind::Network]
    );
    assert!(RecordKind::Network.is_synced());
    assert!(!RecordKind::NetworkKey.is_synced());
    let payload = String::from_utf8(dirty[0].payload.clone()).unwrap();
    assert!(!payload.contains(DEVICE_A_KEY));

    // A second device of the same account pulls it.
    let b = Store::open_in_memory().unwrap();
    b.create_workspace(&workspace(ws), &header).unwrap();
    let pulled: Vec<Applied> = dirty
        .into_iter()
        .map(|r| Applied::agreed(r, vec![1; 8]))
        .collect();
    b.apply_synced(&vault, &pulled, None).unwrap();
    let repo_b = WorkspaceRepo {
        store: &b,
        vault: &vault,
        workspace: ws,
    };
    assert_eq!(repo_b.networks().unwrap(), std::slice::from_ref(&net));
    // It has no key until it makes its own.
    assert_eq!(repo_b.network_key(net.id).unwrap(), None);
    let key_b = NetworkKey {
        network: net.id,
        private_key: DEVICE_B_KEY.into(),
        preshared_key: None,
        // The router gives each device its own address.
        addresses: vec!["10.10.10.3/32".parse().unwrap()],
    };
    repo_b.save_network_key(&key_b).unwrap();
    assert_eq!(repo_b.network_key(net.id).unwrap(), Some(key_b.clone()));
    assert_eq!(key_b.addresses(&net), key_b.addresses.as_slice());
    assert_eq!(key_a.addresses(&net), net.addresses.as_slice());
    // Its key does not travel back either, and A's is untouched.
    assert!(b.dirty_records(&vault, &[ws]).unwrap().is_empty());
    assert_eq!(repo_a.network_key(net.id).unwrap(), Some(key_a));

    // A key pulled from a server anyway is refused.
    let smuggled = a
        .sync_record(&vault, ws, network_key_id(net.id))
        .unwrap()
        .unwrap();
    assert!(
        b.apply_synced(&vault, &[Applied::agreed(smuggled, vec![1; 8])], None)
            .is_err()
    );
}

#[test]
fn old_record_inherits_network() {
    // A host saved before networks existed has no `network` key.
    let ws = WorkspaceId::new();
    let mut json = serde_json::to_value(host(ws, "old", None)).unwrap();
    json["settings"].as_object_mut().unwrap().remove("network");
    let old: Host = serde_json::from_value(json).unwrap();
    assert_eq!(old.settings.network, Inheritable::Inherit);

    // It takes the folder's network; with none anywhere, the app default
    // is none.
    let net = home(ws);
    let mut folder = Folder {
        id: FolderId::new(),
        workspace: ws,
        parent: None,
        name: "Home lab".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    };
    let w = workspace(ws);
    let e = resolve(&old, &[], &w, &[]);
    assert_eq!(e.network.value, None);
    assert_eq!(
        network_route(e.network.value, std::slice::from_ref(&net)),
        NetworkRoute::None
    );

    folder.defaults.network = Inheritable::Value(Some(net.id));
    let old = Host {
        folder: Some(folder.id),
        ..old
    };
    let folders = [folder];
    let chain = folder_chain(&folders, old.folder);
    let e = resolve(&old, &chain, &w, &[]);
    assert_eq!(e.network.value, Some(net.id));
    assert_eq!(
        network_route(e.network.value, std::slice::from_ref(&net)),
        NetworkRoute::Through(&net)
    );

    // The network was deleted: read as none, with a notice.
    assert_eq!(
        network_route(e.network.value, &[]),
        NetworkRoute::Deleted(net.id)
    );
}

#[test]
fn exports_carry_networks_without_keys() {
    let (store, ws, vault, header) = setup();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws,
    };
    let net = home(ws);
    let mut other = home(ws);
    other.name = "Office".into();
    other.peer.endpoint = "office.example.com:51820".into();
    repo.save_network(&net).unwrap();
    repo.save_network(&other).unwrap();
    repo.save_network_key(&NetworkKey {
        network: net.id,
        private_key: DEVICE_A_KEY.into(),
        preshared_key: None,
        addresses: Vec::new(),
    })
    .unwrap();
    let mut nas = host(ws, "nas", None);
    nas.settings.network = Inheritable::Value(Some(net.id));
    repo.save_host(&nas).unwrap();

    // Even with secrets, a whole export has the networks but no key.
    let snap = repo.snapshot().unwrap();
    let all = export_bundle(&snap, &Selection::default(), true);
    assert_eq!(all.networks.len(), 2);
    let text = serde_json::to_string(&all).unwrap();
    assert!(!text.contains(DEVICE_A_KEY));

    // Part of a workspace: only the networks its hosts use.
    let part = export_bundle(
        &snap,
        &Selection {
            hosts: vec![nas.id],
            ..Default::default()
        },
        false,
    );
    assert_eq!(part.networks, std::slice::from_ref(&net));

    // Into another workspace: a new network, and the host follows it.
    let ws2 = WorkspaceId::new();
    store.create_workspace(&workspace(ws2), &header).unwrap();
    let repo2 = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws2,
    };
    let p = apply_import(part.clone(), &repo2, None, ConflictPolicy::KeepBoth, false).unwrap();
    assert_eq!((p.networks, p.network_duplicates), (1, 0));
    let nets = repo2.networks().unwrap();
    assert_eq!(nets.len(), 1);
    assert_ne!(nets[0].id, net.id);
    assert_eq!(nets[0].workspace, ws2);
    assert_eq!(repo2.network_key(nets[0].id).unwrap(), None);
    let hosts = repo2.hosts().unwrap();
    assert_eq!(
        hosts[0].settings.network,
        Inheritable::Value(Some(nets[0].id))
    );

    // Again: the same network is already there, so it is reused.
    let p = apply_import(part.clone(), &repo2, None, ConflictPolicy::KeepBoth, false).unwrap();
    assert_eq!((p.networks, p.network_duplicates), (1, 1));
    assert_eq!(repo2.networks().unwrap().len(), 1);
    assert!(
        repo2
            .hosts()
            .unwrap()
            .iter()
            .all(|h| h.settings.network == Inheritable::Value(Some(nets[0].id)))
    );

    // A file whose host names a network the file does not have: the host
    // inherits again.
    let mut missing = part;
    missing.networks.clear();
    let ws3 = WorkspaceId::new();
    store.create_workspace(&workspace(ws3), &header).unwrap();
    let repo3 = WorkspaceRepo {
        store: &store,
        vault: &vault,
        workspace: ws3,
    };
    apply_import(missing, &repo3, None, ConflictPolicy::KeepBoth, false).unwrap();
    assert_eq!(
        repo3.hosts().unwrap()[0].settings.network,
        Inheritable::Inherit
    );
}
