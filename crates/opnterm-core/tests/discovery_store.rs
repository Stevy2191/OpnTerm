// SPDX-License-Identifier: GPL-3.0-or-later
//! The device-local Discovery store: remembered networks, their devices,
//! scans saved in one go, clearing history, and working beside the app's
//! own connection.
#![cfg(feature = "sqlite")]

use opnterm_core::discovery_store::{DISCOVERY_SINCE, DiscoveryDb};
use opnterm_core::store::Store;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Dev {
    name: String,
    ips: Vec<String>,
}

fn dev(name: &str, ip: &str) -> Dev {
    Dev {
        name: name.into(),
        ips: vec![ip.into()],
    }
}

/// A store on disk, migrated, and a Discovery connection to it.
fn open() -> (tempfile::TempDir, Store, DiscoveryDb) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db.sqlite")).unwrap();
    let db = DiscoveryDb::open(&store.discovery_path().unwrap()).unwrap();
    (dir, store, db)
}

#[test]
fn opens_only_a_migrated_store() {
    assert!(Store::open_in_memory().unwrap().discovery_path().is_none());

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.pragma_update(None, "user_version", DISCOVERY_SINCE - 1)
            .unwrap();
    }
    // It never migrates; that is Store::open's job.
    assert!(DiscoveryDb::open(&path).is_err());
    // A missing file is not created.
    assert!(DiscoveryDb::open(&dir.path().join("missing.sqlite")).is_err());
    assert!(!dir.path().join("missing.sqlite").exists());
}

#[test]
fn networks_are_remembered_and_renamed() {
    let (_d, _s, db) = open();
    assert!(db.networks().unwrap().is_empty());
    let home = db
        .add_network(
            "192.168.1.0/24",
            Some("a4:83:e7:01:02:03"),
            Some("Home"),
            1_000,
        )
        .unwrap();
    let lab = db.add_network("10.0.0.0/24", None, None, 2_000).unwrap();
    assert_ne!(home, lab);

    // The most recently seen first.
    let all = db.networks().unwrap();
    assert_eq!(all.iter().map(|n| n.id).collect::<Vec<_>>(), [lab, home]);
    let n = db.network(home).unwrap().unwrap();
    assert_eq!(n.subnet, "192.168.1.0/24");
    assert_eq!(n.gateway_mac.as_deref(), Some("a4:83:e7:01:02:03"));
    assert_eq!(n.wifi.as_deref(), Some("Home"));
    assert_eq!(
        (n.name, n.first_seen, n.last_seen, n.devices),
        (None, 1_000, 1_000, 0)
    );

    db.rename_network(home, Some("Home office")).unwrap();
    assert_eq!(
        db.network(home).unwrap().unwrap().name.as_deref(),
        Some("Home office")
    );
    db.rename_network(home, None).unwrap();
    assert_eq!(db.network(home).unwrap().unwrap().name, None);
    // Unknown ids are ignored.
    db.rename_network(9_999, Some("x")).unwrap();
    assert_eq!(db.network(9_999).unwrap(), None);
}

#[test]
fn a_scan_updates_the_network_and_its_devices() {
    let (_d, _s, db) = open();
    let net = db
        .add_network(
            "192.168.1.0/24",
            Some("a4:83:e7:01:02:03"),
            Some("Home"),
            1_000,
        )
        .unwrap();
    let (a, b) = (dev("printer", "192.168.1.20"), dev("nas", "192.168.1.30"));
    db.save_scan(
        net,
        None,
        None,
        2_000,
        &[("a".into(), &a), ("b".into(), &b)],
        &[],
    )
    .unwrap();
    let n = db.network(net).unwrap().unwrap();
    // Unknown gateway MAC and Wi-Fi name keep what was known.
    assert_eq!(n.gateway_mac.as_deref(), Some("a4:83:e7:01:02:03"));
    assert_eq!(n.wifi.as_deref(), Some("Home"));
    assert_eq!((n.first_seen, n.last_seen, n.devices), (1_000, 2_000, 2));
    assert_eq!(
        db.devices::<Dev>(net).unwrap(),
        [("a".to_string(), a.clone()), ("b".to_string(), b)]
    );

    // A later scan: one device replaced, one removed, a new Wi-Fi name.
    let a2 = dev("printer", "192.168.1.21");
    db.save_scan(
        net,
        None,
        Some("Home 5G"),
        3_000,
        &[("a".into(), &a2)],
        &["b".into()],
    )
    .unwrap();
    assert_eq!(
        db.devices::<Dev>(net).unwrap(),
        [("a".to_string(), a2.clone())]
    );
    assert_eq!(
        db.network(net).unwrap().unwrap().wifi.as_deref(),
        Some("Home 5G")
    );

    // Last seen never goes back (a slow scan finishing after a newer one).
    db.save_scan::<Dev>(net, None, None, 2_500, &[], &[])
        .unwrap();
    assert_eq!(db.network(net).unwrap().unwrap().last_seen, 3_000);

    // Saving one device (an override or a note) does not touch last seen.
    let a3 = dev("office printer", "192.168.1.21");
    db.save_device(net, "a", &a3).unwrap();
    assert_eq!(db.device::<Dev>(net, "a").unwrap(), Some(a3));
    assert_eq!(db.network(net).unwrap().unwrap().last_seen, 3_000);
    assert_eq!(db.device::<Dev>(net, "missing").unwrap(), None);
}

