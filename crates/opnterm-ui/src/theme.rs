// SPDX-License-Identifier: GPL-3.0-or-later
//! Skin tokens converted to GPUI values, installed as a GPUI global.

use std::sync::Arc;

use gpui::{App, Global, Hsla, Pixels, SharedString, px};
use std::collections::BTreeMap;

use opnterm_skin::{Rgba, Skin, Slot, Strings, TabShape, Variants};

/// Fixed layout metrics taken from `docs/mockups/Main.dc.html`.
pub mod metrics {
    /// Height of the title bar.
    pub const TITLEBAR_HEIGHT: f32 = opnterm_core::main_layout::TITLE_BAR;
    /// Horizontal inset of the traffic lights inside the title bar.
    pub const TRAFFIC_LIGHT_INSET_X: f32 = 12.0;
    /// Width reserved for the three macOS traffic lights (3 x 12 px + 2 x 8 px gaps).
    pub const TRAFFIC_LIGHTS_WIDTH: f32 = 52.0;
    /// Height of a tab in the strip (in the 36 px tab row).
    pub const TAB_HEIGHT: f32 = 30.0;
    /// A tab never shrinks below this width.
    pub const TAB_MIN_WIDTH: f32 = 72.0;
    pub const TAB_MAX_WIDTH: f32 = 220.0;
    /// Horizontal padding inside a tab.
    pub const TAB_PADDING_X: f32 = 14.0;
    /// Gap between tabs, and between a tab's contents.
    pub const TAB_GAP: f32 = 2.0;
    pub const TAB_INNER_GAP: f32 = 8.0;
    /// Padding at either end of the tab strip.
    pub const TAB_STRIP_PADDING_X: f32 = 8.0;
    /// Diameter of a tab's status dot.
    pub const STATUS_DOT: f32 = 7.0;
    /// Width of a split divider.
    pub const DIVIDER: f32 = 1.0;
    /// Padding around the terminal grid (mockup: 14 px 18 px).
    pub const TERMINAL_PADDING_X: f32 = 18.0;
    pub const TERMINAL_PADDING_Y: f32 = 14.0;
    /// Terminal line height as a multiple of the font size (mockup: 1.65).
    pub const TERMINAL_LINE_HEIGHT: f32 = 1.65;
    /// The terminal scroll bar: its width, its width while hovered or
    /// dragged, its gap to the pane's edges, and the strip along the right
    /// edge that reacts to the pointer. All fit inside the right padding,
    /// so the bar never changes the column count.
    pub const SCROLL_BAR_WIDTH: f32 = 6.0;
    pub const SCROLL_BAR_WIDTH_HOVER: f32 = 10.0;
    pub const SCROLL_BAR_INSET: f32 = 3.0;
    pub const SCROLL_BAR_ZONE: f32 = 16.0;
}

/// The active skin's tokens, as GPUI colors and sizes.
#[derive(Clone, Debug)]
pub struct Theme {
    pub name: SharedString,
    pub bg: Hsla,
    pub bg_sidebar: Hsla,
    pub bg_titlebar: Hsla,
    pub bg_panel: Hsla,
    pub bg_input: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub accent_soft: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub danger_bg: Hsla,
    pub ui_font: SharedString,
    pub mono_font: SharedString,
    pub ui_size: Pixels,
    pub mono_size: Pixels,
    pub radius: Pixels,
    pub tab_shape: TabShape,
    /// Every variant slot of the skin (tab shape, frame, cards…).
    pub variants: Variants,
    /// Headings in decorated skins; the UI font when the skin has none.
    pub display_font: SharedString,
    /// Every colour in the skin's `[colors]`, including optional ones.
    pub colors: BTreeMap<String, Hsla>,
    pub ansi: [Hsla; 16],
    /// Output-highlighting colours, in `Slot::ALL` order.
    pub highlight: [Rgba; 10],
    /// The terminal's own colours (a colour theme's, or the interface's).
    pub term: TermPalette,
    pub strings: Arc<Strings>,
}

impl Global for Theme {}

/// A terminal's colours: background, text, cursor, selection, the 16 ANSI
/// colours and output highlighting. From the skin, the terminal theme
/// (Settings > Terminal) or the host's own terminal theme (#112).
#[derive(Clone, Debug, PartialEq)]
pub struct TermPalette {
    pub bg: Hsla,
    pub fg: Hsla,
    pub cursor: Hsla,
    pub selection: Hsla,
    pub ansi: [Hsla; 16],
    pub highlight: [Rgba; 10],
}

impl TermPalette {
    pub fn from_skin(skin: &Skin) -> TermPalette {
        let t = skin.term_colors();
        TermPalette {
            bg: hsla(t.bg),
            fg: hsla(t.fg),
            cursor: hsla(t.cursor),
            selection: hsla(t.selection),
            ansi: skin.ansi.map(hsla),
            highlight: Slot::ALL.map(|s| skin.highlight_color(s)),
        }
    }
}

/// Converts a skin color to a GPUI color.
pub fn hsla(c: Rgba) -> Hsla {
    gpui::Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: f32::from(c.a) / 255.0,
    }
    .into()
}

/// Settings applied on top of a skin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeOverrides {
    /// UI font family (`None`: the skin's).
    pub ui_font: Option<String>,
    /// UI font size (`None`: the skin's).
    pub ui_size: Option<f32>,
    /// Use the built-in English wording instead of the skin's strings.
    pub plain_wording: bool,
}

impl Theme {
    /// `skin` with the user's font and wording settings applied.
    pub fn from_skin_with(skin: &Skin, o: &ThemeOverrides) -> Theme {
        let mut t = Theme::from_skin(skin);
        if let Some(f) = &o.ui_font {
            t.ui_font = f.clone().into();
        }
        if let Some(s) = o.ui_size {
            t.ui_size = px(s);
        }
        if o.plain_wording {
            t.strings = Arc::new(Strings::default());
        }
        t
    }

