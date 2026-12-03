// SPDX-License-Identifier: GPL-3.0-or-later
//! Molten pour (the default, mock-up "Forge"): the unlock card heats from
//! copper to white-hot and melts; a molten front pours down the window,
//! revealing the Dashboard, which glows orange and cools to its colours.
//! Generic: the card and the veil use the current skin's tokens.

use gpui::{App, Window, linear_color_stop, linear_gradient};
use opnterm_skin::UnlockStyle;

use super::{
    CardLook, Frame, alpha, bezier, card_contents, card_frame, clipped, ease_in, ease_out, hex,
    lerp, mix, rnd,
};

const S: UnlockStyle = UnlockStyle::MoltenPour;
/// The front's height.
const FRONT: f32 = 40.0;

pub(super) fn paint(f: &Frame, window: &mut Window, cx: &mut App) {
    let (w, h) = (f.w(), f.h());
    let ember = f.theme.color_or("ember", hex(0xff5a36, 1.0));
    let white_hot = hex(0xffd9a0, 1.0);
    let heat = ease_in(f.phase(S, "heat"));
    let melt = ease_in(f.phase(S, "melt"));
    let pour = bezier(0.5, 0.0, 0.3, 1.0, f.phase(S, "pour"));
    let cool = ease_out(f.phase(S, "cool"));
    let front_y = lerp(-FRONT, h, pour);

    // Above the front: the Dashboard, still glowing; it cools from the top
    // (poured first) to the front.
    if f.t >= 1500.0 && front_y > 0.0 {
        // Both ends reach nothing as the animation ends.
        let top = alpha(ember, 0.5 * (1.0 - cool).powf(1.5));
        let near = alpha(mix(ember, white_hot, 0.3), 0.75 * (1.0 - cool).powf(0.6));
        f.fill(
            window,
            0.0,
            0.0,
            w,
            front_y.min(h),
            linear_gradient(
                180.0,
                linear_color_stop(top, 0.0),
                linear_color_stop(near, 1.0),
            ),
        );
    }

    // Below the front: the unlock screen as it was (veil and card).
    let below = (front_y + FRONT * 0.5).max(0.0);
    clipped(f, window, 0.0, below, w, h - below, |window| {
        f.fill(window, 0.0, 0.0, w, h, hex(0x000000, 0.5));
        let card = f.card();
        let (x, y, cw, ch) = card;
        // The glow grows from ember to white-hot.
        let glow = if heat < 0.6 {
            alpha(ember, 0.55 * heat / 0.6)
        } else {
            mix(alpha(ember, 0.55), hex(0xffaa5a, 0.8), (heat - 0.6) / 0.4)
        };
        let blur = lerp(0.0, 120.0, heat);
        f.soft(
            window,
            x,
            y,
            cw,
            ch,
            14.0,
            glow,
            blur,
            lerp(0.0, 30.0, heat),
        );
        let mut look = CardLook::from_theme(f.theme);
        look.border = if heat < 0.6 {
            mix(look.border, ember, heat / 0.6)
        } else {
            mix(ember, white_hot, (heat - 0.6) / 0.4)
        };
        look.bg = mix(look.bg, hex(0x5a2a18, 1.0), heat);
        card_frame(f, window, card, &look);
        // The contents brighten, sink and squash as they melt.
        let mut inner = CardLook::from_theme(f.theme);
        inner.text = mix(inner.text, white_hot, melt);
        inner.accent = mix(inner.accent, white_hot, melt);
        inner.border = mix(inner.border, ember, heat);
        card_contents(f, window, cx, card, &inner, 1.0 - melt, 40.0 * melt * melt);
        // Melted drops run off the card's lower edge.
        if melt > 0.0 {
            for i in 0..9 {
                let fi = i as f32;
                let dx = x + 24.0 + fi * (cw - 48.0) / 8.0 + rnd(fi, 12.9898, 10.0);
                let len = melt * (16.0 + rnd(fi, 78.233, 46.0));
                let dw = 5.0 + rnd(fi, 4.1, 5.0);
                let c = mix(ember, white_hot, 0.5 + 0.5 * melt);
                f.rounded(window, dx, y + ch - 4.0, dw, len + 4.0, dw / 2.0, c, None);
                f.circle(window, dx + dw / 2.0, y + ch + len, dw * 0.7, c);
            }
        }
    });

    // The molten front: white-hot over orange, with drips hanging below.
    if (1500.0..2600.0).contains(&f.t) {
        let fade = if pour > 0.9 { (1.0 - pour) / 0.1 } else { 1.0 };
        let y = front_y;
        f.soft(
            window,
            0.0,
            y,
            w,
            FRONT,
            0.0,
            hex(0xff8c3c, 0.6 * fade),
            60.0,
            20.0,
        );
        let band = |window: &mut Window, y0: f32, hh: f32, a: gpui::Hsla, b: gpui::Hsla| {
            f.fill(
                window,
                0.0,
                y0,
                w,
                hh,
                linear_gradient(180.0, linear_color_stop(a, 0.0), linear_color_stop(b, 1.0)),
            );
        };
        band(window, y, 22.0, hex(0xfff0c8, 0.0), hex(0xfff3d6, fade));
        band(
            window,
            y + 22.0,
            6.0,
            hex(0xfff3d6, fade),
            hex(0xffb36b, fade),
        );
        band(
            window,
            y + 28.0,
            6.0,
            hex(0xffb36b, fade),
            alpha(ember, fade),
        );
        band(window, y + 34.0, 6.0, alpha(ember, fade), alpha(ember, 0.0));
        // Drips of the front, swaying a little.
        for i in 0..18 {
            let fi = i as f32;
            let dx = (fi + 0.5) * w / 18.0 + rnd(fi, 12.9898, 30.0) - 15.0;
            let wobble = ((f.t / 180.0) + fi).sin() * 0.5 + 0.5;
            let len = 8.0 + rnd(fi, 78.233, 26.0) * (0.6 + 0.4 * wobble);
            let dw = 8.0 + rnd(fi, 3.7, 10.0);
            let c = alpha(mix(ember, hex(0xffb36b, 1.0), 0.4), fade);
            f.rounded(window, dx, y + 26.0, dw, len + 8.0, dw / 2.0, c, None);
            f.circle(window, dx + dw / 2.0, y + 32.0 + len, dw * 0.62, c);
        }
    }
}
