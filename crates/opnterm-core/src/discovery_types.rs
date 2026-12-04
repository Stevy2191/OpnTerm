// SPDX-License-Identifier: GPL-3.0-or-later
//! Discovery types shared by the app's store (`discovery_store`) and the
//! inventory logic (`opnterm-discovery`), which also runs on the server and
//! in the browser, where there is no SQLite.

/// A remembered network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkRow {
    pub id: i64,
    /// Its subnet: `192.168.1.0/24`.
    pub subnet: String,
    /// The MAC address of its gateway (lower case), when known.
    pub gateway_mac: Option<String>,
    /// The Wi-Fi network's name, when known.
    pub wifi: Option<String>,
    /// The user's name for it.
    pub name: Option<String>,
    /// Milliseconds since the epoch.
    pub first_seen: i64,
    pub last_seen: i64,
    /// How many devices are remembered on it.
    pub devices: usize,
}
