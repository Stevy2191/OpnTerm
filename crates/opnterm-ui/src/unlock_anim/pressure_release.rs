// SPDX-License-Identifier: GPL-3.0-or-later
//! Pressure release (Steampunk, mock-up "Steampunk"): the screen closes to
//! the engine room; a gauge needle climbs, the gears spin up and the screen
//! judders; then steam bursts in from the bottom and the sides, and clears
//! to the Dashboard. Drawn in the Steampunk skin's own brass palette.

use gpui::{App, FontWeight, Window, linear_color_stop, linear_gradient};
use opnterm_skin::UnlockStyle;

use super::{Frame, alpha, bezier, ease_out, hex, lerp, mix, rnd};

const S: UnlockStyle = UnlockStyle::PressureRelease;

// The Steampunk skin's colours.
const BG: u32 = 0x140c06;
const LEATHER: u32 = 0x2e1e10;
const SIDEBAR: u32 = 0x24170e;
const BRASS: u32 = 0xb8923f;
const BRASS_DARK: u32 = 0x6e5320;
const BRASS_LIGHT: u32 = 0xf0d898;
const BRASS_SOFT: u32 = 0xe2c47a;
const PARCHMENT: u32 = 0xecdcb6;
const INK: u32 = 0x2a1a08;
const EMBER_DARK: u32 = 0xc4560a;
const MUTED: u32 = 0xbfa982;
const INPUT: u32 = 0x150d07;
const STEAM: u32 = 0xfaf4e8;
const STEAM_EDGE: u32 = 0xecdcb6;

pub(super) fn paint(f: &Frame, window: &mut Window, cx: &mut App) {
    let (w, h) = (f.w(), f.h());
    let close = ease_out(f.span(0.0, 250.0));

    if f.t < 2150.0 {
        // The judder: a few pixels, harder as the pressure builds.
        let (jx, jy) = judder(f.t);
        let amp = if f.t < 1250.0 {
            0.6 + f.t / 1250.0
        } else {
            1.6 * (1.0 - f.span(1250.0, 400.0))
        };
        let (ox, oy) = (jx * amp, jy * amp);
        let bg = mix(hex(0x000000, 0.5), hex(BG, 1.0), close);
        f.fill(window, 0.0, 0.0, w, h, bg);
        f.blob(
            window,
            w * 0.3 + ox,
            h * 0.4 + oy,
            w.min(h) * 0.5,
            hex(LEATHER, close),
            w.min(h) * 0.4,
        );
        gears(f, window, close, ox, oy);
        card(f, window, cx, close, ox, oy);
        // The brass border round the screen.
        f.rounded(
            window,
            ox,
            oy,
            w,
            h,
            0.0,
            gpui::transparent_black(),
            Some((6.0, hex(BRASS, close))),
        );
    }
}

/// How opaque the steam layer is: it clears as a whole (the layer's own
/// opacity, so overlapping puffs do not keep it white).
pub(super) fn steam_opacity(t: f32) -> f32 {
    let clear = S.phase("clear").map_or(0.0, |p| p.progress(t));
    1.0 - ease_out(clear)
}

/// Steam: puffs from the bottom corners, the bottom and the sides, drawn
/// in their own layer that [`steam_opacity`] fades.
pub(super) fn paint_steam(f: &Frame, window: &mut Window) {
    let (w, h) = (f.w(), f.h());
    let clear = f.phase(S, "clear");
    if f.t >= 1250.0 {
        let grow = 1.0 + 0.3 * ease_out(clear);
        let scale = (w / 1440.0).max(h / 900.0).max(0.5);
        const SOURCES: [(f32, f32); 5] =
            [(0.0, 1.0), (1.0, 1.0), (0.5, 1.0), (0.0, 0.5), (1.0, 0.5)];
        // Once the puffs have met, a flat layer keeps the screen covered,
        // so fewer (cheaper) puffs are needed.
        f.fill(
            window,
            0.0,
            0.0,
            w,
            h,
            hex(STEAM_EDGE, 0.9 * f.span(1650.0, 450.0)),
        );
        for i in 0..16 {
            let fi = i as f32;
            let (sx, sy) = SOURCES[i % SOURCES.len()];
            let delay = rnd(fi + 11.0, 12.9898, 350.0);
            let k = f.span(1250.0 + delay, 1000.0);
            if k <= 0.0 {
                continue;
            }
            let e = bezier(0.2, 0.7, 0.3, 1.0, k);
            let dx = ((0.5 - sx) * 900.0 + rnd(fi, 12.9898, 400.0) - 200.0) * scale;
            let dy = ((0.5 - sy) * 900.0 - rnd(fi + 3.0, 12.9898, 300.0)) * scale;
            let s = lerp(0.2, 3.5 + rnd(fi + 7.0, 12.9898, 3.0), e);
            let a = if k < 0.25 {
                0.95 * k / 0.25
            } else {
                lerp(0.95, 0.9, (k - 0.25) / 0.75)
            };
            let fade = 1.0;
            let (cx0, cy0) = (sx * w + dx * e, sy * h + dy * e);
            // Grown around the screen's centre as the steam clears.
            let (px0, py0) = (
                w / 2.0 + (cx0 - w / 2.0) * grow,
                h / 2.0 + (cy0 - h / 2.0) * grow,
            );
            let r = 170.0 * scale * s * grow;
            f.blob(
                window,
                px0,
                py0,
                r * 0.62,
                hex(STEAM_EDGE, 0.7 * a * fade),
                (r * 0.22).min(120.0),
            );
            f.blob(
                window,
                px0,
                py0,
                r * 0.34,
                hex(STEAM, 0.95 * a * fade),
                (r * 0.18).min(100.0),
            );
        }
    }
}

