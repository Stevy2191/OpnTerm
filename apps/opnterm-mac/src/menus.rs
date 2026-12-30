// SPDX-License-Identifier: GPL-3.0-or-later
//! Application menus and key bindings.
//!
//! macOS uses ⌘ for every app shortcut, so all Ctrl keys reach the terminal.
//! Elsewhere (Linux) Ctrl alone belongs to the terminal as well (Ctrl+C,
//! Ctrl+D, Ctrl+W, …), so app shortcuts use Ctrl+Shift, like GNOME Terminal
//! and Konsole; tab switching also accepts Ctrl+PageUp/PageDown,
//! and Ctrl+Alt+1-9 goes to a tab by its number.

use gpui::{KeyBinding, Menu, MenuItem};
use opnterm_ui::{
    AddWorkspace, BackUpOpnTerm, CloseTab, Copy, ExportWorkspace, Find, FocusDashboardFilter,
    FocusHostSearch, FocusPaneAbove, FocusPaneBelow, FocusPaneLeft, FocusPaneRight, GoToTab,
    ImportHosts, ImportSshConfig, LockVault, NewHostHere, NewLocalTab, NextTab, OpenDashboard,
    OpenDiscovery, OpenDockerTool, OpenFilesHere, OpenNmap, OpenRuns, OpenScripts,
    OpenSerialConsole, OpenServer, OpenServicesTool, OpenSettings, OpenTmuxSessions, Paste,
    PreviousTab, Quit, ReopenTab, RestoreFromBackup, SaveTabAsHost, ScanNetwork, SplitDown,
    SplitRight, SwitchAccount, ToggleFullPane, ToggleSharedKeyboard, ToggleSidebar, ToggleSnippets,
    ZoomIn, ZoomOut, ZoomReset,
};

/// Key context of the terminal view; its bindings only apply there.
const TERMINAL: Option<&str> = Some("Terminal");
/// Anywhere but in a text field, where Ctrl+Shift+arrows select words.
const NOT_TYPING: Option<&str> = Some("!TextField");
/// Key context of the Dashboard tab.
const DASHBOARD: Option<&str> = Some("Dashboard");

pub fn key_bindings() -> Vec<KeyBinding> {
    if cfg!(target_os = "macos") {
        mac_bindings()
    } else {
        other_bindings()
    }
}

/// macOS: ⌘ shortcuts.
fn mac_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-t", NewLocalTab, None),
        KeyBinding::new("cmd-n", NewHostHere, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-shift-t", ReopenTab, None),
        KeyBinding::new("cmd-d", SplitRight, None),
        KeyBinding::new("cmd-shift-d", SplitDown, None),
        // ⇧⌘[ arrives either as shift+"[" or as "{", depending on the layout.
        KeyBinding::new("cmd-{", PreviousTab, None),
        KeyBinding::new("cmd-shift-[", PreviousTab, None),
        KeyBinding::new("cmd-}", NextTab, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-k", FocusHostSearch, None),
        KeyBinding::new("cmd-shift-a", SwitchAccount, None),
        KeyBinding::new("cmd-shift-o", OpenFilesHere, None),
        KeyBinding::new("cmd-alt-s", ToggleSnippets, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-l", LockVault, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-c", Copy, TERMINAL),
        KeyBinding::new("cmd-v", Paste, TERMINAL),
        KeyBinding::new("cmd-f", Find, TERMINAL),
        KeyBinding::new("cmd-=", ZoomIn, TERMINAL),
        KeyBinding::new("cmd-+", ZoomIn, TERMINAL),
        KeyBinding::new("cmd-shift-=", ZoomIn, TERMINAL),
        KeyBinding::new("cmd--", ZoomOut, TERMINAL),
        // ⌘0 is the Dashboard everywhere, terminals included; Actual Size
        // is ⌥⌘0.
        KeyBinding::new("cmd-alt-0", ZoomReset, TERMINAL),
        KeyBinding::new("cmd-0", OpenDashboard, None),
        KeyBinding::new("cmd-shift-n", OpenDiscovery, None),
        KeyBinding::new("cmd-f", FocusDashboardFilter, DASHBOARD),
        KeyBinding::new("cmd-alt-left", FocusPaneLeft, None),
        KeyBinding::new("cmd-alt-right", FocusPaneRight, None),
        KeyBinding::new("cmd-alt-up", FocusPaneAbove, None),
        KeyBinding::new("cmd-alt-down", FocusPaneBelow, None),
        KeyBinding::new("cmd-shift-enter", ToggleFullPane, None),
        KeyBinding::new("cmd-alt-k", ToggleSharedKeyboard, None),
        KeyBinding::new("cmd-1", GoToTab(1), None),
        KeyBinding::new("cmd-2", GoToTab(2), None),
        KeyBinding::new("cmd-3", GoToTab(3), None),
        KeyBinding::new("cmd-4", GoToTab(4), None),
        KeyBinding::new("cmd-5", GoToTab(5), None),
        KeyBinding::new("cmd-6", GoToTab(6), None),
        KeyBinding::new("cmd-7", GoToTab(7), None),
        KeyBinding::new("cmd-8", GoToTab(8), None),
        KeyBinding::new("cmd-9", GoToTab(9), None),
    ]
}

