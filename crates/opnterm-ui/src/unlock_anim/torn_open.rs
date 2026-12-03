// SPDX-License-Identifier: GPL-3.0-or-later
//! Torn open (mock-up "Main"): the unlock screen closes to a boot screen
//! whose card prints the real steps ("Unlocking vault", "Loading 14
//! hosts", "Syncing with …" for a server workspace); then a jagged copper
//! seam splits the window and the two halves peel apart with sparks,
//! uncovering the Dashboard. Generic: drawn in the current skin's tokens.

use gpui::{App, FontWeight, Hsla, Window, linear_color_stop, linear_gradient};
use opnterm_skin::UnlockStyle;

use super::{
    CardLook, Frame, alpha, bezier, card_contents, card_frame, clipped, ease_out, hex, mix, rotate,
};

const S: UnlockStyle = UnlockStyle::TornOpen;

/// The seam, as (x %, y %) from the top: the mock-up's jagged line.
const SEAM: [(f32, f32); 13] = [
    (52.0, 0.0),
    (49.0, 9.0),
    (53.0, 18.0),
    (48.0, 27.0),
    (52.0, 36.0),
    (47.0, 46.0),
    (53.0, 55.0),
    (49.0, 64.0),
    (54.0, 73.0),
    (48.0, 82.0),
    (52.0, 91.0),
    (50.0, 100.0),
    (50.0, 100.0),
];

pub(super) fn paint(f: &Frame, window: &mut Window, cx: &mut App) {
    let (w, h) = (f.w(), f.h());
    let t = f.theme;
    let ember = t.color_or("ember", t.danger);
    let patina = t.color_or("patina", t.success);
    let seam: Vec<(f32, f32)> = SEAM[..12]
        .iter()
        .map(|(x, y)| (x / 100.0 * w, y / 100.0 * h))
        .collect();
    // The dimmed unlock screen closes to an opaque boot screen.
    let close = ease_out(f.span(0.0, 300.0));
    let veil = hex(0x000000, 0.5);
    let left_bg = mix(veil, t.bg, close);
    let right_bg = mix(veil, t.bg_sidebar, close);
    let tear = bezier(0.7, 0.0, 0.2, 1.0, f.phase(S, "tear"));
    let gone = 1.0 - tear;
    let shift = 0.62 * w * tear;
    let turn = 2.0 * tear;

    // The halves.
    let mut left = vec![(0.0, 0.0)];
    left.extend(seam.iter().copied());
    left.push((0.0, h));
    let mut right = vec![(w, 0.0)];
    right.extend(seam.iter().copied());
    right.push((w, h));
    let place = |pts: &[(f32, f32)], dx: f32, deg: f32, cxp: f32| -> Vec<(f32, f32)> {
        pts.iter()
            .map(|&p| {
                let r = rotate(p, (cxp, h / 2.0), deg);
                (r.0 + dx, r.1)
            })
            .collect()
    };
    f.polygon(
        window,
        &place(&left, -shift, -turn, w * 0.25),
        alpha(left_bg, gone),
    );
    f.polygon(
        window,
        &place(&right, shift, turn, w * 0.75),
        alpha(right_bg, gone),
    );

    // The left half's dot grid.
    if close > 0.0 && gone > 0.0 {
        let dot = alpha(t.border, 0.55 * close * gone);
        let mut y = 13.0;
        while y < h {
            let edge = w * 0.47;
            let mut x = 13.0;
            while x < edge {
                f.fill(window, x - shift, y, 1.5, 1.5, dot);
                x += 26.0;
            }
            y += 26.0;
        }
    }

    // The card, split down the middle with the halves.
    let card = f.card();
    let (x, y, cw, ch) = card;
    let look = CardLook::from_theme(t);
    for (side, dx) in [(0.0, -shift), (w / 2.0, shift)] {
        clipped(f, window, side + dx, 0.0, w / 2.0, h, |window| {
            let moved = (x + dx, y, cw, ch);
            let mut l = CardLook::from_theme(t);
            l.bg = alpha(l.bg, gone);
            l.border = alpha(l.border, gone);
            if gone > 0.0 {
                card_frame(f, window, moved, &l);
            }
            // The dialog's form gives way to the boot lines.
            card_contents(f, window, cx, moved, &look, 1.0 - f.span(0.0, 200.0), 0.0);
            boot_lines(f, window, cx, moved, ember, patina, gone);
        });
    }

    // The seam: a glowing line that flares and widens, then fades.
    let s = f.phase(S, "seam");
    if s > 0.0 && s < 1.0 {
        let op = if s < 0.3 {
            s / 0.3
        } else {
            (1.0 - (s - 0.3) / 0.7).powi(2)
        };
        let reach = (s / 0.3).min(1.0);
        let width = 4.0 * (1.0 + 4.0 * ease_out(s));
        f.soft(
            window,
            w / 2.0 - 2.0,
            h / 2.0 * (1.0 - reach),
            4.0,
            h * reach,
            2.0,
            alpha(t.accent, 0.7 * op),
            24.0,
            6.0,
        );
        let half = seam.len() / 2;
        let clip_top = h / 2.0 * (1.0 - reach);
        clipped(f, window, 0.0, clip_top, w, h * reach, |window| {
            f.polyline(
                window,
                &seam[..=half],
                width,
                linear_gradient(
                    180.0,
                    linear_color_stop(alpha(ember, op), 0.0),
                    linear_color_stop(alpha(t.accent, op), 1.0),
                ),
            );
            f.polyline(
                window,
                &seam[half..],
                width,
                linear_gradient(
                    180.0,
                    linear_color_stop(alpha(t.accent, op), 0.0),
                    linear_color_stop(alpha(patina, op), 1.0),
                ),
            );
        });
    }

    // Sparks thrown out along the seam.
    if f.t >= 1500.0 {
        for i in 0..22 {
            let delay = (i % 6) as f32 * 40.0;
            let k = f.span(1500.0 + delay, 800.0);
            if k <= 0.0 || k >= 1.0 {
                continue;
            }
            let e = ease_out(k);
            let top = (8 + (i * 41) % 84) as f32 / 100.0 * h;
            let dir = if i % 2 == 1 { 1.0 } else { -1.0 };
            let dx = dir * (40.0 + ((i * 37) % 140) as f32) * (w / 1440.0).max(0.6);
            let dy = ((i * 53) % 120) as f32 - 60.0;
            let c: Hsla = match i % 3 {
                0 => patina,
                1 => ember,
                _ => t.accent,
            };
            let (sx, sy) = (w / 2.0 + dx * e, top + dy * e);
            let (px0, py0) = (w / 2.0 + dx * (e * 0.7), top + dy * (e * 0.7));
            f.polyline(
                window,
                &[(px0, py0), (sx, sy)],
                1.5,
                alpha(c, (1.0 - k) * 0.6),
            );
            f.blob(window, sx, sy, 3.0, alpha(c, 1.0 - k), 4.0);
            f.circle(window, sx, sy, 2.0, alpha(c, 1.0 - k));
        }
    }
}

