// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
pub mod accounts;
pub mod algorithms;
pub mod backup;
pub mod export;
pub mod files;
pub mod forward;
pub mod ids;
pub mod inherit;
pub mod json;
pub mod jump;
pub mod metrics_history;
pub mod metrics_store;
pub mod model;
pub mod order;
pub mod proxy;
pub mod repo;
pub mod secret;
pub mod server_session;
pub mod session;
pub mod store;
pub mod sync_store;
pub mod words;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
