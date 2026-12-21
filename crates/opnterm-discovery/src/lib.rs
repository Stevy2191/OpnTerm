// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Network discovery as the app does it, shared by the app, the server
//! (which scans on its own network) and the web page:
//!
//! - [`device_kind`]: the device-type and OS guess from what a scan saw,
//!   with the rules in `data/device-rules.toml`, and the user's own name,
//!   type and notes for a device.
//! - [`discovery`]: a found device, the table's columns, sorting and
//!   filtering, what to scan (addresses and ports), actions and export.
//! - [`page`]: what both pages draw the same: chips, address squares and
//!   the System, Group, uptime and clock texts.
//! - [`ports`]: the list of useful ports, and their plain words.
//! - [`windows`]: Windows build numbers as the names people know.
//! - [`inventory`]: remembered networks and their devices, and which are
//!   new, changed and gone after a scan.
//! - [`scan_import`]: found devices made into saved hosts.
//! - `wire` (feature `proto`): devices as the server's discovery API
//!   sends them.

pub mod device_kind;
pub mod discovery;
pub mod inventory;
pub mod page;
pub mod ports;
pub mod scan_import;
pub mod windows;
#[cfg(feature = "proto")]
pub mod wire;
