// SPDX-License-Identifier: GPL-3.0-or-later
//! The status bar under the terminals (mockup `Main.dc.html`): connection
//! and sign-in source on the left, grid size and encoding on the right.
//! The text comes from [`opnterm_state::status_line`].

use gpui::prelude::FluentBuilder;
use gpui::{Div, IntoElement, ParentElement, Styled, div, px};
use opnterm_state::StatusLine;

use crate::theme::Theme;

/// Height of the status bar.
pub const STATUS_BAR_HEIGHT: f32 = 30.0;

/// The bar for the active tab; empty when no tab is open.
pub fn status_bar(line: Option<&StatusLine>, theme: &Theme) -> Div {
    let bar = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(16.0))
        .h(px(STATUS_BAR_HEIGHT))
        .px(px(14.0))
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.bg_titlebar)
        .text_color(theme.text_muted)
        .text_size(px(11.5));
    let Some(l) = line else { return bar };
    bar.child(div().child(l.connection.clone()))
        .when_some(l.device.clone(), |b, d| {
            b.child(div().text_color(theme.accent).child(d))
        })
        .child(div().flex_1())
        .child(div().child(l.size.clone()))
        .child(div().child(l.encoding).into_any_element())
}

/// The status bar in the skin's style: plain, Steampunk's instruments or
/// Cursed's heartbeat. `traffic` is the active tab's.
pub fn skinned_status_bar(
    line: Option<&StatusLine>,
    traffic: &crate::terminal_view::Throughput,
    theme: &Theme,
) -> Div {
    match theme.variants.status_bar {
        opnterm_skin::StatusBarStyle::Plain => status_bar(line, theme),
        opnterm_skin::StatusBarStyle::Instruments => {
            crate::gauges::instruments(line, traffic, theme)
        }
        opnterm_skin::StatusBarStyle::Heartbeat => crate::gauges::heartbeat(line, traffic, theme),
    }
}
