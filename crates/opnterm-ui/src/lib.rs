// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! GPUI views for OpnTerm. All state lives in `opnterm-state`; these views
//! only render it and dispatch actions.

pub mod account_dialogs;
pub mod approvals;
pub mod approvals_view;
pub mod backup_dialogs;
pub mod backup_restore;
pub mod chrome;
pub mod cmd_history;
pub mod collector_runner;
pub mod connector;
pub mod credentials;
pub mod dashboard;
pub mod dashboard_cards;
pub mod destinations;
pub mod device_icons;
pub mod dialogs;
pub mod discovery;
pub mod docker_view;
pub mod editor_view;
pub mod files;
pub mod forwards_dialog;
pub mod gauges;
pub mod highlight_editor;
pub mod history_panel;
pub mod host_editor;
pub mod host_shares;
pub mod icons;
pub mod library_view;
pub mod login_unlock;
pub mod look_sync;
pub mod members;
pub mod metrics_page;
pub mod modal;
pub mod move_dialog;
pub mod network_dialogs;
pub mod networks;
pub mod nmap_view;
pub mod offload;
pub mod palette;
pub mod panes;
pub mod profiles;
pub mod rail;
pub mod recover_dialog;
pub mod run_books;
pub mod run_dialog;
pub mod runs;
pub mod runs_view;
pub mod save_config;
pub mod scan;
pub mod schedules_dialog;
pub mod scripts_view;
pub mod serial;
pub mod server_close;
pub mod server_dialogs;
pub mod server_notices;
pub mod server_sessions;
pub mod server_tunnels;
pub mod services_view;
pub mod settings;
pub mod sidebar;
pub mod snippet_dialogs;
pub mod snippets_panel;
pub mod ssh_config_dialog;
pub mod status_bar;
pub mod sync_runner;
pub mod tabs;
pub mod terminal_element;
pub mod terminal_view;
pub mod text_field;
pub mod theme;
pub mod tips;
pub mod titlebar;
pub mod tmux_view;
pub mod tool_strip;
pub mod transfer;
pub mod tunnels_dialog;
pub mod typed_key;
pub mod unlock_anim;
pub mod vault_dialogs;
pub mod widgets;
pub mod workspace_settings;

pub use backup_restore::{
    BackupDialog, RestoreDialog, export_workspace_dialog, open_backup, open_restore,
    restore_in_progress,
};
pub use connector::{Connector, ConnectorHandle, ExecDone, ExecResult, TestDone};
pub use credentials::{CredentialDialog, CredentialsDialog, CredentialsView, InstallDialog};
pub use dashboard::{DashboardEvent, DashboardView};
pub use dialogs::{
    Choice, ChoiceDialog, ConfirmDialog, Dismissed, HostKeyChangedDialog, NameDialog, PromptDialog,
    PromptRequest,
};
pub use discovery::DiscoveryView;
pub use editor_view::{EditorEvent, EditorView};
pub use files::{
    FilesEvent, FilesView, FsDone, FsProgress, OpenedFile, RemoteFs, SavedFile, TransferJob,
};
pub use forwards_dialog::ForwardsDialog;
pub use host_editor::HostEditor;
pub use members::InvitationDialog;
pub use metrics_page::MetricsView;
pub use modal::{ModalLayer, ModalsClosed};
pub use nmap_view::{NmapEvent, NmapView};
pub use offload::{AsyncRuntime, Offload, Spawner, offload, spawn_async};
pub use palette::{Palette, PalettePick, PaletteTarget};
pub use panes::{KeyboardAt, PaneContent, PaneView, moves_to_page};
pub use profiles::Profiles;
pub use rail::{Rail, RailEvent};
pub use scan::{NetworkScanner, ScanEvents, ScanHandle, ScannerHandle};
pub use server_dialogs::{AddWorkspaceDialog, HandOverDialog, WentBackDialog};
pub use server_sessions::{ServerSessions, resume_sessions};
pub use settings::{
    AppSettings, GoingBack, PendingUpdate, SettingsView, UpdateCheck, UpdateOffer, UserSkins,
    apply_appearance, load_user_fonts, open_link,
};
pub use sidebar::{SidebarEvent, SidebarView, TunnelMark};
pub use snippets_panel::{CommandsShown, SnippetsEvent, SnippetsPanel};
pub use ssh_config_dialog::SshConfigDialog;
pub use status_bar::{skinned_status_bar, status_bar};
pub use tabs::{ClosedTabs, EDITOR_TITLE_GAP, TabStrip, close_tab_menus, toggle_shared};
pub use terminal_view::{RemoteExec, TabBehaviour, TerminalEvent, TerminalView, Throughput};
pub use text_field::{TextField, TextFieldEvent};
pub use theme::Theme;
pub use titlebar::TitleBar;
pub use tmux_view::{RemoteTmux, RunDone, TmuxEvent, TmuxView};
pub use transfer::{ExportDialog, ImportDialog};
pub use tunnels_dialog::{TunnelsDialog, TunnelsEvent};
pub use unlock_anim::{UnlockOverlay, UnlockOverlayDone};
pub use vault_dialogs::{
    ChangePasswordDialog, ConnectInstead, LOGIN_UNLOCK_HELP, LoginUnlockChanged, LoginUnlockDialog,
    RestoreInstead, SetupDialog, UnlockDialog,
};

/// Show the tab with this number (from 1) of the focused pane's row.
#[derive(Clone, Copy, Debug, PartialEq, gpui::Action)]
#[action(namespace = opnterm, no_json)]
pub struct GoToTab(pub usize);