/// Linux and others: Ctrl+Shift shortcuts, leaving Ctrl to the terminal
/// (except Ctrl+V, which pastes, as on the web page).
fn other_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("ctrl-shift-t", NewLocalTab, None),
        KeyBinding::new("ctrl-shift-h", NewHostHere, None),
        KeyBinding::new("ctrl-shift-w", CloseTab, None),
        KeyBinding::new("ctrl-shift-z", ReopenTab, None),
        KeyBinding::new("ctrl-shift-d", SplitRight, None),
        KeyBinding::new("ctrl-shift-e", SplitDown, None),
        KeyBinding::new("ctrl-pageup", PreviousTab, None),
        KeyBinding::new("ctrl-shift-[", PreviousTab, None),
        KeyBinding::new("ctrl-{", PreviousTab, None),
        KeyBinding::new("ctrl-pagedown", NextTab, None),
        KeyBinding::new("ctrl-shift-]", NextTab, None),
        KeyBinding::new("ctrl-}", NextTab, None),
        KeyBinding::new("ctrl-shift-,", OpenSettings, None),
        // Ctrl+Shift+, arrives as Ctrl+< on most layouts.
        KeyBinding::new("ctrl-<", OpenSettings, None),
        KeyBinding::new("ctrl-shift-k", FocusHostSearch, None),
        KeyBinding::new("ctrl-shift-a", SwitchAccount, None),
        KeyBinding::new("ctrl-shift-o", OpenFilesHere, None),
        KeyBinding::new("ctrl-alt-s", ToggleSnippets, None),
        KeyBinding::new("ctrl-shift-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-shift-l", LockVault, None),
        KeyBinding::new("ctrl-shift-q", Quit, None),
        KeyBinding::new("ctrl-shift-c", Copy, TERMINAL),
        KeyBinding::new("ctrl-shift-v", Paste, TERMINAL),
        KeyBinding::new("ctrl-v", Paste, TERMINAL),
        KeyBinding::new("ctrl-shift-f", Find, TERMINAL),
        KeyBinding::new("ctrl-=", ZoomIn, TERMINAL),
        KeyBinding::new("ctrl-+", ZoomIn, TERMINAL),
        KeyBinding::new("ctrl-shift-=", ZoomIn, TERMINAL),
        KeyBinding::new("ctrl--", ZoomOut, TERMINAL),
        KeyBinding::new("ctrl-alt-0", ZoomReset, TERMINAL),
        // Ctrl+Shift+0 arrives as Ctrl+) on most layouts.
        KeyBinding::new("ctrl-shift-0", OpenDashboard, None),
        KeyBinding::new("ctrl-)", OpenDashboard, None),
        KeyBinding::new("ctrl-shift-n", OpenDiscovery, None),
        KeyBinding::new("ctrl-shift-f", FocusDashboardFilter, DASHBOARD),
        KeyBinding::new("ctrl-shift-left", FocusPaneLeft, NOT_TYPING),
        KeyBinding::new("ctrl-shift-right", FocusPaneRight, NOT_TYPING),
        KeyBinding::new("ctrl-shift-up", FocusPaneAbove, NOT_TYPING),
        KeyBinding::new("ctrl-shift-down", FocusPaneBelow, NOT_TYPING),
        KeyBinding::new("ctrl-shift-enter", ToggleFullPane, None),
        KeyBinding::new("ctrl-alt-k", ToggleSharedKeyboard, None),
        KeyBinding::new("ctrl-alt-1", GoToTab(1), None),
        KeyBinding::new("ctrl-alt-2", GoToTab(2), None),
        KeyBinding::new("ctrl-alt-3", GoToTab(3), None),
        KeyBinding::new("ctrl-alt-4", GoToTab(4), None),
        KeyBinding::new("ctrl-alt-5", GoToTab(5), None),
        KeyBinding::new("ctrl-alt-6", GoToTab(6), None),
        KeyBinding::new("ctrl-alt-7", GoToTab(7), None),
        KeyBinding::new("ctrl-alt-8", GoToTab(8), None),
        KeyBinding::new("ctrl-alt-9", GoToTab(9), None),
    ]
}

pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "OpnTerm".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Settings\u{2026}", OpenSettings),
                MenuItem::action("Lock", LockVault),
                MenuItem::separator(),
                MenuItem::action("Quit OpnTerm", Quit),
            ],
        },
        Menu {
            name: "Shell".into(),
            disabled: false,
            items: vec![
                MenuItem::action("New Tab", NewLocalTab),
                MenuItem::action("New Host\u{2026}", NewHostHere),
                MenuItem::action("Close Tab", CloseTab),
                MenuItem::action("Reopen Closed Tab", ReopenTab),
                MenuItem::action("Open Serial Console\u{2026}", OpenSerialConsole),
                MenuItem::action("Save Tab as Host\u{2026}", SaveTabAsHost),
                MenuItem::separator(),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
                MenuItem::action("Shared Keyboard", ToggleSharedKeyboard),
                MenuItem::separator(),
                MenuItem::action("Open Files Here", OpenFilesHere),
                MenuItem::action("tmux Sessions", OpenTmuxSessions),
                MenuItem::action("Services", OpenServicesTool),
                MenuItem::action("Docker", OpenDockerTool),
                MenuItem::separator(),
                MenuItem::action("Add Workspace\u{2026}", AddWorkspace),
                MenuItem::separator(),
                MenuItem::action("Import Hosts\u{2026}", ImportHosts),
                MenuItem::action("Export Workspace\u{2026}", ExportWorkspace),
                MenuItem::action("Scan Network for Hosts\u{2026}", ScanNetwork),
                MenuItem::action("Import SSH Config\u{2026}", ImportSshConfig),
                MenuItem::separator(),
                MenuItem::action("Back Up OpnTerm\u{2026}", BackUpOpnTerm),
                MenuItem::action("Restore from Backup\u{2026}", RestoreFromBackup),
            ],
        },
        Menu {
            name: "Edit".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Copy", Copy),
                MenuItem::action("Paste", Paste),
                MenuItem::separator(),
                MenuItem::action("Find\u{2026}", Find),
            ],
        },
        Menu {
            name: "View".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Dashboard", OpenDashboard),
                MenuItem::action("Discovery", OpenDiscovery),
                MenuItem::action("Nmap", OpenNmap),
                MenuItem::action("Server", OpenServer),
                MenuItem::action("Scripts", OpenScripts),
                MenuItem::action("Runs", OpenRuns),
                MenuItem::separator(),
                MenuItem::action("Bigger", ZoomIn),
                MenuItem::action("Smaller", ZoomOut),
                MenuItem::action("Actual Size", ZoomReset),
                MenuItem::separator(),
                MenuItem::action("Go to\u{2026}", FocusHostSearch),
                MenuItem::action("Commands Panel", ToggleSnippets),
                MenuItem::action("Host List", ToggleSidebar),
            ],
        },
        Menu {
            name: "Window".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Show Previous Tab", PreviousTab),
                MenuItem::action("Show Next Tab", NextTab),
                MenuItem::separator(),
                MenuItem::action("Go to Pane on the Left", FocusPaneLeft),
                MenuItem::action("Go to Pane on the Right", FocusPaneRight),
                MenuItem::action("Go to Pane Above", FocusPaneAbove),
                MenuItem::action("Go to Pane Below", FocusPaneBelow),
                MenuItem::action("Pane Fills Window", ToggleFullPane),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_parse() {
        // KeyBinding::new panics on a malformed keystroke; both tables are
        // built on every platform so the macOS one is checked here too.
        assert_eq!(mac_bindings().len(), 44);
        assert_eq!(other_bindings().len(), 49);
        assert_eq!(app_menus().len(), 5);
    }

    #[test]
    fn plain_ctrl_keys_stay_with_the_terminal() {
        // No app shortcut may take a bare Ctrl+<key>: those are terminal
        // input (Ctrl+C, Ctrl+D, Ctrl+W, …). Ctrl+=/-/0 (zoom) and
        // Ctrl+PageUp/PageDown (tabs) and Ctrl+V (paste) are the deliberate
        // exceptions.
        for b in other_bindings() {
            for k in b.keystrokes() {
                let k = k.inner();
                let m = &k.modifiers;
                if m.control && !m.shift && !m.platform && !m.alt {
                    let key = k.key.as_str();
                    assert!(
                        matches!(
                            key,
                            "=" | "+"
                                | "-"
                                | "0"
                                | "v"
                                | "pageup"
                                | "pagedown"
                                | "{"
                                | "}"
                                | "<"
                                | ")"
                        ),
                        "bare ctrl binding: {key}"
                    );
                }
            }
        }
    }
}
