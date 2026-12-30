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
/// The smallest a pane can be made, and be split into.
pub const PANE_MIN_W: f32 = 220.0;
pub const PANE_MIN_H: f32 = 110.0;
pub const PANE_RADIUS: f32 = 8.0;
pub const PANE_HEADER: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailItem {
    Hosts,
    Dashboard,
    Discovery,
    /// The Nmap page (desktop only).
    Nmap,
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

    /// [`Self::TOP`] on the desktop, which also has the Nmap page.
    pub const DESKTOP_TOP: [RailItem; 5] = [
        RailItem::Hosts,
        RailItem::Dashboard,
        RailItem::Discovery,
        RailItem::Nmap,
        RailItem::Credentials,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drawer {
    pub open: bool,
    /// Kept open beside the tabs and panes: only its button, the rail's
    /// Hosts and the shortcut close it. Otherwise it lies over them and
    /// closes by itself.
    pub pinned: bool,
}

impl Drawer {
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    /// The pin button: keeps the drawer open, or lets it close by itself
    /// again. It stays open for now either way.
    pub fn toggle_pin(&mut self) {
        self.pinned = !self.pinned;
        self.open = true;
    }

    pub fn on_terminal_focus(&mut self) {
        self.open &= self.pinned;
    }

    /// A page opens (a shortcut, a menu, the rail): the drawer would cover
    /// it, unless it is pinned. Returns whether that closed it.
    pub fn on_page(&mut self) -> bool {
        let was = self.open;
        self.open &= self.pinned;
        was && !self.open
    }

    /// Escape: `busy` when something in the drawer took it (a menu, a
    /// selection, a search), else it closes the drawer (not a pinned one).
    /// Returns whether the key was the drawer's.
    pub fn on_escape(&mut self, busy: bool) -> bool {
        let was = self.open;
        if !busy {
            self.open &= self.pinned;
        }
        was
    }

    /// Hosts toggles the drawer; any other rail item closes it, unless it
    /// is pinned.
    pub fn on_rail(&mut self, item: RailItem) {
        match item {
            RailItem::Hosts => self.toggle(),
            _ => self.open &= self.pinned,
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

/// What a host's menu has after opening it. Delete is last, on its own.
pub const MORE_MENU: [&str; 7] = [
    "Edit",
    "Rename",
    "Duplicate",
    "Move to workspace",
    "Export",
    "New host",
    "Delete",
];

pub const LOCAL_LABEL: &str = "local shell · always here";

/// A tool of a host's tab: the strip under the host header (Terminal,
/// Files, Services, Docker, tmux, Tunnels, Metrics). Switching happens in
/// place, not by opening a tab per tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Terminal,
    Files,
    Services,
    Docker,
    Tmux,
    Tunnels,
    Metrics,
}

impl ToolKind {
    /// The strip's order.
    pub const ORDER: [ToolKind; 7] = [
        ToolKind::Terminal,
        ToolKind::Files,
        ToolKind::Services,
        ToolKind::Docker,
        ToolKind::Tmux,
        ToolKind::Tunnels,
        ToolKind::Metrics,
    ];

    /// The strip's label: "Terminal", "Files", "Services", "Docker",
    /// "tmux", "Tunnels", "Metrics".
    pub fn label(self) -> &'static str {
        match self {
            ToolKind::Terminal => "Terminal",
            ToolKind::Files => "Files",
            ToolKind::Services => "Services",
            ToolKind::Docker => "Docker",
            ToolKind::Tmux => "tmux",
            ToolKind::Tunnels => "Tunnels",
            ToolKind::Metrics => "Metrics",
        }
    }

    /// The host button that opens this tool.
    pub fn action(self) -> HostAction {
        match self {
            ToolKind::Terminal => HostAction::Terminal,
            ToolKind::Files => HostAction::Files,
            ToolKind::Services => HostAction::Services,
            ToolKind::Docker => HostAction::Docker,
            ToolKind::Tmux => HostAction::Tmux,
            ToolKind::Tunnels => HostAction::Tunnels,
            ToolKind::Metrics => HostAction::Metrics,
        }
    }

    /// The tool a host button opens (`More` is a menu, not a tool).
    pub fn of_action(a: HostAction) -> Option<ToolKind> {
        match a {
            HostAction::Terminal => Some(ToolKind::Terminal),
            HostAction::Files => Some(ToolKind::Files),
            HostAction::Services => Some(ToolKind::Services),
            HostAction::Docker => Some(ToolKind::Docker),
            HostAction::Tmux => Some(ToolKind::Tmux),
            HostAction::Tunnels => Some(ToolKind::Tunnels),
            HostAction::Metrics => Some(ToolKind::Metrics),
            HostAction::More => None,
        }
    }
}

/// The tools a host's tab strip shows, in the strip's order: the host
/// buttons that apply to it ([`card_actions`]: its protocol, and the
/// Features it has switched on), without More. Telnet and serial hosts
/// have only the terminal; RDP and VNC hosts open their own window, so
/// the strip is empty.
pub fn tools_for(protocol: Protocol, features: &Features, has: CardHas) -> Vec<ToolKind> {
    let actions = card_actions(protocol, features, has);
    ToolKind::ORDER
        .into_iter()
        .filter(|t| actions.contains(&t.action()))
        .collect()
}
