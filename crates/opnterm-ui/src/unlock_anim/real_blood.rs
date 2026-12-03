// SPDX-License-Identifier: GPL-3.0-or-later
//! Real blood (Cursed, mock-up "Cursed2"): the screen darkens and a
//! heartbeat line runs; drips run down from a pool at the top and merge,
//! heavy drops fall; a thick sheet floods down over everything; then it
//! drains off the bottom, uncovering the Dashboard and leaving streaks
//! that fade. Drawn in the Cursed skin's own palette.
//!
//! The liquid look is faked cheaply: overlapping capsules and circles of
//! one colour (so they merge), a side-lit gradient, a darker soft rim and
//! a glossy highlight; no per-pixel work.

use gpui::{
    App, BoxShadow, Corners, FontWeight, Hsla, PathBuilder, Window, linear_color_stop,
    linear_gradient, point, px,
};
use opnterm_skin::UnlockStyle;

use super::{Frame, alpha, bezier, ease_in, ease_out, hex, lerp, mix, partial, rnd};

const S: UnlockStyle = UnlockStyle::RealBlood;
const SEED: f32 = 78.233;

// The Cursed skin's colours.
const BLOOD: u32 = 0xc41e2a;
const BLOOD_DARK: u32 = 0x6a060e;
const CLOT: u32 = 0x2a0004;
const GLOSS: u32 = 0xffe0e0;
const NIGHT: u32 = 0x070304;
const PANEL: u32 = 0x140a0c;
const BORDER: u32 = 0x3a1418;
const TEXT: u32 = 0xe8dccb;
const MUTED: u32 = 0xa8908a;

/// The mock-up's timings, sped up to fit the 3.5 s limit.
const PACE: f32 = 0.8;

