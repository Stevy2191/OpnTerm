// SPDX-License-Identifier: GPL-3.0-or-later
//! The status bar under the terminals (mockup `Main.dc.html`): connection
//! and sign-in source on the left, grid size and encoding on the right.
//! The text comes from [`opnterm_state::status_line`].

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Div, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, div, px,
};
use opnterm_state::{ForwardsLine, StatusLine};

use crate::{ShowForwards, ShowTunnels};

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
        .children(forwards_chip(l, theme))
        .children(tunnels_chip(l, theme))
        .child(div().flex_1())
        .child(div().child(l.size.clone()))
        .child(div().child(l.encoding).into_any_element())
}

/// The tab's port forwards: "⇄ 2 forwards" (click to list them) and, in
/// the warning color, why one could not start. Every status bar style
/// shows it: running forwards are always visible.
pub fn forwards_chip(line: &StatusLine, theme: &Theme) -> Option<AnyElement> {
    let f = line.forwards.as_ref()?;
    Some(chip("status-forwards", f, || Box::new(ShowForwards), theme))
}

/// The tunnels: "⇄ 2 tunnels" (click to list, stop or restart them) and,
/// in the warning color, the first problem. Shown whichever tab is active.
pub fn tunnels_chip(line: &StatusLine, theme: &Theme) -> Option<AnyElement> {
    let f = line.tunnels.as_ref()?;
    Some(chip("status-tunnels", f, || Box::new(ShowTunnels), theme))
}

fn chip(
    id: &'static str,
    f: &ForwardsLine,
    action: fn() -> Box<dyn gpui::Action>,
    theme: &Theme,
) -> AnyElement {
    {
        div()
            .id(id)
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .child(
                div()
                    .text_color(theme.accent)
                    .hover(|s| s.text_color(theme.text))
                    .child(format!("\u{21c4} {}", f.label)),
            )
            .when_some(f.warning.clone(), |d, w| {
                d.child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(theme.warning)
                        .child(format!("\u{26a0} {w}")),
                )
            })
            .on_click(move |_, window, cx| {
                window.dispatch_action(action(), cx);
            })
            .into_any_element()
    }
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
