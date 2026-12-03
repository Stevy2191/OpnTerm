// SPDX-License-Identifier: GPL-3.0-or-later
//! Live wire (Copper Circuit, mock-up "Copper"): current runs round the
//! unlock card's edge; copper and gold traces shoot out to the window's
//! edges with solder points, vias and travelling pulses; then a polished
//! copper sheet sweeps across with a glint and lifts away, uncovering the
//! Dashboard. Drawn in the Copper Circuit skin's own palette.

use gpui::{App, FontWeight, Hsla, Window, linear_color_stop, linear_gradient};
use opnterm_skin::UnlockStyle;

use super::{Frame, alpha, bezier, ease_out, hex, lerp, mix, partial, segment};

const S: UnlockStyle = UnlockStyle::LiveWire;

// The Copper Circuit skin's colours.
const BOARD: u32 = 0x140f0b;
const CARD: u32 = 0x1a1410;
const BORDER: u32 = 0x3d2c20;
const COPPER: u32 = 0xb9632f;
const COPPER_LIGHT: u32 = 0xe0925a;
const SPARK: u32 = 0xf3b27e;
const PULSE: u32 = 0xffe2bf;
const GOLD: u32 = 0xe8b85a;
const TRACE: u32 = 0xc9a24a;
const TEXT: u32 = 0xeadbc8;
const MUTED: u32 = 0xb09a84;
const INK: u32 = 0x1a0e06;
/// The sheet's polish, left to right.
const SHEET: [(u32, f32); 6] = [
    (0x5e2e14, 0.0),
    (0xa4531f, 0.22),
    (0xe0925a, 0.40),
    (0xb9632f, 0.55),
    (0x7a3a17, 0.75),
    (0x4a230f, 1.0),
];

/// Where each trace leaves the mock-up's 420 px card (x, y on it, side,
/// bend): the same sixteen traces.
const TRACES: [(f32, f32, char, f32); 16] = [
    (0.0, 40.0, 'L', -80.0),
    (0.0, 90.0, 'L', 40.0),
    (0.0, 150.0, 'L', -40.0),
    (0.0, 210.0, 'L', 90.0),
    (0.0, 280.0, 'L', -60.0),
    (0.0, 360.0, 'L', 70.0),
    (60.0, 0.0, 'U', -60.0),
    (160.0, 0.0, 'U', 50.0),
    (280.0, 0.0, 'U', -40.0),
    (380.0, 0.0, 'U', 60.0),
    (80.0, 420.0, 'D', 70.0),
    (200.0, 420.0, 'D', -50.0),
    (340.0, 420.0, 'D', 40.0),
    (420.0, 60.0, 'R', 50.0),
    (420.0, 180.0, 'R', -40.0),
    (420.0, 320.0, 'R', 60.0),
];

pub(super) fn paint(f: &Frame, window: &mut Window, cx: &mut App) {
    let (w, h) = (f.w(), f.h());
    if f.t < 2550.0 {
        let close = ease_out(f.span(0.0, 300.0));
        f.fill(
            window,
            0.0,
            0.0,
            w,
            h,
            mix(hex(0x000000, 0.5), hex(BOARD, 0.96), close),
        );
        traces(f, window);
        // The current's glow, under the card.
        let (x, y, cw, ch) = f.card();
        let k = f.span(0.0, 600.0);
        f.soft(window, x, y, cw, ch, 8.0, hex(SPARK, 0.35 * k), 14.0, 2.0);
        card(f, window, cx);
        ring(f, window);
    }
    sheet(f, window);
}