pub(super) fn paint(f: &Frame, window: &mut Window, cx: &mut App) {
    let (w, h) = (f.w(), f.h());
    let sx = w / 1440.0;
    let sy = h / 900.0;
    let drain = f.phase(S, "drain");

    if f.t < 2150.0 {
        // The room darkens, red at the edges.
        let close = ease_out(f.span(0.0, 300.0));
        f.fill(
            window,
            0.0,
            0.0,
            w,
            h,
            mix(hex(0x000000, 0.5), hex(NIGHT, 0.9), close),
        );
        let dark = ease_in(f.span(0.0, 1300.0 * PACE));
        window.paint_inset_shadows(
            f.rect(0.0, 0.0, w, h),
            Corners::all(px(0.0)),
            &[BoxShadow {
                color: hex(0x280004, 0.95 * dark),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(260.0 * sx.min(sy).max(0.5)),
                spread_radius: px(120.0 * sx.min(sy).max(0.5)),
                inset: true,
            }],
        );
        card(f, window, cx, close);
        heartbeat(f, window, h * 0.62);
        pool(f, window, sx);
        // Drips from the pool.
        for i in 0..24 {
            let d = Drip::new(i, sx, sy);
            let k = f.span(d.delay, d.dur);
            if k <= 0.0 {
                continue;
            }
            let len = d.len * bezier(0.7, 0.0, 0.9, 0.55, k);
            column(f, window, d.x, -6.0, d.w, len + 6.0);
            bulb(f, window, d.x + d.w / 2.0, len, d.w * 0.72);
        }
        // Heavy drops fall from some of them.
        for i in 0..8 {
            let k = i * 3 + 1;
            let d = Drip::new(k, sx, sy);
            let delay =
                (900.0 + rnd(k as f32 + 7.0, SEED, 600.0) + rnd(k as f32 + 9.0, SEED, 350.0)
                    - 50.0)
                    * PACE;
            let p = f.span(delay, 750.0 * PACE);
            if p <= 0.0 || p >= 1.0 {
                continue;
            }
            let y = d.len + 1000.0 * sy * bezier(0.45, 0.0, 1.0, 1.0, p);
            let r = d.w * 0.55;
            let stretch = lerp(1.0, 1.4, p);
            drop_shape(f, window, d.x + d.w / 2.0, y, r, r * stretch);
        }
        // The flood: wide sheets pour down and cover everything.
        if f.t >= 1250.0 {
            for i in 0..19 {
                let fi = i as f32;
                let sw = (120.0 + rnd(fi + 21.0, SEED, 70.0)) * sx.max(0.5);
                let x = (-40.0 + fi * 80.0) * sx;
                let len = (1000.0 + rnd(fi + 23.0, SEED, 160.0)) * sy;
                let dur = (750.0 + rnd(fi + 25.0, SEED, 200.0)) * PACE;
                let delay = 1250.0 + rnd(fi + 27.0, SEED, 150.0) * PACE;
                let k = f.span(delay, dur);
                if k <= 0.0 {
                    continue;
                }
                let l = len * bezier(0.7, 0.0, 0.9, 0.55, k);
                sheet(f, window, x, sw, l);
            }
        }
    }

    // The drain: the whole sheet slides off the bottom.
    if f.t >= 2150.0 {
        let y0 = 1180.0 * sy * bezier(0.55, 0.0, 0.75, 0.45, drain);
        let body = hex(BLOOD_DARK, 1.0);
        f.soft(
            window,
            -40.0,
            30.0 + y0,
            w + 80.0,
            h + 300.0,
            0.0,
            hex(CLOT, 0.8),
            8.0,
            2.0,
        );
        f.fill(
            window,
            -40.0,
            30.0 + y0,
            w + 80.0,
            h + 300.0,
            linear_gradient(
                180.0,
                linear_color_stop(hex(0x9a1420, 1.0), 0.0),
                linear_color_stop(body, 0.35),
            ),
        );
        // Its ragged top edge.
        let n = (w / (58.0 * sx.max(0.7))).ceil() as usize + 1;
        for i in 0..n {
            let fi = i as f32;
            let r = 30.0 + rnd(fi + 33.0, SEED, 22.0);
            let cy = 30.0 + rnd(fi + 31.0, SEED, 16.0) + y0;
            f.circle(window, fi * 58.0 * sx.max(0.7), cy, r, hex(0x9a1420, 1.0));
            f.blob(
                window,
                fi * 58.0 * sx.max(0.7) - r * 0.3,
                cy - r * 0.45,
                r * 0.35,
                hex(GLOSS, 0.18),
                r * 0.25,
            );
        }
        // Streaks left behind, fading.
        let fade = 1.0 - f.span(2150.0 + 350.0 * PACE, 1300.0 * PACE);
        for i in 0..14 {
            let fi = i as f32;
            let sw = 12.0 + rnd(fi + 41.0, SEED, 8.0);
            let len = (60.0 + rnd(fi + 43.0, SEED, 240.0)) * sy;
            let x = (40.0 + fi * 102.0 + rnd(fi + 45.0, SEED, 40.0)) * sx;
            let c = hex(BLOOD, 0.75 * fade);
            f.rounded(window, x, -20.0, sw, len + 20.0, sw / 2.0, c, None);
            f.circle(window, x + sw / 2.0, len - 20.0, sw * 0.7, c);
            f.rounded(
                window,
                x + sw * 0.2,
                -20.0,
                sw * 0.22,
                len * 0.8,
                sw * 0.11,
                hex(GLOSS, 0.25 * fade),
                None,
            );
        }
    }
}

struct Drip {
    x: f32,
    w: f32,
    len: f32,
    dur: f32,
    delay: f32,
}

impl Drip {
    fn new(i: usize, sx: f32, sy: f32) -> Drip {
        let fi = i as f32;
        let w = (9.0 + rnd(fi + 2.0, SEED, 18.0)).round();
        Drip {
            x: (20.0 + fi * 59.0 + rnd(fi, SEED, 30.0)) * sx,
            w,
            len: (90.0 + rnd(fi + 5.0, SEED, 460.0)) * sy,
            dur: (900.0 + rnd(fi + 7.0, SEED, 600.0)) * PACE,
            delay: rnd(fi + 9.0, SEED, 350.0) * PACE,
        }
    }
}

/// A running column of blood: a dark soft rim, a side-lit body and a
/// glossy streak.
fn column(f: &Frame, window: &mut Window, x: f32, y: f32, w: f32, h: f32) {
    if h <= 0.0 {
        return;
    }
    f.soft(
        window,
        x - 1.0,
        y,
        w + 2.0,
        h + 2.0,
        w / 2.0,
        hex(CLOT, 0.7),
        3.0,
        0.5,
    );
    f.rounded(
        window,
        x,
        y,
        w,
        h,
        w / 2.0,
        linear_gradient(
            90.0,
            linear_color_stop(hex(0xb3141f, 1.0), 0.0),
            linear_color_stop(hex(0x5c040b, 1.0), 1.0),
        ),
        None,
    );
    f.rounded(
        window,
        x + w * 0.2,
        y,
        w * 0.22,
        h * 0.92,
        w * 0.11,
        hex(GLOSS, 0.3),
        None,
    );
}

