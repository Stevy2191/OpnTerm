// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
#[cfg(feature = "sqlite")]
pub mod accounts;
pub mod algorithms;
#[cfg(feature = "sqlite")]
pub mod backup;
pub mod credentials;
#[cfg(feature = "sqlite")]
pub mod export;
pub mod files;
pub mod forms;
pub mod forward;
pub mod history_point;
pub mod ids;
pub mod inherit;
pub mod json;
pub mod jump;
#[cfg(feature = "sqlite")]
pub mod metrics_history;
#[cfg(feature = "sqlite")]
pub mod metrics_store;
pub mod model;
pub mod order;
pub mod proxy;
pub mod repo;
pub mod secret;
pub mod server_session;
pub mod session;
pub mod snippets;
pub mod store;
pub mod sync_store;
pub mod tabs;
pub mod tmux;
pub mod words;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
