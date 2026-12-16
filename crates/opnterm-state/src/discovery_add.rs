// SPDX-License-Identifier: GPL-3.0-or-later
//! Discovery's "Add N hosts": the ticked devices become hosts in one
//! folder, each once. Devices that are already saved (same address) are
//! skipped, and a device listed twice counts once. The new hosts are
//! ordinary host records, so they sync like any other.

use std::collections::HashSet;

use opnterm_core::ids::{FolderId, HostId, WorkspaceId};

use crate::appdata::{AppData, DataError};
use crate::scan_import::{FoundDevice, hosts_from_rows, scan_rows};

/// What "Add N hosts" did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddedHosts {
    /// The hosts that were created, in order.
    pub added: Vec<HostId>,
    /// Devices left out because a host with their address is saved already.
    pub skipped: usize,
}

/// Adds `devices` to `folder` of `ws` (the workspace's top level when
/// `None`), after the hosts already there.
pub fn add_found_hosts(
    data: &mut AppData,
    ws: WorkspaceId,
    folder: Option<FolderId>,
    devices: &[FoundDevice],
) -> Result<AddedHosts, DataError> {
    let snap = data.snapshot(ws).cloned().ok_or(DataError::Locked)?;
    if let Some(f) = folder
        && !snap.folders.iter().any(|x| x.id == f)
    {
        return Err(DataError::Invalid("That folder no longer exists.".into()));
    }
    let mut seen = HashSet::new();
    let unique: Vec<FoundDevice> = devices
        .iter()
        .filter(|d| seen.insert(d.addr))
        .cloned()
        .collect();
    // `scan_rows` unticks the devices a saved host already covers.
    let rows = scan_rows(unique, &snap);
    let skipped = rows.iter().filter(|r| r.existing.is_some()).count();
    let hosts = hosts_from_rows(&rows, ws, folder, &snap);
    if !hosts.is_empty() {
        data.save_hosts(ws, &hosts)?;
    }
    Ok(AddedHosts {
        added: hosts.iter().map(|h| h.id).collect(),
        skipped,
    })
}
