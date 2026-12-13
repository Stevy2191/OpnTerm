// SPDX-License-Identifier: GPL-3.0-or-later
//! Main-window layout rules shared by the desktop, web and Android clients:
//! chrome sizes, the icon rail, the host drawer and which host buttons apply.

use crate::about::{Feature, Features, HostHas};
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

/// What a host has, for the buttons its card shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardHas {
    /// It has port forwards.
    pub forwards: bool,
    /// Its tunnel runs (Tunnels then shows, to stop it).
    pub tunnel_running: bool,
    /// Its metrics are collected.
    pub metrics: bool,
}

/// The buttons a host's card shows (the HostButtons board): those of its
/// protocol ([`host_actions`]) that its Features switches show. Terminal
/// and More always; Files and tmux unless switched off; Metrics when
/// collected and not switched off; Docker and Services when switched on;
/// Tunnels when it has forwards (unless switched off) or one runs.
pub fn card_actions(protocol: Protocol, features: &Features, has: CardHas) -> Vec<HostAction> {
    let host = HostHas {
        protocol,
        // tmux sessions can be browsed on any SSH host.
        tmux: true,
        forwards: has.forwards,
    };
    let shows = |f: Feature| features.shows(f, host);
    host_actions(protocol)
        .into_iter()
        .filter(|a| match a {
            HostAction::Terminal | HostAction::More => true,
            HostAction::Files => shows(Feature::Files),
            HostAction::Tmux => shows(Feature::Tmux),
            HostAction::Metrics => has.metrics && shows(Feature::Metrics),
            HostAction::Docker => shows(Feature::Docker),
            HostAction::Services => shows(Feature::Services),
            HostAction::Tunnels => has.tunnel_running || shows(Feature::Tunnels),
        })
        .collect()
}

/// The buttons that fit in `room` slots: Terminal and More always stay
/// (even with less room), the others are dropped from the end of the
/// middle.
pub fn fit_actions(actions: Vec<HostAction>, room: usize) -> Vec<HostAction> {
    if actions.len() <= room {
        return actions;
    }
    let kept = |a: &HostAction| matches!(a, HostAction::Terminal | HostAction::More);
    let mut middle = room.saturating_sub(actions.iter().filter(|a| kept(a)).count());
    actions
        .into_iter()
        .filter(|a| {
            if kept(a) {
                return true;
            }
            if middle > 0 {
                middle -= 1;
                return true;
            }
            false
        })
        .collect()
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