/// One wide sheet of the flood: one flat colour so neighbours merge into a
/// single body, a darker soft front and a faint gloss.
fn sheet(f: &Frame, window: &mut Window, x: f32, w: f32, len: f32) {
    if len <= 0.0 {
        return;
    }
    let body = hex(0x8e0c16, 1.0);
    let r = w * 0.55;
    f.soft(
        window,
        x - 2.0,
        len - 2.0 * r,
        w + 4.0,
        2.0 * r + 6.0,
        r,
        hex(CLOT, 0.8),
        6.0,
        1.0,
    );
    f.fill(window, x, -20.0, w, len + 20.0 - r, body);
    f.rounded(
        window,
        x + w / 2.0 - r,
        len - 2.0 * r,
        2.0 * r,
        2.0 * r,
        r,
        body,
        None,
    );
    f.blob(
        window,
        x + w * 0.3,
        len - r * 1.2,
        r * 0.22,
        hex(GLOSS, 0.35),
        r * 0.15,
    );
    f.fill(
        window,
        x + w * 0.25,
        -20.0,
        w * 0.06,
        (len - r).max(0.0),
        hex(GLOSS, 0.06),
    );
}

/// The round end of a drip, heavier than its column.
fn bulb(f: &Frame, window: &mut Window, cx: f32, cy: f32, r: f32) {
    if r <= 0.0 {
        return;
    }
    f.blob(window, cx, cy + 1.0, r + 1.0, hex(CLOT, 0.7), 3.0);
    let body: Hsla = mix(hex(BLOOD, 1.0), hex(BLOOD_DARK, 1.0), 0.45);
    f.rounded(
        window,
        cx - r,
        cy - r,
        2.0 * r,
        2.0 * r,
        r,
        linear_gradient(
            135.0,
            linear_color_stop(hex(0xb3141f, 1.0), 0.0),
            linear_color_stop(body, 1.0),
        ),
        None,
    );
    f.blob(
        window,
        cx - r * 0.35,
        cy - r * 0.35,
        r * 0.28,
        hex(GLOSS, 0.55),
        r * 0.2,
    );
}

/// A falling drop, stretched as it speeds up.
fn drop_shape(f: &Frame, window: &mut Window, cx: f32, cy: f32, rx: f32, ry: f32) {
    f.rounded(
        window,
        cx - rx,
        cy - ry,
        2.0 * rx,
        2.0 * ry,
        rx,
        hex(0x9a1420, 1.0),
        None,
    );
    f.blob(
        window,
        cx - rx * 0.35,
        cy - ry * 0.4,
        rx * 0.3,
        hex(GLOSS, 0.5),
        rx * 0.2,
    );
}

/// The pool along the top edge, sliding in first.
fn pool(f: &Frame, window: &mut Window, sx: f32) {
    let w = f.w();
    let drop_in = -70.0 * (1.0 - ease_out(f.span(0.0, 300.0)));
    // The mock-up's wavy lower edge, right to left: (c1, c2, to).
    const EDGE: [[f32; 6]; 12] = [
        [1380.0, 14.0, 1370.0, 40.0, 1350.0, 40.0],
        [1330.0, 40.0, 1330.0, 16.0, 1250.0, 16.0],
        [1180.0, 16.0, 1170.0, 58.0, 1150.0, 58.0],
        [1130.0, 58.0, 1125.0, 18.0, 1010.0, 18.0],
        [900.0, 18.0, 890.0, 34.0, 870.0, 34.0],
        [850.0, 34.0, 845.0, 14.0, 700.0, 14.0],
        [560.0, 14.0, 550.0, 70.0, 528.0, 70.0],
        [506.0, 70.0, 500.0, 16.0, 380.0, 16.0],
        [280.0, 16.0, 270.0, 44.0, 250.0, 44.0],
        [230.0, 44.0, 225.0, 14.0, 120.0, 14.0],
        [60.0, 14.0, 55.0, 30.0, 40.0, 30.0],
        [25.0, 30.0, 20.0, 14.0, 0.0, 14.0],
    ];
    let pt = |x: f32, y: f32| f.p(x * sx, y + drop_in);
    let mut pb = PathBuilder::fill();
    pb.move_to(f.p(0.0, -80.0));
    pb.line_to(f.p(w, -80.0));
    pb.line_to(pt(1440.0, 14.0));
    for s in EDGE {
        pb.cubic_bezier_to(pt(s[4], s[5]), pt(s[0], s[1]), pt(s[2], s[3]));
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(
            path,
            linear_gradient(
                180.0,
                linear_color_stop(hex(BLOOD_DARK, 1.0), 0.0),
                linear_color_stop(hex(0x9a1420, 1.0), 1.0),
            ),
        );
    }
    // A gloss along it.
    f.fill(window, 0.0, 4.0 + drop_in, w, 3.0, hex(GLOSS, 0.12));
}