/// One trace's points: from the card's edge, out with one 45° bend, to the
/// window's edge. Returns the points and the bend (the via).
fn trace_path(f: &Frame, i: usize) -> (Vec<(f32, f32)>, (f32, f32)) {
    let (x, y, cw, ch) = f.card();
    let (w, h) = (f.w(), f.h());
    let k = (w / 1440.0).min(h / 900.0).clamp(0.5, 1.2);
    let (tx, ty, side, bend) = TRACES[i];
    let (x0, y0) = (x + tx / 420.0 * cw, y + ty / 420.0 * ch);
    let bend = bend * k;
    let ab = bend.abs();
    match side {
        'L' => {
            let bx = x0 - (140.0 + (i % 3) as f32 * 60.0) * k;
            let via = (bx - ab, y0 + bend);
            (vec![(x0, y0), (bx, y0), via, (-10.0, via.1)], via)
        }
        'R' => {
            let bx = x0 + 40.0 * k;
            let via = (bx + ab, y0 + bend);
            (vec![(x0, y0), (bx, y0), via, (w + 10.0, via.1)], via)
        }
        'U' => {
            let by = y0 - (60.0 + (i % 2) as f32 * 40.0) * k;
            let via = (x0 + bend, by - ab);
            (vec![(x0, y0), (x0, by), via, (via.0, -10.0)], via)
        }
        _ => {
            let by = y0 + (50.0 + (i % 2) as f32 * 30.0) * k;
            let via = (x0 + bend, by + ab);
            (vec![(x0, y0), (x0, by), via, (via.0, h + 10.0)], via)
        }
    }
}

fn traces(f: &Frame, window: &mut Window) {
    for i in 0..TRACES.len() {
        let delay = 250.0 + (i % 6) as f32 * 70.0;
        let d = bezier(0.3, 0.0, 0.2, 1.0, f.span(delay, 800.0));
        if d <= 0.0 {
            continue;
        }
        let (pts, via) = trace_path(f, i);
        let width = if i % 4 == 0 { 4.0 } else { 2.5 };
        let color = if i % 3 == 0 {
            hex(TRACE, 1.0)
        } else {
            hex(COPPER, 1.0)
        };
        f.polyline(window, &partial(&pts, d), width, color);
        // The solder point where it leaves the card.
        f.circle(window, pts[0].0, pts[0].1, width + 1.5, hex(GOLD, 1.0));
        // The via pops in at the bend.
        let v = f.span(delay + 350.0, 350.0);
        if v > 0.0 {
            let s = if v < 0.7 {
                1.4 * v / 0.7
            } else {
                lerp(1.4, 1.0, (v - 0.7) / 0.3)
            };
            let r = 6.0 * s;
            f.rounded(
                window,
                via.0 - r,
                via.1 - r,
                2.0 * r,
                2.0 * r,
                r,
                hex(CARD, 1.0),
                Some((3.0 * s, hex(COPPER_LIGHT, 1.0))),
            );
        }
        // Pulses run out along it, one every 0.7 s.
        let since = f.t - (delay + 550.0);
        if since > 0.0 {
            let p = (since % 700.0) / 700.0;
            let seg = segment(&pts, p - 0.08, p);
            f.polyline(window, &seg, width + 1.0, hex(PULSE, 0.95));
            if let Some(&(hx, hy)) = seg.last() {
                f.blob(window, hx, hy, width + 2.0, hex(SPARK, 0.8), 6.0);
            }
        }
    }
}

/// The card's edge, as a closed path from the top left, clockwise.
fn edge(f: &Frame) -> Vec<(f32, f32)> {
    let (x, y, w, h) = f.card();
    vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]
}

/// Current runs round the card: the edge lights up, then a bright spot
/// keeps circling.
fn ring(f: &Frame, window: &mut Window) {
    let pts = edge(f);
    let k = f.span(0.0, 600.0);
    f.polyline(window, &partial(&pts, k), 2.5, hex(SPARK, 1.0));
    if f.t > 600.0 {
        let p = ((f.t - 600.0) % 900.0) / 900.0;
        let seg = segment(&pts, p, (p + 0.1).min(1.0));
        f.polyline(window, &seg, 3.5, hex(PULSE, 1.0));
        if let Some(&(hx, hy)) = seg.last() {
            f.blob(window, hx, hy, 5.0, hex(PULSE, 0.9), 8.0);
        }
    }
}

