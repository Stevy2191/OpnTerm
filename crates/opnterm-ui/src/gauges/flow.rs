// SPDX-License-Identifier: GPL-3.0-or-later
//! The traffic displays ("flow rates") of the slim status bars, one per
//! built-in skin: Default Dark's forge heat bars, Default Light's waveform,
//! Classic's RX/TX lights and Copper's ammeter. Steampunk's gauges and
//! Cursed's heartbeat live in the parent module.
//!
//! Every colour comes from the skin. The bar redraws when the tab's
//! [`Throughput`] changes (about once a second), so nothing here animates
//! on its own: the lights' brightness follows the current second instead.

use gpui::{
    Bounds, BoxShadow, Div, Hsla, ParentElement, PathBuilder, Pixels, Point, Rgba, Styled, canvas,
    div, linear_color_stop, linear_gradient, point, px, relative,
};
use opnterm_state::{gauge_fraction, rate_label};

use crate::chrome::brass;
use crate::terminal_view::Throughput;
use crate::theme::Theme;

/// `a` blended towards `b` by `t` (0..1), alpha included.
fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    let t = t.clamp(0.0, 1.0);
    let l = |x: f32, y: f32| x + (y - x) * t;
    Rgba {
        r: l(a.r, b.r),
        g: l(a.g, b.g),
        b: l(a.b, b.b),
        a: l(a.a, b.a),
    }
    .into()
}

fn glow(color: Hsla, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
        inset: false,
    }]
}

fn stroke(points: &[Point<Pixels>], width: f32, color: Hsla, window: &mut gpui::Window) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut p = PathBuilder::stroke(px(width));
    p.move_to(*first);
    for q in rest {
        p.line_to(*q);
    }
    if let Ok(path) = p.build() {
        window.paint_path(path, color);
    }
}

/// "label value" with the value in the text colour.
fn reading(label: &str, rate: f64, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .gap(px(4.0))
        .whitespace_nowrap()
        .child(div().child(label.to_string()))
        .child(div().text_color(theme.text).child(rate_label(rate)))
}

// ---- Forge (Default Dark) ----

/// The forge's colour at `fraction` of the scale: iron (muted text) when
/// cold, the copper accent in the middle, ember at the top.
pub fn heat(theme: &Theme, fraction: f32) -> Hsla {
    let iron = theme.text_muted;
    let copper = theme.accent;
    let ember = theme.color_or("ember", theme.danger);
    let f = fraction.clamp(0.0, 1.0);
    if f < 0.5 {
        mix(iron, copper, f / 0.5)
    } else {
        mix(copper, ember, (f - 0.5) / 0.5)
    }
}

fn heat_bar(rate: f64, theme: &Theme) -> Div {
    let f = gauge_fraction(rate);
    // A sliver for any traffic at all, so a trickle still shows.
    let width = if rate > 0.0 { f.max(0.06) } else { 0.0 };
    let hot = heat(theme, f);
    let mut fill = div()
        .h_full()
        .w(relative(width))
        .rounded_full()
        .bg(linear_gradient(
            90.0,
            linear_color_stop(mix(theme.text_muted, hot, 0.3), 0.0),
            linear_color_stop(hot, 1.0),
        ));
    if f > 0.45 {
        // The metal glows once it is past copper.
        fill = fill.shadow(glow(hot.opacity(((f - 0.45) * 1.4).min(0.75)), 6.0));
    }
    div()
        .w(px(56.0))
        .h(px(4.0))
        .rounded_full()
        .bg(theme.border)
        .child(fill)
}

/// Default Dark's traffic: a heat bar per direction (in above out), then
/// "in 304 B/s · out 2 B/s".
pub fn forge(t: &Throughput, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(heat_bar(t.rate_in, theme))
                .child(heat_bar(t.rate_out, theme)),
        )
        .child(reading("in", t.rate_in, theme))
        .child(div().child("\u{b7}"))
        .child(reading("out", t.rate_out, theme))
}

// ---- Waveform (Default Light) ----

