// SPDX-License-Identifier: GPL-3.0-or-later
//! The monochrome icons of the main window: the host buttons
//! (`assets/icons/host`), the icon rail (`assets/icons/rail`), the layout
//! picker (`assets/icons/layout`), the shared keyboard and the connect
//! box's magnifier. They are drawn in the colour given, normally
//! the skin's text colour.

use gpui::{Hsla, Styled, Svg, px, svg};
use opnterm_core::main_layout::{HostAction, RailItem};
use opnterm_core::tabs::LayoutPreset;

/// The SVG of a host button.
pub fn host_action(a: HostAction) -> &'static [u8] {
    match a {
        HostAction::Terminal => include_bytes!("../assets/icons/host/terminal.svg"),
        HostAction::Files => include_bytes!("../assets/icons/host/files.svg"),
        HostAction::Tmux => include_bytes!("../assets/icons/host/tmux.svg"),
        HostAction::Metrics => include_bytes!("../assets/icons/host/metrics.svg"),
        HostAction::Docker => include_bytes!("../assets/icons/host/docker.svg"),
        HostAction::Services => include_bytes!("../assets/icons/host/services.svg"),
        HostAction::Tunnels => include_bytes!("../assets/icons/host/tunnels.svg"),
        HostAction::More => include_bytes!("../assets/icons/host/more.svg"),
    }
}

/// The SVG of a rail item.
pub fn rail_item(item: RailItem) -> &'static [u8] {
    match item {
        RailItem::Hosts => include_bytes!("../assets/icons/rail/hosts.svg"),
        RailItem::Dashboard => include_bytes!("../assets/icons/rail/dashboard.svg"),
        RailItem::Discovery => include_bytes!("../assets/icons/rail/discovery.svg"),
        RailItem::Nmap => include_bytes!("../assets/icons/rail/nmap.svg"),
        RailItem::Credentials => include_bytes!("../assets/icons/rail/credentials.svg"),
        RailItem::Settings => include_bytes!("../assets/icons/rail/settings.svg"),
    }
}

/// The SVG of a layout picker button.
pub fn layout_preset(p: LayoutPreset) -> &'static [u8] {
    match p {
        LayoutPreset::SideBySide => include_bytes!("../assets/icons/layout/side-by-side.svg"),
        LayoutPreset::Stacked => include_bytes!("../assets/icons/layout/stacked.svg"),
        LayoutPreset::Grid => include_bytes!("../assets/icons/layout/grid.svg"),
        LayoutPreset::OneBigRest => include_bytes!("../assets/icons/layout/one-big.svg"),
    }
}

/// The kind icons of the Credentials page's rows: key, password, agent.
pub fn credential_kind(k: &opnterm_core::model::CredentialKind) -> &'static [u8] {
    use opnterm_core::model::CredentialKind as K;
    match k {
        K::VaultKey { .. } => rail_item(RailItem::Credentials),
        K::Agent { .. } => include_bytes!("../assets/icons/credentials/agent.svg"),
        K::VaultPassword { .. } | K::AskEveryTime => {
            include_bytes!("../assets/icons/credentials/password.svg")
        }
    }
}

/// The shared keyboard (the tab row's button and the pane badges).
/// A pane filling the window, and back.
pub const FILL: &[u8] = include_bytes!("../assets/icons/layout/fill.svg");
pub const UNFILL: &[u8] = include_bytes!("../assets/icons/layout/unfill.svg");
pub const KEYBOARD: &[u8] = include_bytes!("../assets/icons/keyboard.svg");

/// The padlock of the Dashboard's locked state.
pub const LOCK: &[u8] = include_bytes!("../assets/icons/lock.svg");

/// The host drawer's pin.
pub const PIN: &[u8] = include_bytes!("../assets/icons/pin.svg");

/// The connect box's magnifier.
pub const SEARCH: &[u8] = include_bytes!("../assets/icons/search.svg");

/// The icons of the host list's menus.
pub mod menu {
    pub const EDIT: &[u8] = include_bytes!("../assets/icons/menu/edit.svg");
    pub const RENAME: &[u8] = include_bytes!("../assets/icons/menu/rename.svg");
    pub const DUPLICATE: &[u8] = include_bytes!("../assets/icons/menu/duplicate.svg");
    pub const SELECT: &[u8] = include_bytes!("../assets/icons/menu/select.svg");
    pub const MOVE: &[u8] = include_bytes!("../assets/icons/menu/move.svg");
    pub const EXPORT: &[u8] = include_bytes!("../assets/icons/menu/export.svg");
    pub const IMPORT: &[u8] = include_bytes!("../assets/icons/menu/import.svg");
    pub const DELETE: &[u8] = include_bytes!("../assets/icons/menu/delete.svg");
    pub const SCRIPT: &[u8] = include_bytes!("../assets/icons/menu/script.svg");
    pub const CONFIG: &[u8] = include_bytes!("../assets/icons/menu/config.svg");
    pub const SHARE: &[u8] = include_bytes!("../assets/icons/menu/share.svg");
    pub const LEAVE: &[u8] = include_bytes!("../assets/icons/menu/leave.svg");
    pub const NEW_HOST: &[u8] = include_bytes!("../assets/icons/menu/new-host.svg");
    pub const NEW_FOLDER: &[u8] = include_bytes!("../assets/icons/menu/new-folder.svg");
    pub const PLUS: &[u8] = include_bytes!("../assets/icons/menu/plus.svg");
    /// A folder's arrow, open and closed.
    pub const CHEVRON_DOWN: &[u8] = include_bytes!("../assets/icons/menu/chevron-down.svg");
    pub const CHEVRON_RIGHT: &[u8] = include_bytes!("../assets/icons/menu/chevron-right.svg");
}

/// `bytes` drawn `size` px square in `color`.
pub fn icon(bytes: &'static [u8], size: f32, color: Hsla) -> Svg {
    svg()
        .data(bytes)
        .flex_shrink_0()
        .size(px(size))
        .text_color(color)
}
