// SPDX-License-Identifier: GPL-3.0-or-later
//! The decorated status bars: Steampunk's instruments (round gauges for
//! traffic in and out, a route lever, engraved plaques; mockup
//! `Steampunk.dc.html`) and Cursed's heartbeat (an ECG line drawn from the
//! last minute of traffic; mockup `Cursed.dc.html`).
//!
//! The mockup's latency gauge shows traffic in instead: OpnTerm does not
//! measure round-trip time yet.
//!
//! The other built-in skins' traffic displays are in [`flow`].

pub mod flow;

use gpui::{
    Bounds, Div, FontWeight, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Styled, canvas,
    div, linear_color_stop, linear_gradient, point, px,
};
use opnterm_state::{StatusLine, gauge_fraction, rate_label};

use crate::chrome::{blood, brass};
use crate::terminal_view::Throughput;
use crate::theme::Theme;

/// Height of the instruments bar.
pub const INSTRUMENTS_HEIGHT: f32 = 66.0;
/// Height of the heartbeat bar.
pub const HEARTBEAT_HEIGHT: f32 = 36.0;

/// A round gauge with its needle at `fraction` (0 = far left, 1 = far
/// right) over a 270° sweep.
fn dial(fraction: f32, theme: &Theme) -> Div {
    let (light, mid, dark) = brass(theme);
    let needle = theme.color_or("parchment.text", theme.accent_text);
    let ember = theme.color_or("ember.dark", theme.danger);
    div()
        .size(px(38.0))
        .flex_shrink_0()
        .rounded_full()
        .p(px(2.0))
        .bg(linear_gradient(
            135.0,
            linear_color_stop(light, 0.0),
            linear_color_stop(dark, 1.0),
        ))
        .child(
            div()
                .size_full()
                .rounded_full()
                .bg(theme.color_or("parchment", light))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b: Bounds<Pixels>, _, window, _| {
                            let c = b.center();
                            let r = b.size.width.min(b.size.height) / 2.0;
                            // Scale ticks.
                            for i in 0..=6 {
                                let a = (-135.0 + 45.0 * i as f32).to_radians();
                                let (s, co) = (a.sin(), a.cos());
                                let mut p = PathBuilder::stroke(px(1.0));
                                p.move_to(point(c.x + r * 0.72 * s, c.y - r * 0.72 * co));
                                p.line_to(point(c.x + r * 0.9 * s, c.y - r * 0.9 * co));
                                if let Ok(path) = p.build() {
                                    window.paint_path(path, mid);
                                }
                            }
                            let a = (-135.0 + 270.0 * fraction.clamp(0.0, 1.0)).to_radians();
                            let tip = point(c.x + r * 0.82 * a.sin(), c.y - r * 0.82 * a.cos());
                            let mut p = PathBuilder::stroke(px(2.0));
                            p.move_to(c);
                            p.line_to(tip);
                            if let Ok(path) = p.build() {
                                window.paint_path(path, needle);
                            }
                            // A glowing tip.
                            let mut t = PathBuilder::stroke(px(2.0));
                            t.move_to(point(c.x + r * 0.6 * a.sin(), c.y - r * 0.6 * a.cos()));
                            t.line_to(tip);
                            if let Ok(path) = t.build() {
                                window.paint_path(path, ember);
                            }
                            let mut hub = PathBuilder::fill();
                            hub.add_polygon(
                                &[
                                    point(c.x - px(2.0), c.y - px(2.0)),
                                    point(c.x + px(2.0), c.y - px(2.0)),
                                    point(c.x + px(2.0), c.y + px(2.0)),
                                    point(c.x - px(2.0), c.y + px(2.0)),
                                ],
                                true,
                            );
                            if let Ok(path) = hub.build() {
                                window.paint_path(path, needle);
                            }
                        },
                    )
                    .size_full(),
                ),
        )
}

fn engraved(text: String, theme: &Theme) -> Div {
    div()
        .font_family(theme.display_font.clone())
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.text_muted)
        .child(text.to_uppercase())
}

fn plaque(text: String, theme: &Theme) -> Div {
    let (light, mid, dark) = brass(theme);
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(dark)
        .bg(linear_gradient(
            180.0,
            linear_color_stop(light, 0.0),
            linear_color_stop(mid, 1.0),
        ))
        .font_family(theme.display_font.clone())
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.accent_text)
        .whitespace_nowrap()
        .child(text.to_uppercase())
}

/// Steampunk's status bar.
pub fn instruments(line: Option<&StatusLine>, t: &Throughput, theme: &Theme) -> Div {
    let (_, mid, dark) = brass(theme);
    let gauge = |fraction: f32, label: String| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(3.0))
            .child(dial(fraction, theme))
            .child(engraved(label, theme))
    };
    let lever = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .opacity(0.55)
        .child(
            div()
                .w(px(8.0))
                .h(px(30.0))
                .rounded_full()
                .bg(dark)
                .border_1()
                .border_color(mid)
                .child(div().size(px(8.0)).rounded_full().bg(theme.danger)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(engraved("Route".into(), theme))
                .child(
                    div()
                        .text_size(px(11.0))
                        .italic()
                        .text_color(theme.text_muted)
                        .child(theme.strings.get("needs_server", false).to_string()),
                ),
        );
    let mut bar = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(18.0))
        .h(px(INSTRUMENTS_HEIGHT))
        .px(px(16.0))
        .border_t_2()
        .border_color(mid)
        .bg(theme.bg_titlebar)
        .text_color(theme.text_muted);
    let Some(l) = line else { return bar };
    bar = bar
        .child(gauge(
            gauge_fraction(t.rate_in),
            format!("Flow in \u{b7} {}", rate_label(t.rate_in)),
        ))
        .child(gauge(
            gauge_fraction(t.rate_out),
            format!("Flow out \u{b7} {}", rate_label(t.rate_out)),
        ))
        .children(crate::status_bar::host_stats_chip(l))
        .child(div().w(px(1.0)).h(px(40.0)).bg(dark))
        .child(lever)
        .children(crate::status_bar::forwards_chip(l, theme))
        .children(crate::status_bar::tunnels_chip(l, theme))
        .children(crate::status_bar::networks_chip(l, theme))
        .child(div().flex_1());
    let mut right = div().flex().flex_col().items_end().gap(px(4.0));
    let mut plaques = div().flex().flex_row().gap(px(6.0));
    if let Some(d) = &l.device {
        plaques = plaques.child(plaque(d.replace("auto-detected", "detected"), theme));
    }
    if !l.connection.is_empty() {
        plaques = plaques.child(plaque(l.connection.clone(), theme));
    }
    right = right.child(plaques).child(
        div()
            .text_size(px(11.0))
            .italic()
            .child(format!("{} \u{b7} {}", l.size, l.encoding)),
    );
    bar.child(right)
}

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
