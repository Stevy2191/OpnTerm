// SPDX-License-Identifier: GPL-3.0-or-later
//! The decorated status bar of Cursed: the heartbeat (an ECG line drawn
//! from the last minute of traffic; mockup `Cursed.dc.html`).
//!
//! The other built-in skins' traffic displays are in [`flow`].

pub mod flow;

use gpui::{
    Bounds, Div, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Styled, canvas, div, point,
    px,
};
use opnterm_state::{StatusLine, gauge_fraction, rate_label};

use crate::chrome::blood;
use crate::terminal_view::Throughput;
use crate::theme::Theme;

/// Height of the heartbeat bar.
pub const HEARTBEAT_HEIGHT: f32 = 36.0;

/// An ECG trace: a flat line with a beat for each second that had traffic,
/// taller for more.
fn ecg(history: Vec<f64>, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let n = history.len().max(1);
            let w = b.size.width / n as f32;
            let mid = b.origin.y + b.size.height * 0.6;
            let h = b.size.height * 0.55;
            let mut p = PathBuilder::stroke(px(1.5));
            p.move_to(point(b.origin.x, mid));
            for (i, v) in history.iter().enumerate() {
                let x = b.origin.x + w * i as f32;
                let amp = if *v > 0.0 {
                    0.25 + 0.75 * gauge_fraction(*v)
                } else {
                    0.0
                };
                if amp > 0.0 {
                    p.line_to(point(x + w * 0.2, mid));
                    p.line_to(point(x + w * 0.35, mid - h * amp));
                    p.line_to(point(x + w * 0.5, mid + h * 0.35 * amp));
                    p.line_to(point(x + w * 0.65, mid));
                }
                p.line_to(point(x + w, mid));
            }
            if let Ok(path) = p.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(150.0))
    .h(px(24.0))
}

fn badge(text: String, theme: &Theme) -> Div {
    let (bright, _) = blood(theme);
    div()
        .px(px(8.0))
        .py(px(1.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(bright.opacity(0.6))
        .bg(bright.opacity(0.15))
        .text_color(theme.text)
        .whitespace_nowrap()
        .child(text)
}

/// Cursed's status bar.
pub fn heartbeat(line: Option<&StatusLine>, t: &Throughput, theme: &Theme) -> Div {
    let (bright, _) = blood(theme);
    let bar = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(12.0))
        .h(px(HEARTBEAT_HEIGHT))
        .px(px(14.0))
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.bg_titlebar)
        .text_color(theme.text_muted)
        .text_size(px(12.5));
    let Some(l) = line else { return bar };
    let mut bar = bar.child(ecg(t.history.clone(), bright)).child(
        div()
            .italic()
            .child(format!("pulse {}", rate_label(t.rate_in + t.rate_out))),
    );
    bar = bar.children(crate::status_bar::host_stats_chip(l));
    if let Some(d) = &l.device {
        bar = bar.child(badge(d.replace("auto-detected", "divined"), theme));
    }
    if !l.connection.is_empty() {
        bar = bar.child(badge(l.connection.clone(), theme));
    }
    bar.children(crate::status_bar::forwards_chip(l, theme))
        .children(crate::status_bar::tunnels_chip(l, theme))
        .children(crate::status_bar::networks_chip(l, theme))
        .child(div().flex_1())
        .child(div().child(l.size.clone()))
}