/// A smooth curve through `pts` (quadratic segments between midpoints).
fn smooth(p: &mut PathBuilder, pts: &[Point<Pixels>]) {
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        p.curve_to(point((a.x + b.x) / 2.0, (a.y + b.y) / 2.0), a);
    }
    if let Some(last) = pts.last() {
        p.line_to(*last);
    }
}

/// Default Light's traffic: the last 60 s as a soft filled waveform, in
/// above the axis and out mirrored below, then "↓ 304 B/s  ↑ 2 B/s".
pub fn waveform(t: &Throughput, theme: &Theme) -> Div {
    let split = t.history_split.clone();
    let (accent, axis) = (theme.accent, theme.border);
    let graph = canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let mid = b.origin.y + b.size.height / 2.0;
            let half = b.size.height / 2.0 - px(1.0);
            stroke(
                &[
                    point(b.origin.x, mid),
                    point(b.origin.x + b.size.width, mid),
                ],
                1.0,
                axis,
                window,
            );
            let n = split.len();
            if n < 2 {
                return;
            }
            let step = b.size.width / (n - 1) as f32;
            for (dir, sign, fill_alpha, line_alpha) in
                [(0usize, -1.0f32, 0.2f32, 1.0f32), (1, 1.0, 0.12, 0.6)]
            {
                let pts: Vec<Point<Pixels>> = split
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let r = if dir == 0 { v.0 } else { v.1 };
                        let amp = wave_amplitude(r);
                        point(b.origin.x + step * i as f32, mid + half * (sign * amp))
                    })
                    .collect();
                let mut area = PathBuilder::fill();
                area.move_to(point(b.origin.x, mid));
                area.line_to(pts[0]);
                smooth(&mut area, &pts);
                area.line_to(point(b.origin.x + b.size.width, mid));
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(path, accent.opacity(fill_alpha));
                }
                let mut line = PathBuilder::stroke(px(1.25));
                line.move_to(pts[0]);
                smooth(&mut line, &pts);
                if let Ok(path) = line.build() {
                    window.paint_path(path, accent.opacity(line_alpha));
                }
            }
        },
    )
    .w(px(120.0))
    .h(px(20.0));
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(10.0))
        .child(graph)
        .child(reading("\u{2193}", t.rate_in, theme))
        .child(reading("\u{2191}", t.rate_out, theme))
}

/// How far the waveform swings from the axis for a second's traffic: the
/// log scale of the gauges, with a floor so a few bytes still show.
pub fn wave_amplitude(bytes: f64) -> f32 {
    if bytes > 0.0 {
        0.15 + 0.85 * gauge_fraction(bytes)
    } else {
        0.0
    }
}

// ---- RX/TX lights (Classic) ----

/// How brightly a light burns for a second's traffic: 0 when idle.
pub fn led_level(bytes: f64) -> f32 {
    if bytes > 0.0 {
        0.35 + 0.65 * gauge_fraction(bytes)
    } else {
        0.0
    }
}

fn led(color: Hsla, level: f32, theme: &Theme) -> Div {
    let core = if level > 0.0 {
        color.opacity(level)
    } else {
        color.opacity(0.16)
    };
    let mut lamp = div()
        .size(px(8.0))
        .rounded_full()
        .border_1()
        .border_color(color.opacity(0.45))
        .bg(linear_gradient(
            135.0,
            linear_color_stop(mix(core, theme.text, 0.25 * level), 0.0),
            linear_color_stop(core, 1.0),
        ));
    if level > 0.0 {
        lamp = lamp.shadow(glow(color.opacity(0.25 + 0.5 * level), 3.0 + 5.0 * level));
    }
    // A dark bezel, like a light set into a panel.
    div()
        .p(px(1.5))
        .rounded_full()
        .bg(theme.bg_input)
        .border_1()
        .border_color(theme.border)
        .child(lamp)
}

/// Classic's traffic: RX and TX lights that light with the current
/// second's traffic, each followed by its rate in the mono font.
pub fn lights(t: &Throughput, theme: &Theme) -> Div {
    // The current second may have only just begun: take the busier of it
    // and the one before, so a steady stream keeps the light on.
    let recent = |dir: usize| {
        t.history_split
            .iter()
            .rev()
            .take(2)
            .map(|v| if dir == 0 { v.0 } else { v.1 })
            .fold(0.0, f64::max)
    };
    let port = |name: &str, color: Hsla, bytes: f64, rate: f64| {
        div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .child(led(color, led_level(bytes), theme))
            .child(reading(name, rate, theme))
    };
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(12.0))
        .font_family(theme.mono_font.clone())
        .text_size(px(11.0))
        .child(port("RX", theme.success, recent(0), t.rate_in))
        .child(port("TX", theme.warning, recent(1), t.rate_out))
}

