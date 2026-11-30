// SPDX-License-Identifier: GPL-3.0-or-later
//! Decorations for the skins' variant slots (mockups `Steampunk.dc.html`
//! and `Cursed.dc.html`): window frame, title, section headers, status
//! dots, terminal frame and snippet cards. Default variants draw nothing
//! extra, so the plain skins look exactly as before.
//!
//! GPUI 0.2.2 has two-stop linear gradients and drop shadows but no radial
//! gradients, inset shadows or rotation: glows are drop shadows, rivets are
//! small gradient circles, and index cards are not tilted.

use gpui::{
    AnyElement, BoxShadow, Div, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled,
    div, linear_color_stop, linear_gradient, point, px,
};
use opnterm_skin::{
    CardStyle, DotStyle, FrameStyle, SectionHeaderStyle, TerminalFrame, TitleStyle,
};

use crate::theme::Theme;

/// The skin's brass colours (light, mid, dark), falling back to the accent.
pub fn brass(theme: &Theme) -> (Hsla, Hsla, Hsla) {
    (
        theme.color_or("brass.light", theme.accent),
        theme.color_or("brass", theme.accent),
        theme.color_or("brass.dark", theme.border),
    )
}

/// The Cursed skin's blood colours (bright, dark).
pub fn blood(theme: &Theme) -> (Hsla, Hsla) {
    (
        theme.color_or("blood", theme.accent),
        theme.color_or("blood.dark", theme.danger_bg),
    )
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

/// Wraps the whole window in the skin's frame: a brass border for Brass,
/// nothing for the others (Drips draws under the title bar instead).
pub fn window_frame(content: impl IntoElement, theme: &Theme) -> Div {
    match theme.variants.frame {
        FrameStyle::Brass => {
            let (light, _, dark) = brass(theme);
            div()
                .size_full()
                .p(px(3.0))
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(light, 0.0),
                    linear_color_stop(dark, 1.0),
                ))
                .child(div().size_full().overflow_hidden().child(content))
        }
        FrameStyle::None | FrameStyle::Drips => div().size_full().child(content),
    }
}

/// The blood line with drips under the title bar (Drips frame).
pub fn drips(theme: &Theme) -> Option<AnyElement> {
    if theme.variants.frame != FrameStyle::Drips {
        return None;
    }
    let (bright, dark) = blood(theme);
    // Fixed positions and lengths, so the drips stay put between frames.
    const DRIPS: [(f32, f32, f32); 9] = [
        (0.06, 9.0, 4.0),
        (0.14, 16.0, 5.0),
        (0.27, 7.0, 3.0),
        (0.38, 12.0, 4.0),
        (0.52, 20.0, 5.0),
        (0.63, 8.0, 3.0),
        (0.74, 14.0, 4.0),
        (0.86, 10.0, 4.0),
        (0.95, 18.0, 5.0),
    ];
    let mut line = div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(crate::theme::metrics::TITLEBAR_HEIGHT - 1.0))
        .h(px(2.0))
        .bg(bright);
    for (x, len, w) in DRIPS {
        line = line.child(
            div()
                .absolute()
                .left(gpui::relative(x))
                .top(px(1.0))
                .w(px(w))
                .h(px(len))
                .rounded_b_full()
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(bright, 0.0),
                    linear_color_stop(dark, 1.0),
                )),
        );
    }
    Some(line.into_any_element())
}

/// The app name in the title bar, drawn for decorated skins (`None` for the
/// plain title, which shows nothing extra).
pub fn title(theme: &Theme) -> Option<Div> {
    match theme.variants.title {
        TitleStyle::Plain => None,
        TitleStyle::Nameplate => {
            let (light, mid, _) = brass(theme);
            let gear = || div().text_color(mid).text_size(px(15.0)).child("\u{2699}");
            Some(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(gear())
                    .child(
                        div()
                            .font_family(theme.display_font.clone())
                            .text_size(px(15.0))
                            .text_color(light)
                            .child("O P N T E R M"),
                    )
                    .child(gear()),
            )
        }
        TitleStyle::Blackletter => {
            let skull = || {
                div()
                    .text_color(theme.text)
                    .text_size(px(14.0))
                    .child("\u{2620}")
            };
            Some(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(skull())
                    .child(
                        div()
                            .font_family(theme.display_font.clone())
                            .text_size(px(22.0))
                            .text_color(theme.text)
                            .child("OpnTerm"),
                    )
                    .child(skull()),
            )
        }
    }
}

/// A sidebar section heading ("LOCAL", "Home"), in the skin's style.
pub fn section_header(text: &str, theme: &Theme) -> AnyElement {
    match theme.variants.section_header {
        SectionHeaderStyle::Label => div()
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(text.to_uppercase())
            .into_any_element(),
        SectionHeaderStyle::Plaque => {
            let (light, mid, dark) = brass(theme);
            // A plate as wide as its text, not the whole row.
            let plate = div()
                .flex_none()
                .px(px(8.0))
                .py(px(1.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(dark)
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(light, 0.0),
                    linear_color_stop(mid, 1.0),
                ))
                .font_family(theme.display_font.clone())
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.accent_text)
                .child(text.to_uppercase());
            div().flex().child(plate).into_any_element()
        }
        SectionHeaderStyle::Blackletter => div()
            .font_family(theme.display_font.clone())
            .text_size(px(19.0))
            .text_color(theme.text)
            .child(text.to_string())
            .into_any_element(),
    }
}

