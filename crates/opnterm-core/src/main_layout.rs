// SPDX-License-Identifier: GPL-3.0-or-later
//! Main-window layout rules shared by the desktop, web and Android clients:
//! chrome sizes, the icon rail, the host drawer and which host buttons apply.

use crate::model::Protocol;

pub const TITLE_BAR: f32 = 40.0;
pub const RAIL: f32 = 52.0;
pub const DRAWER: f32 = 280.0;
pub const TAB_ROW: f32 = 36.0;
pub const STATUS_BAR: f32 = 24.0;
pub const PANE_GAP: f32 = 6.0;
pub const PANE_RADIUS: f32 = 8.0;
pub const PANE_HEADER: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailItem {
    Hosts,
    Dashboard,
    Discovery,
    Credentials,
    Settings,
}

impl RailItem {
    /// Items at the top of the rail; Settings sits at the bottom.
    pub const TOP: [RailItem; 4] = [
        RailItem::Hosts,
        RailItem::Dashboard,
        RailItem::Discovery,
        RailItem::Credentials,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drawer {
    pub open: bool,
}

impl Drawer {
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn on_terminal_focus(&mut self) {
        self.open = false;
    }

    /// Hosts toggles the drawer; any other rail item closes it.
    pub fn on_rail(&mut self, item: RailItem) {
        match item {
            RailItem::Hosts => self.toggle(),
            _ => self.open = false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostAction {
    Terminal,
    Files,
    Tmux,
    Metrics,
    Docker,
    Services,
    Tunnels,
    More,
}

impl HostAction {
    /// The locked icon order.
    pub const ORDER: [HostAction; 8] = [
        HostAction::Terminal,
        HostAction::Files,
        HostAction::Tmux,
        HostAction::Metrics,
        HostAction::Docker,
        HostAction::Services,
        HostAction::Tunnels,
        HostAction::More,
    ];
}

/// The host buttons that work for a protocol, in `HostAction::ORDER`.
pub fn host_actions(protocol: Protocol) -> Vec<HostAction> {
    match protocol {
        Protocol::Ssh => HostAction::ORDER.to_vec(),
        Protocol::Telnet | Protocol::Serial => vec![HostAction::Terminal, HostAction::More],
        // The card itself opens the session.
        Protocol::Rdp | Protocol::Vnc => vec![HostAction::More],
    }
}

pub const MORE_MENU: [&str; 7] = [
    "Edit",
    "Duplicate",
    "Move to workspace",
    "New host",
    "Rename",
    "Delete",
    "Export",
];

pub const LOCAL_LABEL: &str = "local shell · always here";