/// The heartbeat line, drawn across in 1.2 s.
fn heartbeat(f: &Frame, window: &mut Window, y: f32) {
    let w = f.w();
    let sx = w / 1440.0;
    const PTS: [(f32, f32); 17] = [
        (0.0, 60.0),
        (300.0, 60.0),
        (330.0, 60.0),
        (345.0, 20.0),
        (360.0, 100.0),
        (375.0, 60.0),
        (650.0, 60.0),
        (680.0, 60.0),
        (695.0, 10.0),
        (710.0, 110.0),
        (725.0, 60.0),
        (1000.0, 60.0),
        (1030.0, 60.0),
        (1045.0, 25.0),
        (1060.0, 95.0),
        (1075.0, 60.0),
        (1440.0, 60.0),
    ];
    let pts: Vec<(f32, f32)> = PTS.iter().map(|(x, yy)| (x * sx, y + yy - 60.0)).collect();
    let k = f.span(0.0, 1200.0 * PACE);
    let line = partial(&pts, k);
    f.polyline(window, &line, 2.0, hex(BLOOD, 0.7));
    if let Some(&(hx, hy)) = line.last()
        && k < 1.0
    {
        f.blob(window, hx, hy, 4.0, hex(0xff4a3d, 0.9), 6.0);
    }
}

/// The Cursed unlock card: dark stone, "It stirs…".
fn card(f: &Frame, window: &mut Window, cx: &mut App, a: f32) {
    let (x, y, w, h) = f.card();
    let display = if f.theme.display_font.is_empty() {
        f.theme.ui_font.clone()
    } else {
        f.theme.display_font.clone()
    };
    let ui = f.theme.ui_font.clone();
    f.soft(window, x, y, w, h, 4.0, hex(BLOOD, 0.25 * a), 40.0, 0.0);
    f.rounded(
        window,
        x,
        y,
        w,
        h,
        4.0,
        linear_gradient(
            180.0,
            linear_color_stop(hex(PANEL, 1.0), 0.0),
            linear_color_stop(hex(NIGHT, 1.0), 1.0),
        ),
        Some((1.0, hex(BORDER, 1.0))),
    );
    f.text(
        window,
        cx,
        "Enter",
        x + 28.0,
        y + 26.0,
        26.0,
        hex(TEXT, 1.0),
        &display,
        FontWeight::NORMAL,
    );
    f.text(
        window,
        cx,
        "Your heart quickens\u{2026}",
        x + 28.0,
        y + 70.0,
        14.0,
        hex(MUTED, 1.0),
        &ui,
        FontWeight::NORMAL,
    );
    f.rounded(
        window,
        x + 28.0,
        y + 110.0,
        w - 56.0,
        34.0,
        3.0,
        hex(0x060203, 1.0),
        Some((1.0, hex(BORDER, 1.0))),
    );
    let (bx, by, bw, bh) = (x + 28.0, y + 166.0, w - 56.0, 38.0);
    f.rounded(
        window,
        bx,
        by,
        bw,
        bh,
        3.0,
        alpha(hex(BLOOD, 1.0), 0.9),
        None,
    );
    let label = "It stirs\u{2026}";
    let lw = f.text_width(window, label, 15.0, &display);
    f.text(
        window,
        cx,
        label,
        bx + (bw - lw) / 2.0,
        by + 9.0,
        15.0,
        hex(0xfff1e8, 1.0),
        &display,
        FontWeight::NORMAL,
    );
}