// ---- Current (Copper) ----

/// The ammeter's sweep, either side of upright.
const SWEEP_DEG: f32 = 50.0;

/// Copper's traffic: a small analog ammeter for in plus out, with an
/// ember red zone at the top of the scale, then "current 306 B/s".
pub fn current(t: &Throughput, theme: &Theme) -> Div {
    let total = t.rate_in + t.rate_out;
    let fraction = gauge_fraction(total);
    let (light, mid, dark) = brass(theme);
    let ticks = theme.text_muted;
    let needle = theme.accent;
    let ember = theme.color_or("ember", theme.danger);
    let scale = canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            // A wide, shallow arc: the pivot sits below the face and is
            // hidden by it, like a panel meter's.
            let r = (b.size.width / 2.0) / SWEEP_DEG.to_radians().sin();
            let pivot = point(b.center().x, b.origin.y + px(1.0) + r);
            let at = |f: f32, k: f32| {
                let a = (-SWEEP_DEG + 2.0 * SWEEP_DEG * f).to_radians();
                point(pivot.x + r * k * a.sin(), pivot.y - r * k * a.cos())
            };
            // The red zone: the top fifth of the scale.
            let zone: Vec<_> = (0..=8)
                .map(|i| at(0.8 + 0.2 * i as f32 / 8.0, 0.95))
                .collect();
            stroke(&zone, 2.0, ember.opacity(0.85), window);
            for i in 0..=10 {
                let f = i as f32 / 10.0;
                let inner = if i % 5 == 0 { 0.8 } else { 0.86 };
                stroke(&[at(f, inner), at(f, 0.92)], 1.0, ticks, window);
            }
            stroke(
                &[pivot, at(fraction.clamp(0.0, 1.0), 0.9)],
                1.5,
                needle,
                window,
            );
        },
    )
    .size_full();
    let meter = div()
        .w(px(54.0))
        .h(px(22.0))
        .flex_shrink_0()
        .rounded(px(3.0))
        .p(px(1.5))
        .bg(linear_gradient(
            135.0,
            linear_color_stop(light, 0.0),
            linear_color_stop(dark, 1.0),
        ))
        .child(
            div()
                .size_full()
                .rounded(px(2.0))
                .overflow_hidden()
                .px(px(3.0))
                .pt(px(2.0))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(theme.bg_panel, 0.0),
                    linear_color_stop(theme.bg_titlebar, 1.0),
                ))
                .child(scale),
        );
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .child(meter)
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(5.0))
                .whitespace_nowrap()
                .child(div().text_color(mid).child("current"))
                .child(div().text_color(theme.text).child(rate_label(total))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_ends_and_middle() {
        let a: Hsla = Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        }
        .into();
        let b: Hsla = Rgba {
            r: 1.0,
            g: 0.5,
            b: 0.0,
            a: 1.0,
        }
        .into();
        let m: Rgba = mix(a, b, 0.5).into();
        assert!((m.r - 0.5).abs() < 0.01 && (m.g - 0.25).abs() < 0.01);
        let e: Rgba = mix(a, b, 2.0).into();
        assert!((e.r - 1.0).abs() < 0.01);
    }

    #[test]
    fn waveform_shows_a_trickle_and_stays_in_bounds() {
        assert_eq!(wave_amplitude(0.0), 0.0);
        assert!(wave_amplitude(1.0) >= 0.15);
        assert!(wave_amplitude(1e12) <= 1.0);
    }

    #[test]
    fn lights_are_dark_when_idle_and_brighter_when_busy() {
        assert_eq!(led_level(0.0), 0.0);
        let low = led_level(10.0);
        let high = led_level(1_000_000.0);
        assert!(low >= 0.35 && high > low && high <= 1.0);
    }
}
