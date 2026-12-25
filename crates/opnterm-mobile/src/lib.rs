// SPDX-License-Identifier: GPL-3.0-or-later
//! The Rust core of OpnTerm for Android, exposed to Kotlin through UniFFI.
//!
//! The API is deliberately narrow and coarse: the store and vault, hosts,
//! linked servers and their sync, and terminal sessions. Kotlin draws the screen snapshot that [`Session`]
//! hands out and sends keys back; the terminal emulator, SSH, Telnet and the
//! vault all stay in Rust, exactly as on the desktop.

mod approvals;
mod core;
mod credentials;
mod dashboard;
mod destinations;
mod docker;
mod editing;
mod error;
mod files;
mod host_sections;
mod host_shares;
mod hosts_about;
mod key_row;
mod keys;
mod look;
mod main_layout;
mod members;
mod metrics;
mod networks;
mod notices;
mod quick;
mod run_book;
mod runs;
mod scheduled_jobs;
mod screen;
mod scripts;
mod server;
mod server_page;
mod server_sessions;
mod services;
mod session;
mod settings;
mod snippets;
mod tunnels;
mod update;
mod workspace_pick;

pub use crate::core::{Core, DetachedSession, HostInfo, HostInput};
pub use dashboard::{PhoneAttention, PhoneCard, PhoneDashboard, dashboard_from};
pub use destinations::{DestinationInfo, DestinationInput, SmbUrl, destination_preview, smb_url};
pub use docker::{
    ContainerInfo, DockerAction, DockerActionChoice, DockerFilter, DockerGroup, DockerInspect,
    DockerListing, DockerLogLine, DockerProject, DockerProjectAction, DockerProjectChoice,
    DockerQuestion, DockerResource, DockerResourceKind, DockerResources, DockerRow, docker_actions,
    docker_grouped, docker_logs_add, docker_logs_file_name, docker_logs_shown,
    docker_project_actions, docker_prune_question,
};
pub use error::MobileError;
pub use files::{FileItem, Files, TransferListener, parent_path, remote_file_name};
pub use host_sections::{ForwardInfo, HostSectionsInput};
pub use hosts_about::{FeatureSetting, HostAboutInput};
pub use key_row::{
    KeyAction, KeyDef, KeyPage, KeyRowsPage, key_catalog, key_page_keys, key_page_next,
    key_page_title, key_pages, key_rows_json,
};
pub use keys::{
    GeneratedKey, InstallOutcome, KeyKind, NewSshKey, check_ssh_key, generate_key,
    generate_ssh_key, install_command, install_result, ssh_fingerprint,
};
pub use main_layout::{
    HostAction, WorkspaceMenuEntry, WorkspaceMenuKind, fit_actions, host_actions, host_more_menu,
    workspace_menu,
};
pub use networks::{
    AddedNetwork, ConfPreview, DeviceSheet, NetworkChoice, NetworkFormInput, NetworkHost,
    NetworkInfo, NetworkPick, NetworkTone, QrCode, TestStepInfo, UseChoice, network_use_choices,
    preview_network_conf,
};
pub use runs::{RunDetail, RunHost, RunInput, RunSummary, RunTargetChoice};
pub use scheduled_jobs::{
    JobInfo, JobInput, JobInputDefaults, JobsFilter, JobsKind, JobsListing, job_cron_preview,
    job_delete_confirm, job_input_defaults, job_new_id, job_schedule_words, job_when_text,
    jobs_failed_names, jobs_failed_probe_command, jobs_shown,
};
pub use screen::{Run, Screen, ScreenRow};
pub use server::{LinkCheck, LinkStep, PairInfo, ServerInfo, WorkspaceInfo, read_pair_code};
pub use server_sessions::{ServerSessionRow, ServerSessionsInfo};
pub use services::{
    ServiceActionChoice, ServiceActionKind, ServiceDetailRow, ServiceInfo, ServiceLogs,
    ServicesFilter, ServicesListing, service_actions, service_log_search, services_shown,
};
pub use session::{
    KeyCode, PastedImage, Prompt, PromptField, ServerCloseAction, ServerCloseTexts, Session,
    SessionListener, TmuxInfo, TmuxListing, server_close_action, server_close_choices,
    server_close_texts,
};
pub use settings::{
    AboutInfo, AboutLink, SettingsGroupInfo, SettingsPageInfo, SettingsSearchHit, about_info,
    about_issue_url, about_platform_label, host_defaults_intro, settings_about_page,
    settings_groups, settings_no_match, settings_search, settings_search_placeholder,
};
pub use snippets::{SnippetInfo, SnippetInput};
pub use update::{AndroidUpdate, android_update, verify_apk};

uniffi::setup_scaffolding!();

/// The OpnTerm version this library was built from.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
