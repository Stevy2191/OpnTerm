// SPDX-License-Identifier: GPL-3.0-or-later
//! The monochrome icons of the main window: the host buttons
//! (`assets/icons/host`), the icon rail (`assets/icons/rail`) and the
//! connect box's magnifier. They are drawn in the colour given, normally
//! the skin's text colour.

use gpui::{Hsla, Styled, Svg, px, svg};
use opnterm_core::main_layout::{HostAction, RailItem};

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
        RailItem::Credentials => include_bytes!("../assets/icons/rail/credentials.svg"),
        RailItem::Settings => include_bytes!("../assets/icons/rail/settings.svg"),
    }
}

/// The connect box's magnifier.
pub const SEARCH: &[u8] = include_bytes!("../assets/icons/search.svg");

/// `bytes` drawn `size` px square in `color`.
pub fn icon(bytes: &'static [u8], size: f32, color: Hsla) -> Svg {
    svg()
        .data(bytes)
        .flex_shrink_0()
        .size(px(size))
        .text_color(color)
}