/// The 120 ms judder of the mock-up: (0,0) → (-2,1) → (2,-1) → (-1,-2).
fn judder(t: f32) -> (f32, f32) {
    const K: [(f32, f32); 5] = [
        (0.0, 0.0),
        (-2.0, 1.0),
        (2.0, -1.0),
        (-1.0, -2.0),
        (0.0, 0.0),
    ];
    let p = (t % 120.0) / 120.0 * 4.0;
    let i = (p.floor() as usize).min(3);
    let k = p - i as f32;
    (lerp(K[i].0, K[i + 1].0, k), lerp(K[i].1, K[i + 1].1, k))
}

/// Degrees turned after `t` ms when spinning up from `slow` to `fast`
/// (degrees per ms) over 400 ms.
fn spin(t: f32, slow: f32, fast: f32) -> f32 {
    let ramp = if t < 400.0 { t * t / 800.0 } else { t - 200.0 };
    slow * t + (fast - slow) * ramp
}

fn gears(f: &Frame, window: &mut Window, a: f32, ox: f32, oy: f32) {
    let (w, h) = (f.w(), f.h());
    let k = (w / 1440.0).min(h / 900.0).clamp(0.6, 1.4);
    let a_turn = spin(f.t, 360.0 / 12000.0, 360.0 / 700.0);
    let b_turn = -spin(f.t, 360.0 / 9000.0, 360.0 / 550.0);
    for (x, y, size, op, turn) in [
        (-90.0, -90.0, 320.0, 0.55, a_turn),
        (160.0, 40.0, 220.0, 0.45, b_turn),
        (520.0, h / k - 150.0, 260.0, 0.4, a_turn),
        (w / k - 200.0, 120.0, 240.0, 0.35, b_turn),
    ] {
        let s = size * k;
        gear(
            f,
            window,
            x * k + s / 2.0 + ox,
            y * k + s / 2.0 + oy,
            s,
            turn,
            op * a,
        );
    }
}

/// A gear `s` across: 15 teeth, a leather disc and a brass hub.
fn gear(f: &Frame, window: &mut Window, cx: f32, cy: f32, s: f32, turn: f32, a: f32) {
    let (inner, outer) = (0.31 * s, 0.45 * s);
    let half = 6.8_f32;
    let tooth = hex(BRASS_DARK, a);
    for i in 0..15 {
        let mid = turn + i as f32 * 24.0;
        let pt = |r: f32, deg: f32| {
            let (sn, cs) = deg.to_radians().sin_cos();
            (cx + r * cs, cy + r * sn)
        };
        f.polygon(
            window,
            &[
                pt(inner, mid - half),
                pt(outer, mid - half * 0.8),
                pt(outer, mid + half * 0.8),
                pt(inner, mid + half),
            ],
            tooth,
        );
    }
    f.circle(window, cx, cy, 0.34 * s, tooth);
    let r = 0.30 * s;
    f.rounded(
        window,
        cx - r,
        cy - r,
        2.0 * r,
        2.0 * r,
        r,
        hex(SIDEBAR, a),
        Some(((0.02 * s).max(1.0), hex(BRASS, a))),
    );
    // Spokes, so the turning shows.
    for i in 0..4 {
        let deg = turn + i as f32 * 45.0;
        let (sn, cs) = deg.to_radians().sin_cos();
        f.polyline(
            window,
            &[
                (cx - r * 0.85 * cs, cy - r * 0.85 * sn),
                (cx + r * 0.85 * cs, cy + r * 0.85 * sn),
            ],
            (0.03 * s).max(1.0),
            hex(BRASS_DARK, a * 0.8),
        );
    }
    f.circle(window, cx, cy, 0.07 * s, hex(BRASS, a));
}

