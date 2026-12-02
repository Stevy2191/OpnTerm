// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
pub mod account;
pub mod app_backup;
pub mod appdata;
pub mod approvals;
pub mod backup;
pub mod collector;
pub mod copied_note;
pub use opnterm_core::credentials;
pub mod dashboard;
pub mod files;
pub mod folder_settings;
pub mod fonts;
pub use opnterm_core::forms;
pub mod forwards;
pub mod host_draft;
pub mod library;
pub mod line_edit;
pub mod paths;
pub mod prefs;
pub mod profile_edit;
pub mod profiles;
pub mod prompts;
pub mod reconnect;
pub mod scan_import;
pub mod scrollbar;
pub mod server_flow;
pub mod settings;
pub mod sidebar;
pub mod snippets {
    //! Moved to `opnterm-core` (the web client shares it).
    pub use opnterm_core::snippets::*;
}
pub mod ssh_config;
pub mod ssh_config_import;
pub mod status;
pub mod sync_driver;
pub mod tabs {
    //! Moved to `opnterm-core` (the web client shares it).
    pub use opnterm_core::tabs::*;
}
pub mod throughput;
pub use opnterm_core::tmux;
pub mod transfer;
pub mod tunnels;
pub mod unlock;
pub mod update;
pub mod vault_flow;
pub mod workspace_names;
pub use account::*;
pub use app_backup::*;
pub use appdata::*;
pub use backup::*;
pub use collector::{Collector, Job, Limits, Polled};
pub use credentials::*;
pub use dashboard::{DashboardPrefs, StartScreen};
pub use files::*;
pub use folder_settings::*;
pub use fonts::*;
pub use forms::*;
pub use forwards::*;
pub use host_draft::*;
pub use library::*;
pub use line_edit::*;
pub use paths::*;
pub use prefs::*;
pub use profile_edit::*;
pub use profiles::*;
pub use prompts::*;
pub use reconnect::*;
pub use scan_import::*;
pub use server_flow::*;
pub use settings::*;
pub use sidebar::*;
pub use snippets::*;
pub use ssh_config::*;
pub use ssh_config_import::*;
pub use status::*;
pub use sync_driver::*;
pub use tabs::*;
pub use throughput::*;
pub use tmux::*;
pub use transfer::*;
pub use tunnels::*;
pub use unlock::*;
pub use update::*;
pub use vault_flow::*;
pub use workspace_names::*;
