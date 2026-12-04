// SPDX-License-Identifier: GPL-3.0-or-later
//! Remembered networks and their devices: the logic is shared
//! (`opnterm_discovery::inventory`); this saves it in the app's store.

use std::net::Ipv4Addr;

use opnterm_core::discovery_store::{DiscoveryDb, NetworkRow};
use opnterm_core::store::StoreError;

use opnterm_discovery::discovery::DiscoveredDevice;
pub use opnterm_discovery::inventory::*;

// --- Saving a scan --------------------------------------------------------

/// A scan saved to its network's inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remembered {
    /// The network, as stored after the scan.
    pub network: NetworkRow,
    pub inventory: Inventory,
    pub report: ScanReport,
}

/// Saves a finished scan of the network `seen` (blocking: run it off the
/// UI thread): the network is recognised or remembered as new, its
/// devices compared with `devices` ([`Inventory::apply_scan`]) and stored
/// in one transaction. `None` when the network cannot be told apart from
/// another ([`NetworkMatch::Unsure`]): nothing is saved.
pub fn remember_scan(
    db: &DiscoveryDb,
    seen: &SeenNetwork,
    devices: &[DiscoveredDevice],
    scanned: impl Fn(Ipv4Addr) -> bool,
    probed: &[u16],
    now: i64,
) -> Result<Option<Remembered>, StoreError> {
    let gateway_mac = seen.gateway_mac.map(str::to_ascii_lowercase);
    let id = match match_network(&db.networks()?, seen) {
        NetworkMatch::Known(id) => id,
        NetworkMatch::New => db.add_network(seen.subnet, gateway_mac.as_deref(), seen.wifi, now)?,
        NetworkMatch::Unsure => return Ok(None),
    };
    let mut inventory = Inventory::from_rows(db.devices(id)?);
    let report = inventory.apply_scan(devices, scanned, probed, now);
    let rows: Vec<(String, &RememberedDevice)> = report
        .write
        .iter()
        .filter_map(|k| inventory.get(k).map(|d| (k.clone(), d)))
        .collect();
    db.save_scan(
        id,
        gateway_mac.as_deref(),
        seen.wifi,
        now,
        &rows,
        &report.removed,
    )?;
    let network = db
        .network(id)?
        .ok_or_else(|| StoreError::Corrupt("the network was cleared during the scan".into()))?;
    Ok(Some(Remembered {
        network,
        inventory,
        report,
    }))
}

/// Saves device records (after the user edited a device), blocking.
pub fn save_devices(
    db: &DiscoveryDb,
    network: i64,
    rows: &[(String, RememberedDevice)],
) -> Result<(), StoreError> {
    for (k, d) in rows {
        db.save_device(network, k, d)?;
    }
    Ok(())
}
