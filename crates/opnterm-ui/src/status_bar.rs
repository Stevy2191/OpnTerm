// SPDX-License-Identifier: GPL-3.0-or-later
//! The status bar under the terminals (mockup `Main.dc.html`): connection
//! and sign-in source on the left, grid size and encoding on the right.
//! The text comes from [`opnterm_state::status_line`].

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Bounds, Div, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, canvas, div, point, px, size,
};
use opnterm_state::{ForwardsLine, StatusLine, gauge_fraction, rate_label};

use crate::terminal_view::Throughput;

use crate::{ShowForwards, ShowNetworks, ShowTunnels};

use crate::theme::Theme;

/// Height of the status bar: one line.
pub const STATUS_BAR_HEIGHT: f32 = opnterm_core::main_layout::STATUS_BAR;

/// The bar for the active tab; empty when no tab is open. Like the
/// decorated skins' gauges and heartbeat, it shows the tab's traffic: a
/// small activity graph and the rates in and out.
pub fn status_bar(line: Option<&StatusLine>, traffic: &Throughput, theme: &Theme) -> Div {
    slim_bar(line, theme, || traffic_meter(traffic, theme))
}

/// The 24 px, one-line bar shared by the plain, forge, waveform, lights and current
/// styles: `meter` (the style's traffic display), the connection, device
/// profile, forwards and tunnels on the left; size and encoding on the
/// right.
fn slim_bar(line: Option<&StatusLine>, theme: &Theme, meter: impl FnOnce() -> Div) -> Div {
    let bar = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(14.0))
        .h(px(STATUS_BAR_HEIGHT))
        .px(px(14.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .border_t_1()
        .border_color(crate::chrome::rule(theme))
        .bg(theme.bg_titlebar)
        .text_color(theme.text_muted)
        .text_size(px(11.0));
    let Some(l) = line else { return bar };
    bar.child(meter())
        .children(host_stats_chip(l))
        .child(div().child(l.connection.clone()))
        .when_some(l.device.clone(), |b, d| {
            b.child(div().text_color(theme.accent).child(d))
        })
        .children(forwards_chip(l, theme))
        .children(tunnels_chip(l, theme))
        .children(networks_chip(l, theme))
        .child(div().flex_1())
        .child(div().child(l.size.clone()))
        .child(div().child(l.encoding).into_any_element())
}

/// The host's CPU, memory and `/` ("CPU 12%  MEM 41%  Disk / 62%"), next
/// to the traffic. Every status bar style shows it.
pub fn host_stats_chip(line: &StatusLine) -> Option<AnyElement> {
    let text = line.host_stats.clone()?;
    Some(
        div()
            .flex_shrink_0()
            .whitespace_nowrap()
            .child(text)
            .into_any_element(),
    )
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

/// The WireGuard networks that are up: "Home (WG) ↓ 2.5 MB ↑ 900 bytes"
/// (click for Settings, Networks). Shown whichever tab is active.
pub fn networks_chip(line: &StatusLine, theme: &Theme) -> Option<AnyElement> {
    let text = line.networks.clone()?;
    Some(
        div()
            .id("status-networks")
            .flex_shrink_0()
            .whitespace_nowrap()
            .cursor_pointer()
            .text_color(theme.accent)
            .hover(|s| s.text_color(theme.text))
            .child(text)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowNetworks), cx))
            .into_any_element(),
    )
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

/// The status bar in the skin's style: each built-in skin shows the
/// tab's traffic its own way (see [`opnterm_skin::StatusBarStyle`]).
/// `traffic` is the active tab's.
pub fn skinned_status_bar(line: Option<&StatusLine>, traffic: &Throughput, theme: &Theme) -> Div {
    use crate::gauges::{self, flow};
    use opnterm_skin::StatusBarStyle as S;
    match theme.variants.status_bar {
        S::Plain => status_bar(line, traffic, theme),
        S::Instruments => gauges::instruments(line, traffic, theme),
        S::Heartbeat => gauges::heartbeat(line, traffic, theme),
        S::Forge => slim_bar(line, theme, || flow::forge(traffic, theme)),
        S::Waveform => slim_bar(line, theme, || flow::waveform(traffic, theme)),
        S::Lights => slim_bar(line, theme, || flow::lights(traffic, theme)),
        S::Current => slim_bar(line, theme, || flow::current(traffic, theme)),
    }
}

/// The plain style's traffic (imported skins without a style): the last 30 seconds as small bars in the
/// accent colour, then "↓ 304 B/s  ↑ 2 B/s".
fn traffic_meter(t: &Throughput, theme: &Theme) -> Div {
    let history: Vec<f64> = t.history.iter().rev().take(30).rev().copied().collect();
    let (accent, track) = (theme.accent, theme.border);
    let graph = canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let n = 30.0;
            let w = b.size.width / n;
            // Right-aligned: the newest second is at the right edge.
            let start = 30usize.saturating_sub(history.len());
            for i in 0..30usize {
                let x = b.origin.x + w * i as f32;
                let v = i.checked_sub(start).and_then(|j| history.get(j)).copied();
                let frac = match v {
                    Some(v) if v > 0.0 => 0.2 + 0.8 * gauge_fraction(v),
                    _ => 0.0,
                };
                let h = (b.size.height * frac).max(px(1.0));
                let color = if frac > 0.0 { accent } else { track };
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(x, b.origin.y + b.size.height - h),
                        size((w - px(1.0)).max(px(1.0)), h),
                    ),
                    color,
                ));
            }
        },
    )
    .w(px(60.0))
    .h(px(12.0));
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .child(graph)
        .child(div().whitespace_nowrap().child(format!(
            "\u{2193} {}  \u{2191} {}",
            rate_label(t.rate_in),
            rate_label(t.rate_out)
        )))
}