/// "› Unlocking vault ok" lines, one every 230 ms, then a blinking caret.
fn boot_lines(
    f: &Frame,
    window: &mut Window,
    cx: &mut App,
    (x, y, _w, _h): (f32, f32, f32, f32),
    ember: Hsla,
    patina: Hsla,
    a: f32,
) {
    if a <= 0.0 {
        return;
    }
    let t = f.theme;
    let mono = t.mono_font.clone();
    let lines = f.info.lines();
    let mut shown = 0;
    for (i, (text, status)) in lines.iter().enumerate() {
        let k = f.span(180.0 + i as f32 * 230.0, 280.0);
        if k <= 0.0 {
            break;
        }
        shown = i + 1;
        let ly = y + 26.0 + i as f32 * 26.0;
        let lx = x + 24.0 - 6.0 * (1.0 - k);
        let aa = a * k;
        f.text(
            window,
            cx,
            "\u{203a}",
            lx,
            ly,
            13.0,
            alpha(t.accent, aa),
            &mono,
            FontWeight::NORMAL,
        );
        f.text(
            window,
            cx,
            text.clone(),
            lx + 16.0,
            ly,
            13.0,
            alpha(t.text, aa),
            &mono,
            FontWeight::NORMAL,
        );
        let tw = f.text_width(window, text, 13.0, &mono);
        f.text(
            window,
            cx,
            *status,
            lx + 16.0 + tw + 10.0,
            ly,
            13.0,
            alpha(patina, aa),
            &mono,
            FontWeight::NORMAL,
        );
    }
    // The caret blinks once a second.
    if f.t >= 180.0 && (f.t % 1000.0) < 500.0 {
        let cy = y + 26.0 + shown as f32 * 26.0 + 2.0;
        f.fill(
            window,
            x + 24.0,
            cy,
            8.0,
            15.0,
            alpha(mix(t.accent, ember, 0.2), a),
        );
    }
}