/// The needle's angle: it climbs past the red line, kicks back and settles.
fn needle(t: f32) -> f32 {
    const K: [(f32, f32); 5] = [
        (0.0, -120.0),
        (0.7, 118.0),
        (0.8, 104.0),
        (0.9, 120.0),
        (1.0, 112.0),
    ];
    let p = (t / 1200.0).clamp(0.0, 1.0);
    for w in K.windows(2) {
        if p <= w[1].0 {
            let k = (p - w[0].0) / (w[1].0 - w[0].0);
            return lerp(w[0].1, w[1].1, bezier(0.5, 0.0, 0.3, 1.0, k));
        }
    }
    112.0 + (t / 40.0).sin() * 2.0
}

fn card(f: &Frame, window: &mut Window, cx: &mut App, a: f32, ox: f32, oy: f32) {
    let (x, y, w, h) = f.card();
    let (x, y) = (x + ox, y + oy);
    f.soft(
        window,
        x,
        y + 20.0,
        w,
        h,
        10.0,
        hex(0x000000, 0.5 * a),
        40.0,
        0.0,
    );
    f.rounded(
        window,
        x,
        y,
        w,
        h,
        10.0,
        hex(LEATHER, a),
        Some((3.0, hex(BRASS, a))),
    );
    f.rounded(
        window,
        x + 3.0,
        y + 3.0,
        w - 6.0,
        h - 6.0,
        8.0,
        gpui::transparent_black(),
        Some((2.0, hex(BRASS_DARK, a))),
    );
    // The gauge.
    let (gx, gy, gr) = (x + 30.0 + 40.0, y + 28.0 + 40.0, 40.0);
    f.rounded(
        window,
        gx - gr,
        gy - gr,
        2.0 * gr,
        2.0 * gr,
        gr,
        hex(PARCHMENT, a),
        Some((5.0, hex(BRASS, a))),
    );
    let arc = |from: f32, to: f32, r: f32| -> Vec<(f32, f32)> {
        (0..=24)
            .map(|i| {
                // Gauge degrees: 0 points up, clockwise.
                let deg = lerp(from, to, i as f32 / 24.0) - 90.0;
                let (sn, cs) = deg.to_radians().sin_cos();
                (gx + r * cs, gy + r * sn)
            })
            .collect()
    };
    f.polyline(
        window,
        &arc(60.0, 125.0, gr * 0.68),
        4.5,
        hex(EMBER_DARK, a),
    );
    for i in 0..=20 {
        let deg = lerp(-125.0, 125.0, i as f32 / 20.0) - 90.0;
        let (sn, cs) = deg.to_radians().sin_cos();
        f.circle(
            window,
            gx + gr * 0.68 * cs,
            gy + gr * 0.68 * sn,
            0.9,
            hex(INK, a),
        );
    }
    let deg = needle(f.t) - 90.0;
    let (sn, cs) = deg.to_radians().sin_cos();
    f.polyline(
        window,
        &[(gx, gy), (gx + gr * 0.7 * cs, gy + gr * 0.7 * sn)],
        3.0,
        hex(INK, a),
    );
    f.circle(window, gx, gy, 4.5, hex(BRASS_DARK, a));
    // The words.
    let display = f.theme_display();
    let ui = f.theme.ui_font.clone();
    f.text(
        window,
        cx,
        "Unlock",
        gx + gr + 20.0,
        y + 36.0,
        22.0,
        hex(BRASS_LIGHT, a),
        &display,
        FontWeight::SEMIBOLD,
    );
    let words = if f.t < 1250.0 {
        "Building pressure\u{2026}"
    } else {
        "Releasing!"
    };
    f.text(
        window,
        cx,
        words,
        gx + gr + 20.0,
        y + 70.0,
        15.0,
        hex(MUTED, a),
        &ui,
        FontWeight::NORMAL,
    );
    // The field and the stoking button.
    f.rounded(
        window,
        x + 30.0,
        y + 128.0,
        w - 60.0,
        34.0,
        4.0,
        hex(INPUT, a),
        Some((1.0, hex(BRASS_DARK, a))),
    );
    let (bx, by, bw, bh) = (x + 30.0, y + 176.0, w - 60.0, 38.0);
    f.rounded(
        window,
        bx,
        by,
        bw,
        bh,
        bh / 2.0,
        linear_gradient(
            180.0,
            linear_color_stop(hex(BRASS_SOFT, a), 0.0),
            linear_color_stop(hex(BRASS, a), 1.0),
        ),
        Some((2.0, hex(BRASS_LIGHT, a))),
    );
    let label = "STOKING\u{2026}";
    let lw = f.text_width(window, label, 15.0, &display);
    f.text(
        window,
        cx,
        label,
        bx + (bw - lw) / 2.0,
        by + 9.0,
        15.0,
        alpha(hex(INK, 1.0), a),
        &display,
        FontWeight::BOLD,
    );
}

impl Frame<'_> {
    /// The display font when the skin has one (Cinzel in Steampunk).
    fn theme_display(&self) -> gpui::SharedString {
        if self.theme.display_font.is_empty() {
            self.theme.ui_font.clone()
        } else {
            self.theme.display_font.clone()
        }
    }
}