#[test]
fn devices_are_kept_per_network() {
    let (_d, _s, db) = open();
    let home = db.add_network("192.168.1.0/24", None, None, 1).unwrap();
    let work = db.add_network("192.168.1.0/24", None, None, 2).unwrap();
    db.save_device(home, "k", &dev("home tv", "192.168.1.5"))
        .unwrap();
    db.save_device(work, "k", &dev("work printer", "192.168.1.5"))
        .unwrap();
    assert_eq!(
        db.device::<Dev>(home, "k").unwrap().unwrap().name,
        "home tv"
    );
    assert_eq!(
        db.device::<Dev>(work, "k").unwrap().unwrap().name,
        "work printer"
    );
}

#[test]
fn unreadable_devices_are_left_out() {
    let (_d, _s, db) = open();
    let net = db.add_network("10.0.0.0/24", None, None, 1).unwrap();
    db.save_device(net, "good", &dev("x", "10.0.0.2")).unwrap();
    // Written by another version of the app, in a shape this one cannot read.
    db.save_device(net, "odd", &serde_json::json!({ "other": 1 }))
        .unwrap();
    let devs = db.devices::<Dev>(net).unwrap();
    assert_eq!(
        devs.iter().map(|d| d.0.as_str()).collect::<Vec<_>>(),
        ["good"]
    );
    assert_eq!(db.device::<Dev>(net, "odd").unwrap(), None);
    // Still counted and still there for a version that can read it.
    assert_eq!(db.network(net).unwrap().unwrap().devices, 2);
}

#[test]
fn a_scan_of_a_forgotten_network_writes_nothing() {
    let (_d, _s, db) = open();
    let net = db.add_network("10.0.0.0/24", None, None, 1).unwrap();
    db.clear_network(net).unwrap();
    let d = dev("x", "10.0.0.2");
    assert!(
        db.save_scan(net, None, None, 2, &[("k".into(), &d)], &[])
            .is_err()
    );
    assert!(db.save_device(net, "k", &d).is_err());
    // No device rows were left without a network.
    let again = db.add_network("10.0.0.0/24", None, None, 3).unwrap();
    assert!(db.devices::<Dev>(net).unwrap().is_empty());
    assert!(db.devices::<Dev>(again).unwrap().is_empty());
}

#[test]
fn history_is_cleared_per_network_or_all() {
    let (_d, _s, db) = open();
    let home = db.add_network("192.168.1.0/24", None, None, 1).unwrap();
    let work = db.add_network("10.0.0.0/24", None, None, 2).unwrap();
    for net in [home, work] {
        db.save_device(net, "k", &dev("x", "1.2.3.4")).unwrap();
    }
    db.clear_network(home).unwrap();
    assert_eq!(db.network(home).unwrap(), None);
    assert!(db.devices::<Dev>(home).unwrap().is_empty());
    assert_eq!(db.network(work).unwrap().unwrap().devices, 1);
    // Clearing an unknown network is not an error.
    db.clear_network(home).unwrap();

    db.clear_all().unwrap();
    assert!(db.networks().unwrap().is_empty());
    assert!(db.devices::<Dev>(work).unwrap().is_empty());
}

#[test]
fn works_beside_the_apps_own_connection() {
    let (dir, store, db) = open();
    let net = db.add_network("10.0.0.0/24", None, None, 1).unwrap();
    // The app keeps writing through its own connection meanwhile.
    store.checkpoint().unwrap();
    db.save_device(net, "k", &dev("x", "10.0.0.2")).unwrap();

    // A second Discovery connection (another window) sees the same data.
    let other = DiscoveryDb::open(&dir.path().join("db.sqlite")).unwrap();
    assert_eq!(other.network(net).unwrap().unwrap().devices, 1);

    // And so does the store when opened again.
    drop((db, other, store));
    let store = Store::open(&dir.path().join("db.sqlite")).unwrap();
    let db = DiscoveryDb::open(&store.discovery_path().unwrap()).unwrap();
    assert_eq!(db.device::<Dev>(net, "k").unwrap().unwrap().name, "x");
}