    pub fn from_skin(skin: &Skin) -> Theme {
        let t = &skin.tokens;
        // Parsing guarantees every required color is present; fall back to
        // magenta so a programming error is visible rather than a panic.
        let c = |key: &str| {
            hsla(
                t.colors
                    .get(key)
                    .copied()
                    .unwrap_or(Rgba::rgb(0xff, 0x00, 0xff)),
            )
        };
        Theme {
            name: skin.manifest.name.clone().into(),
            bg: c("bg"),
            bg_sidebar: c("bg.sidebar"),
            bg_titlebar: c("bg.titlebar"),
            bg_panel: c("bg.panel"),
            bg_input: c("bg.input"),
            border: c("border"),
            text: c("text"),
            text_muted: c("text.muted"),
            accent: c("accent"),
            accent_text: c("accent.text"),
            accent_soft: c("accent.soft"),
            success: c("success"),
            warning: c("warning"),
            danger: c("danger"),
            danger_bg: c("danger.bg"),
            ui_font: t.ui_font.clone().into(),
            mono_font: t.mono_font.clone().into(),
            ui_size: px(t.ui_size),
            mono_size: px(t.mono_size),
            radius: px(t.radius),
            tab_shape: skin.variants.tab,
            variants: skin.variants,
            display_font: t
                .display_font
                .clone()
                .unwrap_or_else(|| t.ui_font.clone())
                .into(),
            colors: t
                .colors
                .iter()
                .map(|(k, v)| (k.clone(), hsla(*v)))
                .collect(),
            ansi: skin.ansi.map(hsla),
            highlight: Slot::ALL.map(|s| skin.highlight_color(s)),
            term: TermPalette::from_skin(skin),
            strings: Arc::new(skin.strings.clone()),
        }
    }

    /// This theme with another terminal palette (a host's own theme).
    pub fn with_terminal(&self, p: &TermPalette) -> Theme {
        let mut t = self.clone();
        t.ansi = p.ansi;
        t.highlight = p.highlight;
        t.term = p.clone();
        t
    }

    /// An optional skin colour ("brass", "blood"…), else `fallback`.
    pub fn color_or(&self, key: &str, fallback: Hsla) -> Hsla {
        self.colors.get(key).copied().unwrap_or(fallback)
    }

    /// The colour of usage rings, bars and gauges: the skin's optional
    /// `meter`, else its accent.
    pub fn meter(&self) -> Hsla {
        self.color_or("meter", self.accent)
    }

    /// A usage figure's colour: danger from 95 %, warning from 90 %, else
    /// the meter colour.
    pub fn level_color(&self, pct: f32) -> Hsla {
        if pct >= 95.0 {
            self.danger
        } else if pct >= 90.0 {
            self.warning
        } else {
            self.meter()
        }
    }

    /// The colour of a highlight slot, for the terminal layout.
    pub fn highlight_rgb(&self, slot: Slot) -> opnterm_term::Rgb {
        let i = Slot::ALL.iter().position(|s| *s == slot).unwrap_or(0);
        let c = self.highlight[i];
        opnterm_term::Rgb::new(c.r, c.g, c.b)
    }

    /// The installed theme. Panics if [`Theme::install`] was never called.
    pub fn get(cx: &App) -> &Theme {
        cx.global::<Theme>()
    }

    /// Installs `skin` as the theme and redraws every window.
    pub fn install(skin: &Skin, cx: &mut App) {
        Theme::install_with(skin, &ThemeOverrides::default(), cx);
    }

    /// Installs `skin` with the user's overrides and redraws every window.
    pub fn install_with(skin: &Skin, o: &ThemeOverrides, cx: &mut App) {
        cx.set_global(Theme::from_skin_with(skin, o));
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod meter_tests {
    use super::*;
    use opnterm_skin::{Builtin, builtin};

    fn theme(b: Builtin) -> Theme {
        Theme::from_skin(&builtin(b).skin)
    }

    #[test]
    fn meter_is_the_skins_meter_else_the_accent() {
        let cursed = theme(Builtin::Cursed);
        assert_eq!(cursed.meter(), cursed.colors["meter"]);
        assert_ne!(cursed.meter(), cursed.accent);
        for b in [Builtin::DefaultDark, Builtin::Nord, Builtin::DefaultLight] {
            let t = theme(b);
            assert!(!t.colors.contains_key("meter"), "{b:?}");
            assert_eq!(t.meter(), t.accent, "{b:?}");
        }
    }

    #[test]
    fn danger_and_warning_override_the_meter_over_a_threshold() {
        for b in [Builtin::Cursed, Builtin::Nord] {
            let t = theme(b);
            assert_eq!(t.level_color(0.0), t.meter());
            assert_eq!(t.level_color(89.9), t.meter());
            assert_eq!(t.level_color(90.0), t.warning);
            assert_eq!(t.level_color(94.9), t.warning);
            assert_eq!(t.level_color(95.0), t.danger);
            assert_eq!(t.level_color(100.0), t.danger);
        }
    }

    #[test]
    fn cursed_ring_tracks_show_on_the_card() {
        // The rings' track is `border`; it must stand off `bg.panel`.
        let t = theme(Builtin::Cursed);
        let lum = |c: Hsla| {
            let r: gpui::Rgba = c.into();
            0.2126 * r.r + 0.7152 * r.g + 0.0722 * r.b
        };
        assert!((lum(t.border) - lum(t.bg_panel)).abs() > 0.03);
    }
}