/// A connection-status dot in `color` (tabs, host rows).
pub fn status_dot(color: Hsla, size: f32, theme: &Theme) -> Div {
    match theme.variants.status_dot {
        DotStyle::Dot => div()
            .flex_shrink_0()
            .size(px(size))
            .rounded_full()
            .bg(color),
        DotStyle::Bulb => {
            let (light, _, _) = brass(theme);
            div()
                .flex_shrink_0()
                .size(px(size + 2.0))
                .rounded_full()
                .bg(linear_gradient(
                    160.0,
                    linear_color_stop(light, 0.0),
                    linear_color_stop(color, 0.7),
                ))
                .shadow(glow(color.opacity(0.8), 6.0))
        }
        DotStyle::Candle => div()
            .flex_shrink_0()
            .w(px(size - 1.0))
            .h(px(size + 4.0))
            .rounded_t_full()
            .rounded_b(px(size))
            .bg(linear_gradient(
                180.0,
                linear_color_stop(theme.color_or("ember", color), 0.0),
                linear_color_stop(color, 1.0),
            ))
            .shadow(glow(theme.color_or("glow", color).opacity(0.7), 5.0)),
    }
}

fn rivet(theme: &Theme) -> Div {
    let (light, _, dark) = brass(theme);
    div()
        .absolute()
        .size(px(7.0))
        .rounded_full()
        .bg(linear_gradient(
            135.0,
            linear_color_stop(light, 0.0),
            linear_color_stop(dark, 1.0),
        ))
}

/// The border around a terminal: a riveted brass bezel (Porthole) or a
/// dark mirror with a red glow (Mirror).
pub fn terminal_frame(content: AnyElement, theme: &Theme) -> AnyElement {
    match theme.variants.terminal_frame {
        TerminalFrame::None => content,
        TerminalFrame::Porthole => {
            let (light, _, dark) = brass(theme);
            div()
                .size_full()
                .p(px(10.0))
                .child(
                    div()
                        .relative()
                        .size_full()
                        .p(px(4.0))
                        .rounded(px(6.0))
                        .bg(linear_gradient(
                            135.0,
                            linear_color_stop(light, 0.0),
                            linear_color_stop(dark, 1.0),
                        ))
                        .shadow(glow(gpui::black().opacity(0.6), 10.0))
                        .child(
                            div()
                                .size_full()
                                .rounded(px(3.0))
                                .overflow_hidden()
                                .flex()
                                .child(content),
                        )
                        .child(rivet(theme).top(px(-1.0)).left(px(-1.0)))
                        .child(rivet(theme).top(px(-1.0)).right(px(-1.0)))
                        .child(rivet(theme).bottom(px(-1.0)).left(px(-1.0)))
                        .child(rivet(theme).bottom(px(-1.0)).right(px(-1.0))),
                )
                .into_any_element()
        }
        TerminalFrame::Mirror => {
            let (bright, _) = blood(theme);
            div()
                .size_full()
                .p(px(10.0))
                .child(
                    div()
                        .size_full()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(bright.opacity(0.55))
                        .shadow(glow(bright.opacity(0.35), 14.0))
                        .overflow_hidden()
                        .flex()
                        .child(content),
                )
                .into_any_element()
        }
    }
}

/// The colours of a snippet card: background, title and body text, border.
pub struct CardColors {
    pub bg: Hsla,
    pub title: Hsla,
    pub body: Hsla,
    pub border: Hsla,
}

pub fn card_colors(theme: &Theme) -> CardColors {
    match theme.variants.card {
        CardStyle::Card => CardColors {
            bg: theme.bg_panel,
            title: theme.text,
            body: theme.text_muted,
            border: theme.border,
        },
        CardStyle::IndexCard => {
            let ink = theme.color_or("parchment.text", theme.accent_text);
            CardColors {
                bg: theme.color_or("parchment", theme.text),
                title: ink,
                body: ink.opacity(0.8),
                border: theme.color_or("brass.dark", theme.border),
            }
        }
        CardStyle::Slab => CardColors {
            bg: theme.bg_panel,
            title: theme.text,
            body: theme.text_muted,
            border: theme.border,
        },
    }
}

/// A snippet card's frame, with ruled lines on index cards.
pub fn card(theme: &Theme) -> Div {
    let c = card_colors(theme);
    let base = div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(10.0))
        .rounded(theme.radius)
        .bg(c.bg)
        .border_1()
        .border_color(c.border)
        .text_color(c.title);
    match theme.variants.card {
        CardStyle::Card => base,
        CardStyle::IndexCard => {
            let rule = theme.color_or("brass", theme.border).opacity(0.25);
            let mut b = base
                .rounded(px(2.0))
                .shadow(glow(gpui::black().opacity(0.5), 6.0));
            for i in 0..4 {
                b = b.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(30.0 + 18.0 * i as f32))
                        .h(px(1.0))
                        .bg(rule),
                );
            }
            b
        }
        CardStyle::Slab => base.rounded(px(3.0)).bg(linear_gradient(
            180.0,
            linear_color_stop(theme.bg_panel, 0.0),
            linear_color_stop(theme.bg, 1.0),
        )),
    }
}

/// The send button on a snippet card: a wax seal in Seal skins.
pub fn send_button_label(theme: &Theme) -> SharedString {
    theme.strings.get("send", false).to_string().into()
}
