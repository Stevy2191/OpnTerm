// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! The web client's engine: OpnTerm's shared crates (vault, sync, model)
//! wired to what a browser offers. Everything secret stays in this tab:
//! the server only ever gets what the native apps send it.
//!
//! - [`FetchTransport`]: the sync API over the browser's `fetch`, with the
//!   same rules as the apps' transport (API version header, no redirects,
//!   15 s timeout (60 s to start a server session), size cap).
//! - [`account`]: sign-in, sync, lock and unlock.
//! - [`anim`]: the sign-in animations, and which one plays.
//! - [`approvals`]: approvals (#110): which rules hold an action, and
//!   whether a held one may run.
//! - [`join`]: creating an account in this tab (first set-up, invites),
//!   and two-factor set-up.
//! - [`cache`]: the encrypted items, kept between visits.
//! - [`view`]: the decrypted vault as the page shows it.
//! - [`lock`]: when the page locks itself.
//! - [`metrics`]: the Dashboard and host Metrics page, from the server's
//!   monitoring.
//! - [`discovery`]: the Discovery tab, from the server's network
//!   discovery; [`topology`]: its map of the switches.
//! - [`passkey`]: unlocking and signing in with a passkey, in this browser.
//! - [`device_unlock`]: a sign-in passkey (any passkey manager) unlocking
//!   the vault in this browser, with a part the server keeps.
//! - [`look`]: skins and output highlighting.
//! - [`panes`]: where split panes go on the page.
//! - [`keys`]: the extra-keys row under a terminal on a phone.
//! - `browser` (WebAssembly only): IndexedDB, the clipboard and timers.
//! - [`connect`]: what opening a host takes (jump hosts, sign-in, keys).
//! - `dest` (WebAssembly only): saving files to SFTP backup destinations.
//! - [`filetree`]: the Files tab's folder tree and name checks.
//! - `relay` and `session` (WebAssembly only): SSH and Telnet through the
//!   server's relay, with host keys checked in the tab; SFTP for the Files
//!   tab on a connection of its own.
//! - `server` (WebAssembly only): sessions the server runs for hosts that
//!   connect from it, attached to from the tab.
//! - `transfer` (WebAssembly only): uploads from picked or dropped files
//!   and streamed downloads.

pub mod account;
pub mod anim;
pub mod approvals;
pub mod backup;
#[cfg(target_arch = "wasm32")]
pub mod browser;
pub mod cache;
pub mod cmd_history;
pub mod connect;
pub mod credentials_page;
#[cfg(target_arch = "wasm32")]
pub mod dest;
pub mod device_unlock;
pub mod discovery;
pub mod edit;
pub mod editing;
#[cfg(target_arch = "wasm32")]
mod fetch;
pub mod filetree;
#[cfg(test)]
mod hub_move_tests;
pub mod import;
pub mod join;
pub mod keys;
#[cfg(any(test, target_arch = "wasm32"))]
mod lines;
pub mod lock;
pub mod look;
pub mod metrics;
pub mod on_server;
pub mod open_tabs;
pub mod panes;
pub mod passkey;
#[cfg(target_arch = "wasm32")]
pub mod relay;
#[cfg(target_arch = "wasm32")]
pub mod script;

#[cfg(target_arch = "wasm32")]
pub mod server;
#[cfg(target_arch = "wasm32")]
pub mod session;
pub mod settings_page;
pub mod shared;
pub mod topology;
#[cfg(target_arch = "wasm32")]
pub mod transfer;
pub mod view;

#[cfg(target_arch = "wasm32")]
pub use fetch::FetchTransport;

pub use opnterm_core as core;
/// The host editor's sections, rows, "from ..." text, search and summaries,
/// shared with the desktop and phone editors.
pub use opnterm_core::host_editor;
pub use opnterm_highlight::capture;
pub use opnterm_proto as proto;
pub use opnterm_run as run;
pub use opnterm_ssh as ssh;
pub use opnterm_sync as sync;
pub use opnterm_vault as vault;

/// This build's version (the workspace version).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