fn card(f: &Frame, window: &mut Window, cx: &mut App) {
    let (x, y, w, h) = f.card();
    let ui = f.theme.ui_font.clone();
    f.soft(
        window,
        x,
        y + 16.0,
        w,
        h,
        8.0,
        hex(0x000000, 0.45),
        30.0,
        0.0,
    );
    f.rounded(
        window,
        x,
        y,
        w,
        h,
        8.0,
        hex(CARD, 1.0),
        Some((1.0, hex(BORDER, 1.0))),
    );
    f.text(
        window,
        cx,
        "Unlock",
        x + 28.0,
        y + 26.0,
        20.0,
        hex(TEXT, 1.0),
        &ui,
        FontWeight::BOLD,
    );
    f.text(
        window,
        cx,
        "Master password",
        x + 28.0,
        y + 70.0,
        12.0,
        hex(MUTED, 1.0),
        &ui,
        FontWeight::NORMAL,
    );
    f.rounded(
        window,
        x + 28.0,
        y + 92.0,
        w - 56.0,
        36.0,
        6.0,
        hex(BOARD, 1.0),
        Some((1.0, hex(BORDER, 1.0))),
    );
    let (bx, by, bw, bh) = (x + 28.0, y + 156.0, w - 56.0, 40.0);
    f.rounded(
        window,
        bx,
        by,
        bw,
        bh,
        6.0,
        linear_gradient(
            180.0,
            linear_color_stop(hex(GOLD, 1.0), 0.0),
            linear_color_stop(hex(COPPER_LIGHT, 1.0), 1.0),
        ),
        None,
    );
    let label = "Charging\u{2026}";
    let lw = f.text_width(window, label, 15.0, &ui);
    f.text(
        window,
        cx,
        label,
        bx + (bw - lw) / 2.0,
        by + 10.0,
        15.0,
        hex(INK, 1.0),
        &ui,
        FontWeight::BOLD,
    );
}

/// The polished copper sheet: sweeps in skewed from the left with a glint,
/// then slides on to the right and fades.
fn sheet(f: &Frame, window: &mut Window) {
    let (w, h) = (f.w(), f.h());
    let plate = f.phase(S, "plate");
    let lift = f.phase(S, "lift");
    if plate <= 0.0 {
        return;
    }
    let sw = 1.4 * w;
    let mut left = -0.2 * w;
    let mut a = 1.0;
    if lift > 0.0 {
        let k = bezier(0.5, 0.0, 0.3, 1.0, lift);
        left += 0.3 * sw * k;
        a = 1.0 - k;
    } else {
        left += -1.2 * sw * (1.0 - bezier(0.6, 0.0, 0.2, 1.0, plate));
    }
    if a <= 0.0 {
        return;
    }
    // skewX(-18deg) about the centre: the top leans right.
    let lean = (18.0_f32).to_radians().tan() * h / 2.0;
    let quad = |x0: f32, x1: f32| -> [(f32, f32); 4] {
        [
            (left + x0 + lean, 0.0),
            (left + x1 + lean, 0.0),
            (left + x1 - lean, h),
            (left + x0 - lean, h),
        ]
    };
    for pair in SHEET.windows(2) {
        let (c0, p0) = pair[0];
        let (c1, p1) = pair[1];
        // A pixel of overlap hides the seams between bands.
        let band = quad(sw * p0 - 1.0, sw * p1 + 1.0);
        f.polygon(
            window,
            &band,
            linear_gradient(
                90.0,
                linear_color_stop(hex(c0, a), 0.0),
                linear_color_stop(hex(c1, a), 1.0),
            ),
        );
    }
    // Brushed lines across the plate.
    for i in 0..14 {
        let y = (i as f32 + 0.5) * h / 14.0;
        let shift = lean * (1.0 - 2.0 * y / h);
        f.fill(window, left + shift, y, sw, 1.0, hex(0xffffff, 0.035 * a));
    }
    // The glint sweeps across the sheet.
    let g = f.span(1650.0 + 300.0, 1000.0);
    if g > 0.0 && g < 1.0 {
        let gx = lerp(-0.6, 1.6, ease_glint(g)) * sw * 0.5;
        let gw = 0.12 * w;
        let glow: Hsla = hex(0xfff3e0, 0.55 * a);
        let clear = alpha(glow, 0.0);
        let half_l = quad(gx, gx + gw / 2.0);
        let half_r = quad(gx + gw / 2.0, gx + gw);
        f.polygon(
            window,
            &half_l,
            linear_gradient(
                90.0,
                linear_color_stop(clear, 0.0),
                linear_color_stop(glow, 1.0),
            ),
        );
        f.polygon(
            window,
            &half_r,
            linear_gradient(
                90.0,
                linear_color_stop(glow, 0.0),
                linear_color_stop(clear, 1.0),
            ),
        );
    }
}

fn ease_glint(t: f32) -> f32 {
    bezier(0.42, 0.0, 0.58, 1.0, t)
}
