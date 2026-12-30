// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
pub mod about;
pub mod about_app;
#[cfg(feature = "sqlite")]
pub mod accounts;
pub mod algorithms;
pub mod approvals;
pub mod archive;
pub mod backup;
pub mod backup_flow;
pub mod bulk_edit;
pub mod cmd_history;
pub mod code_lang;
pub mod code_text;
pub mod commands_panel;
pub mod config_targets;
pub mod credentials;
pub mod destinations;
#[cfg(feature = "sqlite")]
pub mod discovery_store;
pub mod discovery_types;
pub mod docker;
pub mod export;
pub mod export_flow;
pub mod files;
pub mod folds;
pub mod forms;
pub mod forward;
pub mod history_point;
pub mod host_editor;
pub mod hub_target;
pub mod ids;
pub mod import_apps;
pub mod inherit;
pub mod json;
pub mod jump;
pub mod key_pages;
pub mod look;
pub mod main_layout;
#[cfg(feature = "sqlite")]
pub mod metrics_history;
#[cfg(feature = "sqlite")]
pub mod metrics_store;
pub mod model;
pub mod moving;
pub mod network;
pub mod nmap;
pub mod order;
pub mod output_name;
pub mod pair;
pub mod palette;
pub mod paste;
pub mod proxy;
pub mod quick;
pub mod reconnect;
pub mod repo;
pub mod root_file;
pub mod run_book;
pub mod run_history;
pub mod same_machine;
pub mod save_login;
pub mod scheduled_jobs;
pub mod scripts;
pub mod secret;
pub mod serial;
pub mod server_session;
pub mod server_work;
pub mod services;
pub mod session;
pub mod settings_nav;
pub mod shared_store;
pub mod snippets;
pub mod ssh_config;
pub mod ssh_config_import;
pub mod store;
pub mod sudo;
pub mod sync_store;
pub mod tabs;
pub mod terminal_behaviour;
pub mod tmux;
pub mod wake;
pub mod words;
pub mod workspace_key;
pub mod workspace_names;
pub mod zip_stream;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The user's home folder as the environment gives it: `HOME`, else (on
/// Windows, which does not set `HOME`) `USERPROFILE`.
pub fn home_os() -> Option<std::ffi::OsString> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
}