/// Something done to one tab, from its right-click menu.
#[derive(Clone, Copy, Debug, PartialEq, gpui::Action)]
#[action(namespace = opnterm, no_json)]
pub struct OnTab(pub opnterm_state::TabId, pub TabAct);

/// What [`OnTab`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabAct {
    /// Asks for a name.
    Rename,
    /// Opens the same host (or a local shell) again.
    Duplicate,
    /// Ends its session and connects again in the same tab.
    Reconnect,
}

/// The tab row's +: a picker for what to open, under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, gpui::Action)]
#[action(namespace = opnterm, no_json)]
pub struct PickNewTab(pub f32, pub f32);

gpui::actions!(
    opnterm,
    [
        /// Go to the pane on the left of the focused one.
        FocusPaneLeft,
        /// Go to the pane on the right of the focused one.
        FocusPaneRight,
        /// Go to the pane above the focused one.
        FocusPaneAbove,
        /// Go to the pane below the focused one.
        FocusPaneBelow,
        /// Make the focused pane fill the window, or put the split back.
        ToggleFullPane,
        /// Turn the shared keyboard on or off.
        ToggleSharedKeyboard,
        /// Open a local terminal tab in the focused pane.
        NewLocalTab,
        /// Close the active tab of the focused pane.
        CloseTab,
        /// Open the terminal closed last again.
        ReopenTab,
        /// Split the focused pane; the new pane goes to the right.
        SplitRight,
        /// Split the focused pane; the new pane goes below.
        SplitDown,
        /// Activate the previous tab of the focused pane.
        PreviousTab,
        /// Activate the next tab of the focused pane.
        NextTab,
        /// Open Settings.
        OpenSettings,
        /// Ask GitHub for the latest release now (Settings > Check now).
        CheckForUpdates,
        /// Download and install the release a check found ("Update now").
        InstallUpdate,
        UndoUpdate,
        /// Focus the sidebar's host search field.
        FocusHostSearch,
        /// Quit OpnTerm.
        Quit,
        /// Open a tab attached to the session on the server that
        /// [`server_sessions::AttachRequest`] holds.
        AttachServerSession,
        /// Close the tab [`server_close::CloseChoice`] holds, ending its
        /// session on the server or keeping it (a tab's menu).
        CloseTabChoosing,
        /// Lock every vault now.
        LockVault,
        /// Import hosts from an `.opnterm` file.
        ImportHosts,
        /// Export the current workspace (all of it) to an `.opnterm` file.
        ExportWorkspace,
        /// Back up everything (Local workspaces, settings, profiles, skins)
        /// to one encrypted `.opnbackup` file.
        BackUpOpnTerm,
        /// Restore an `.opnbackup` file.
        RestoreFromBackup,
        /// Find devices on a network (opens the Discovery tab, adding to
        /// the sidebar's current folder).
        ScanNetwork,
        /// Add a workspace: local, or a server account.
        AddWorkspace,
        /// Open the workspace picker (the title bar's, to show one workspace).
        SwitchAccount,
        /// Add hosts from `~/.ssh/config`.
        ImportSshConfig,
        /// Open the Files tab at the folder the active SSH tab's shell is in.
        OpenFilesHere,
        /// Show or hide the Commands panel (snippets, scripts, history).
        ToggleSnippets,
        /// Open or close the host drawer.
        ToggleSidebar,
        /// Open Settings at Workspaces (the workspace switcher's
        /// "Manage...").
        ManageWorkspaces,
        /// Open the tmux session browser for the active SSH tab's host.
        OpenTmuxSessions,
        /// Open the Services tool (#107) for the active SSH tab's host.
        OpenServicesTool,
        /// Open the Docker tool (#106) for the active SSH tab's host.
        OpenDockerTool,
        /// List the active tab's port forwards and their state.
        ShowForwards,
        /// List the tunnels (forwards running without a tab).
        ShowTunnels,
        /// Open Settings at Networks (the status bar's network item).
        ShowNetworks,
        /// Copy the terminal selection.
        Copy,
        /// Paste into the terminal (asks first when it spans several lines).
        Paste,
        /// Open the terminal's search bar.
        Find,
        /// Make the terminal font bigger.
        ZoomIn,
        /// Make the terminal font smaller.
        ZoomOut,
        /// Reset the terminal font size.
        ZoomReset,
        /// Show the Dashboard tab (opens it if closed).
        OpenDashboard,
        /// Show the Discovery tab (opens it if closed).
        OpenDiscovery,
        /// Show the Nmap tab (opens it if closed).
        OpenNmap,
        /// Pick a serial port and open a console on it.
        OpenSerialConsole,
        /// Show the Scripts tab (opens it if closed): the script library
        /// (#18).
        OpenScripts,
        /// Show the Runs tab (opens it if closed): the scripts run from
        /// this computer and their output (#19).
        OpenRuns,
        /// Save the active quick-connect tab's host in its workspace.
        SaveTabAsHost,
        /// Show the Server tab (opens it if closed): sessions, tunnels
        /// and scheduled snippets on the OpnTerm servers (#86).
        OpenServer,
        /// Focus the Dashboard's host filter.
        FocusDashboardFilter,
        /// New host in the selected workspace (the empty Dashboard's button).
        NewHostHere,
        /// Import SSH config into the selected workspace.
        ImportSshConfigHere,
    ]
);
