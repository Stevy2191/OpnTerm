// SPDX-License-Identifier: GPL-3.0-or-later
//! How the page looks: the apps' built-in skins as CSS variables and a
//! terminal theme, and output highlighting with the built-in profiles.
//!
//! The skin is a setting of this browser (like the apps' skin, it does not
//! sync). Highlighting uses the host's device type (Settings > device type
//! in the apps): a named profile, or auto-detect from the first lines. The
//! profiles are the built-in ones; profiles made in the apps live on that
//! device only.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use opnterm_core::model::DeviceProfile;
use opnterm_highlight::{
    ColorRef, DETECT_LINES, DetectRule, Highlighter, Profile, Rule, Scope, Slot, detect,
};

/// A built-in skin's colours (from build.rs).
pub struct SkinData {
    pub key: &'static str,
    pub name: &'static str,
    /// A colour theme (#112) rather than a skin with its own layout.
    pub theme: bool,
    /// `[colors]`: key and RGBA.
    pub colors: &'static [(&'static str, Rgba)],
    pub ansi: [Rgba; 16],
    /// In `Slot::ALL` order.
    pub highlight: [Rgba; 10],
    pub ui_font: &'static str,
    pub mono_font: &'static str,
    /// Headings and the title in decorated skins (the UI font if none).
    pub display_font: &'static str,
    /// The interface's text size and corner radius, in px.
    pub ui_size: f32,
    pub radius: f32,
    /// The variant slots: `data-*` name on the page and value ("tab",
    /// "tag"), as `skin.toml` writes them.
    pub variants: [(&'static str, &'static str); 10],
    /// The skin's wording: the keys it changes and its words.
    pub strings: &'static [(&'static str, &'static str)],
}

type Rgba = [u8; 4];

mod data {
    use super::*;
    use opnterm_highlight::{ConfigCommand, Enable, Paging};
    include!(concat!(env!("OUT_DIR"), "/look_data.rs"));
}

/// The built-in profiles, in detection order (Cisco, Junos, Linux).
fn builtin_profiles() -> &'static [Profile] {
    static P: OnceLock<Vec<Profile>> = OnceLock::new();
    P.get_or_init(data::builtin_profiles)
}

/// The skin setting's value for "follow the system".
pub const SYSTEM: &str = "system";

/// The skin choices: `(key, name)`, "Match system" first, then the
/// skins with their own layout and the account's imported skins.
pub fn choices() -> Vec<(String, String)> {
    std::iter::once((SYSTEM.to_string(), "Match system".to_string()))
        .chain(
            data::SKINS
                .iter()
                .filter(|s| !s.theme)
                .map(|s| (s.key.to_string(), s.name.to_string())),
        )
        .chain(user_choices())
        .collect()
}

/// The colour themes' credits for the About row: "Nord: Nord
/// (nordtheme.com), Arctic Ice Studio (MIT)".
pub fn theme_credits() -> Vec<String> {
    data::THEME_CREDITS
        .iter()
        .map(|(name, who, licence)| format!("{name}: {who} ({licence})"))
        .collect()
}

/// The colour themes (#112): `(key, name)`.
pub fn theme_choices() -> Vec<(String, String)> {
    data::SKINS
        .iter()
        .filter(|s| s.theme)
        .map(|s| (s.key.to_string(), s.name.to_string()))
        .collect()
}

/// Every skin and theme, for "Match system"'s pair and terminal themes.
pub fn every_choice() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = choices().into_iter().skip(1).collect();
    v.extend(theme_choices());
    v
}

/// A theme chip's preview: background, terminal background, accent and
/// the terminal's red, green, yellow, blue and magenta, as CSS.
pub fn preview(key: &str) -> Vec<String> {
    let Some(s) = find(key) else {
        return Vec::new();
    };
    let c = |k: &str| s.colors.iter().find(|(x, _)| *x == k).map(|(_, v)| *v);
    let bg = c("bg").unwrap_or([0x80, 0x80, 0x80, 255]);
    let term = c("term.bg").or_else(|| c("bg.input")).unwrap_or(bg);
    let accent = c("accent").unwrap_or(bg);
    [
        bg, term, accent, s.ansi[1], s.ansi[2], s.ansi[3], s.ansi[4], s.ansi[5],
    ]
    .into_iter()
    .map(css)
    .collect()
}

std::thread_local! {
    /// The account's imported skins, made once per version of each.
    static USER: std::cell::RefCell<Vec<(String, opnterm_core::look::SkinSummary, &'static SkinData)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The account's imported skins (#112), from their synced summaries. A
/// skin synced by a version that sent none is left out.
pub fn set_user_skins(skins: &[opnterm_core::look::SyncedSkin]) {
    USER.with(|u| {
        let mut u = u.borrow_mut();
        let mut next = Vec::new();
        for s in skins {
            let Some(sum) = &s.summary else { continue };
            let made = u
                .iter()
                .find(|(id, old, _)| *id == s.id && old == sum)
                .map(|(_, _, d)| *d)
                .unwrap_or_else(|| user_skin_data(&s.id, sum));
            next.push((s.id.clone(), sum.clone(), made));
        }
        *u = next;
    });
}

fn user_choices() -> Vec<(String, String)> {
    USER.with(|u| {
        u.borrow()
            .iter()
            .map(|(_, _, d)| (d.key.to_string(), d.name.to_string()))
            .collect()
    })
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

/// An imported skin as page data. Made once per version of a skin (they
/// change rarely), so what it keeps stays small.
fn user_skin_data(id: &str, s: &opnterm_core::look::SkinSummary) -> &'static SkinData {
    let get = |v: &[[u8; 4]], i: usize| v.get(i).copied().unwrap_or([0x80, 0x80, 0x80, 255]);
    let mut variants = [("", ""); 10];
    for (slot, (k, v)) in variants.iter_mut().zip(&s.variants) {
        *slot = (leak(k), leak(v));
    }
    let data = SkinData {
        key: leak(&format!("{}{id}", opnterm_core::look::USER_PREFIX)),
        name: leak(&s.name),
        theme: false,
        colors: Box::leak(
            s.colors
                .iter()
                .map(|(k, v)| (leak(k), *v))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ),
        ansi: std::array::from_fn(|i| get(&s.ansi, i)),
        highlight: std::array::from_fn(|i| get(&s.highlight, i)),
        ui_font: leak(&s.ui_font),
        mono_font: leak(&s.mono_font),
        display_font: leak(&s.display_font),
        ui_size: if s.ui_size > 0.0 { s.ui_size } else { 13.0 },
        radius: s.radius,
        variants,
        strings: Box::leak(
            s.strings
                .iter()
                .map(|(k, v)| (leak(k), leak(v)))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ),
    };
    Box::leak(Box::new(data))
}

/// A saved skin key, with a removed skin (Steampunk) as its replacement.
pub fn migrate_key(key: &str) -> &str {
    opnterm_core::look::migrate_skin_key(key)
}

/// [`migrate_key`] for the light half of a "Match system" pair: a removed
/// skin there is Default Light.
pub fn migrate_light_key(key: &str) -> &str {
    opnterm_core::look::migrate_light_skin_key(key)
}

/// The skin or theme `key` names: a built-in or an imported one.
pub fn find(key: &str) -> Option<&'static SkinData> {
    // A removed skin (Steampunk) is its replacement (Default Dark).
    let key = migrate_key(key);
    data::SKINS.iter().find(|s| s.key == key).or_else(|| {
        USER.with(|u| {
            u.borrow()
                .iter()
                .find(|(_, _, d)| d.key == key)
                .map(|(_, _, d)| *d)
        })
    })
}

/// The skin `key` names (an unknown key: the system's default).
pub fn resolve(key: &str, prefers_dark: bool) -> &'static SkinData {
    let by_key = find;
    by_key(key)
        .or_else(|| {
            by_key(if prefers_dark {
                "default-dark"
            } else {
                "default-light"
            })
        })
        .unwrap_or(&data::SKINS[0])
}

/// `#rrggbb`, or `rgba(...)` when not opaque.
fn css([r, g, b, a]: Rgba) -> String {
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("rgba({r}, {g}, {b}, {:.3})", f32::from(a) / 255.0)
    }
}

fn rgb([r, g, b, _]: Rgba) -> u32 {
    (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

/// Relative luminance (WCAG), 0 to 1.
fn luminance([r, g, b, _]: Rgba) -> f32 {
    let lin = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// The terminal's colours (xterm.js `ITheme`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermTheme {
    pub background: String,
    pub foreground: String,
    pub cursor: String,
    pub selection: String,
    /// black, red, green, yellow, blue, magenta, cyan, white, then bright.
    pub ansi: [String; 16],
}

/// A skin, ready for the page.
#[derive(Clone, Debug)]
pub struct Palette {
    pub name: String,
    pub dark: bool,
    /// CSS custom properties for the page's root (`--bg`...).
    pub css: Vec<(&'static str, String)>,
    pub term: TermTheme,
    /// Highlight colours (`0xRRGGBB`) in `Slot::ALL` order.
    pub highlight: [u32; 10],
    /// The interface's text size in px when Settings keeps the default.
    pub ui_size: f32,
    /// The terminals' font.
    pub mono_font: &'static str,
    /// The variant slots, for `data-*` attributes on the page's root.
    pub variants: [(&'static str, &'static str); 10],
    strings: &'static [(&'static str, &'static str)],
}

impl Palette {
    /// The sign-in animation the skin names (`unlock`): `real_blood`, or
    /// `None` for a skin that unlocks straight in.
    pub fn unlock(&self) -> Option<&'static str> {
        self.variants
            .iter()
            .find(|(k, _)| *k == "unlock")
            .map(|(_, v)| *v)
            .filter(|v| *v != "none" && !v.is_empty())
    }

    /// The words for `key` ("new_host"): the skin's, unless `plain`, else
    /// the apps' English wording (as the apps' `Strings::get`).
    pub fn word(&self, key: &'static str, plain: bool) -> &'static str {
        let find = |list: &'static [(&'static str, &'static str)]| {
            list.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
        };
        (!plain)
            .then(|| find(self.strings))
            .flatten()
            .or_else(|| find(data::PLAIN))
            .unwrap_or(key)
    }
}

/// A font stack: the skin's font, then the page's own.
fn stack(font: &str, fallback: &str) -> String {
    format!("\"{font}\", {fallback}")
}

const UI_STACK: &str = "\"Inter\", system-ui, -apple-system, \"Segoe UI\", sans-serif";
const MONO_STACK: &str = "\"JetBrains Mono\", ui-monospace, Menlo, Consolas, monospace";

/// The page's colours from skin `skin`.
pub fn palette(skin: &SkinData) -> Palette {
    palette_with(skin, None, None)
}

/// Black or white, whichever reads better on `bg` (as the apps).
fn accent_text(bg: Rgba) -> Rgba {
    let l = luminance(bg);
    // Contrast with black: (l + 0.05) / 0.05; with white: 1.05 / (l + 0.05).
    if (l + 0.05) / 0.05 >= 1.05 / (l + 0.05) {
        [0, 0, 0, 255]
    } else {
        [255, 255, 255, 255]
    }
}

/// `#rrggbb` as a colour.
pub fn parse_hex(s: &str) -> Option<Rgba> {
    let h = s
        .strip_prefix('#')
        .filter(|h| h.len() == 6 && h.is_ascii())?;
    let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([b(0)?, b(2)?, b(4)?, 255])
}

/// The terminal's colours from `skin`: its own (`term.*`, colour themes),
/// else the interface's (as before themes came).
fn term_of(skin: &SkinData, accent: Option<Rgba>) -> (TermTheme, [u32; 10]) {
    let get = |key: &str| skin.colors.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let c = |key: &str| get(key).unwrap_or([0x80, 0x80, 0x80, 255]);
    let accent = accent.unwrap_or_else(|| c("accent"));
    let mut selection = accent;
    selection[3] = 0x55;
    (
        TermTheme {
            background: css(get("term.bg").unwrap_or_else(|| c("bg.input"))),
            foreground: css(get("term.fg").unwrap_or_else(|| c("text"))),
            cursor: css(get("term.cursor").unwrap_or(accent)),
            selection: css(get("term.selection").unwrap_or(selection)),
            ansi: skin.ansi.map(css),
        },
        skin.highlight.map(rgb),
    )
}

/// The page's colours from `skin`, with another skin's or theme's
/// terminal colours (Settings > Terminal) and an accent colour (#112).
pub fn palette_with(skin: &SkinData, terminal: Option<&SkinData>, accent: Option<Rgba>) -> Palette {
    let base = |key: &str| {
        skin.colors
            .iter()
            .find(|(k, _)| *k == key)
            .map_or([0x80, 0x80, 0x80, 255], |(_, v)| *v)
    };
    let c = |key: &str| match (key, accent) {
        ("accent", Some(a)) => a,
        ("accent.text", Some(a)) => accent_text(a),
        ("accent.soft", Some([r, g, b, _])) => [r, g, b, 0x22],
        _ => base(key),
    };
    // A decoration colour, or `or` where the skin has none (as the apps'
    // `Theme::color_or`).
    let or = |key: &str, or: Rgba| {
        skin.colors
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(or, |(_, v)| *v)
    };
    let gold = or("gold", c("accent"));
    let dark = luminance(c("bg")) < 0.4;
    let mut css_vars = vec![
        ("--bg", css(c("bg"))),
        ("--card", css(c("bg.panel"))),
        ("--input", css(c("bg.input"))),
        ("--text", css(c("text"))),
        ("--muted", css(c("text.muted"))),
        ("--border", css(c("border"))),
        ("--accent", css(c("accent"))),
        ("--accent-text", css(c("accent.text"))),
        ("--ok", css(c("success"))),
        ("--warn", css(c("warning"))),
        ("--err", css(c("danger"))),
        ("--hover", css(c("bg.sidebar"))),
        ("--selected", css(c("accent.soft"))),
        ("--term-bg", String::new()),
        ("--sidebar", css(c("bg.sidebar"))),
        ("--titlebar", css(c("bg.titlebar"))),
        ("--danger-bg", css(c("danger.bg"))),
        // Folders in the accent colour, or gold where the skin has it (as
        // the apps' sidebar).
        (
            "--folder",
            css(skin
                .colors
                .iter()
                .find(|(k, _)| *k == "gold")
                .map_or(c("accent"), |(_, v)| *v)),
        ),
        (
            "color-scheme",
            if dark { "dark" } else { "light" }.to_string(),
        ),
    ];
    css_vars.extend([
        ("--ui", stack(skin.ui_font, UI_STACK)),
        ("--mono", stack(skin.mono_font, MONO_STACK)),
        ("--display", stack(skin.display_font, UI_STACK)),
        ("--radius", format!("{}px", skin.radius)),
        ("--gold", css(gold)),
        ("--gold-dark", css(or("gold.dark", gold))),
        ("--trace", css(or("trace", gold))),
        ("--blood", css(or("blood", c("accent")))),
        ("--blood-dark", css(or("blood.dark", c("danger.bg")))),
        ("--ember", css(or("ember", c("warning")))),
        ("--glow", css(or("glow", c("warning")))),
        // Usage rings and bars: the skin's `meter`, else the accent.
        ("--meter", css(or("meter", c("accent")))),
        // The colors a tab can be marked with, as the apps'.
        ("--mark-red", css(skin.ansi[1])),
        ("--mark-green", css(skin.ansi[2])),
        ("--mark-yellow", css(skin.ansi[3])),
        ("--mark-blue", css(skin.ansi[4])),
        ("--mark-purple", css(skin.ansi[5])),
    ]);
    let (term, highlight) = match terminal {
        Some(t) => term_of(t, None),
        None => term_of(skin, accent),
    };
    for (k, v) in &mut css_vars {
        if *k == "--term-bg" {
            v.clone_from(&term.background);
        }
    }
    Palette {
        name: skin.name.to_string(),
        dark,
        term,
        highlight,
        css: css_vars,
        ui_size: skin.ui_size,
        mono_font: skin.mono_font,
        variants: skin.variants,
        strings: skin.strings,
    }
}

impl Palette {
    /// These colours with the terminal of the theme `key` (a host's own
    /// terminal theme); unchanged for a key this version doesn't know.
    pub fn with_terminal(&self, key: Option<&str>) -> Palette {
        let mut p = self.clone();
        if let Some(t) = key.and_then(find) {
            (p.term, p.highlight) = term_of(t, None);
        }
        p
    }
}

/// Which profile a terminal highlights with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// None yet (auto-detect found nothing).
    None,
    /// Set on the host (or its folder or workspace).
    Set(String),
    /// Auto-detected from the session's first lines.
    Detected(String),
    /// Set to a profile this browser does not have.
    Missing(String),
}

/// A built-in profile by id, then by name ("Juniper Junos" is what hosts
/// saved before profiles had ids say), as the apps resolve it.
fn resolve_profile(key: &str) -> Option<&'static Profile> {
    let all = builtin_profiles();
    all.iter().find(|p| p.id == key).or_else(|| {
        let key = if key.eq_ignore_ascii_case("Juniper Junos") {
            "Junos"
        } else {
            key
        };
        all.iter().find(|p| p.name.eq_ignore_ascii_case(key))
    })
}

/// A device type for people: "Auto-detect", "Cisco IOS", or "my-switch
/// (made in the apps)" for a profile this browser does not have.
pub fn device_label(d: &DeviceProfile) -> String {
    match d {
        DeviceProfile::Auto => "Auto-detect".into(),
        DeviceProfile::Named(key) => resolve_profile(key)
            .map_or_else(|| format!("{key} (made in the apps)"), |p| p.name.clone()),
    }
}

/// The built-in profiles: `(id, name)`, by name as in the apps.
pub fn profile_choices() -> Vec<(String, String)> {
    let mut all: Vec<_> = builtin_profiles()
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect();
    all.sort_by_key(|(_, name)| name.to_lowercase());
    all
}

/// The built-in profiles (for device scripts, #19).
pub fn profiles() -> Vec<Profile> {
    builtin_profiles().to_vec()
}

/// A built-in profile by id or name (paging for saved output, #17).
pub fn profile(id: &str) -> Option<&'static Profile> {
    resolve_profile(id)
}

/// A profile's name by id (`None`: not built in).
pub fn profile_name(id: &str) -> Option<String> {
    resolve_profile(id).map(|p| p.name.clone())
}

/// One terminal's highlighting: picks the profile, then styles each line.
pub struct Lines {
    choice: Choice,
    /// The chosen profile's id (snippets can be limited to one).
    id: Option<String>,
    highlighter: Option<Highlighter>,
    auto: bool,
    /// The first lines (by row), while auto-detecting.
    seen: BTreeMap<u64, String>,
    colors: [u32; 10],
}

/// A styled byte range of a line: `[start, end, fg, bg]`, colours as
/// `0xRRGGBB` or -1 for none.
pub type SpanCodes = [i64; 4];

impl Lines {
    pub fn new(setting: &DeviceProfile, colors: [u32; 10]) -> Lines {
        let (choice, highlighter, auto, id) = match setting {
            DeviceProfile::Auto => (Choice::None, None, true, None),
            DeviceProfile::Named(key) => match resolve_profile(key) {
                Some(p) => (
                    Choice::Set(p.name.clone()),
                    Some(Highlighter::lenient(p)),
                    false,
                    Some(p.id.clone()),
                ),
                None => (Choice::Missing(key.clone()), None, false, None),
            },
        };
        Lines {
            choice,
            id,
            highlighter,
            auto,
            seen: BTreeMap::new(),
            colors,
        }
    }

    pub fn choice(&self) -> &Choice {
        &self.choice
    }

    /// The id of the profile in use.
    pub fn profile_id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// For the terminal's status line: "Cisco IOS · auto-detected".
    pub fn label(&self) -> Option<String> {
        match &self.choice {
            Choice::None => None,
            Choice::Set(n) => Some(format!("Highlighting: {n}")),
            Choice::Detected(n) => Some(format!("Highlighting: {n} \u{b7} auto-detected")),
            Choice::Missing(k) => Some(format!(
                "Highlighting: {k} is not available in the browser (profiles made in the \
                 apps stay on that device)"
            )),
        }
    }

    /// A new skin's highlight colours.
    pub fn set_colors(&mut self, colors: [u32; 10]) {
        self.colors = colors;
    }

    fn code(&self, c: Option<ColorRef>) -> i64 {
        match c {
            None => -1,
            Some(ColorRef::Hex([r, g, b])) => {
                i64::from((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
            }
            Some(ColorRef::Slot(s)) => {
                let i = Slot::ALL.iter().position(|x| *x == s).unwrap_or(0);
                i64::from(self.colors[i])
            }
        }
    }

    /// Row `row`'s text was (re)drawn: its styled ranges, and whether a
    /// profile was just detected (then every line should be styled again).
    pub fn line(&mut self, row: u64, text: &str) -> (Vec<SpanCodes>, bool) {
        let mut detected = false;
        if self.auto && self.highlighter.is_none() {
            let early = self.seen.len() < DETECT_LINES || self.seen.contains_key(&row);
            if early && !text.trim().is_empty() {
                self.seen.insert(row, text.to_string());
                let lines: Vec<&str> = self.seen.values().map(String::as_str).collect();
                if let Some(p) = detect(builtin_profiles(), &lines) {
                    self.choice = Choice::Detected(p.name.clone());
                    self.id = Some(p.id.clone());
                    self.highlighter = Some(Highlighter::lenient(p));
                    self.seen.clear();
                    detected = true;
                }
            }
        }
        let Some(h) = &self.highlighter else {
            return (Vec::new(), detected);
        };
        let spans = h
            .spans(text)
            .into_iter()
            .filter(|s| s.fg.is_some() || s.bg.is_some())
            .map(|s| {
                [
                    s.range.start as i64,
                    s.range.end as i64,
                    self.code(s.fg),
                    self.code(s.bg),
                ]
            })
            .collect();
        (spans, detected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skins() {
        let names: Vec<String> = choices().into_iter().map(|c| c.1).collect();
        assert_eq!(names[0], "Match system");
        assert!(names.contains(&"Default Dark".to_string()));
        assert!(names.contains(&"Cursed".to_string()));
        assert!(!names.contains(&"Steampunk".to_string()));
        assert_eq!(resolve(SYSTEM, true).key, "default-dark");
        assert_eq!(resolve(SYSTEM, false).key, "default-light");
        assert_eq!(resolve("copper", false).key, "copper");
        let dark = palette(resolve("default-dark", false));
        let light = palette(resolve("default-light", true));
        assert!(dark.dark && !light.dark);
        assert!(dark.css.contains(&("--bg", "#1c2026".to_string())));
        assert!(
            dark.css
                .contains(&("--selected", "rgba(232, 130, 63, 0.149)".to_string()))
        );
        assert!(light.css.contains(&("color-scheme", "light".to_string())));
        assert_eq!(dark.term.ansi[1], "#ff6b6b");
        assert_eq!(dark.highlight[0], 0x79b8ff);
        for s in data::SKINS {
            let p = palette(s);
            assert_eq!(p.css.len(), 36, "{}", p.name);
        }
        // Steampunk in the light slot of a pair is Default Light, else Default Dark.
        assert_eq!(migrate_light_key("steampunk"), "default-light");
        assert_eq!(migrate_key("steampunk"), "default-dark");
        assert_eq!(migrate_light_key("copper"), "copper");
        // A saved Steampunk is Default Dark, whatever the system's mode.
        assert_eq!(resolve("steampunk", false).key, "default-dark");
        assert_eq!(resolve("steampunk", true).key, "default-dark");
        // `meter` is the accent unless the skin sets it (Cursed: bone).
        assert!(dark.css.contains(&("--meter", "#e8823f".to_string())));
        let cursed = palette(resolve("cursed", false));
        assert!(cursed.css.contains(&("--meter", "#d9c7b0".to_string())));
        assert_eq!(cursed.word("new_host", false), "Summon host");
        assert_eq!(cursed.word("new_host", true), "New host");
        assert_eq!(cursed.word("lock", false), "Lock");
        assert_eq!(dark.word("snippets", false), "Snippets");
        assert!(dark.variants.contains(&("tab", "rect")));
    }

    /// build.rs wrote the same skins and profiles as parsing them now.
    #[test]
    fn generated_data_matches_the_sources() {
        assert_eq!(builtin_profiles(), opnterm_highlight::builtin_profiles());
        let to = |c: opnterm_skin::Rgba| [c.r, c.g, c.b, c.a];
        assert_eq!(data::SKINS.len(), opnterm_skin::builtins().len());
        for (b, d) in opnterm_skin::builtins().iter().zip(data::SKINS) {
            let skin = opnterm_skin::builtin(*b).skin;
            assert_eq!(d.key, b.key());
            assert_eq!(d.name, skin.manifest.name);
            assert_eq!(d.ansi, skin.ansi.map(to));
            assert_eq!(d.highlight, Slot::ALL.map(|s| to(skin.highlight_color(s))));
            let colors: Vec<(String, Rgba)> = skin
                .tokens
                .colors
                .iter()
                .map(|(k, v)| (k.clone(), to(*v)))
                .collect();
            let made: Vec<(String, Rgba)> =
                d.colors.iter().map(|(k, v)| (k.to_string(), *v)).collect();
            assert_eq!(made, colors);
            let t = &skin.tokens;
            assert_eq!(d.ui_font, t.ui_font);
            assert_eq!(d.mono_font, t.mono_font);
            assert_eq!(
                d.display_font,
                t.display_font.as_deref().unwrap_or(&t.ui_font)
            );
            assert_eq!((d.ui_size, d.radius), (t.ui_size, t.radius));
            for (k, _) in data::PLAIN {
                let p = palette(d);
                assert_eq!(p.word(k, false), skin.strings.get(k, false), "{}", d.key);
                assert_eq!(p.word(k, true), skin.strings.get(k, true));
            }
        }
    }

    #[test]
    fn themes_are_apart_from_skins_and_bring_their_terminal_colours() {
        let skins: Vec<String> = choices().into_iter().map(|c| c.0).collect();
        let themes: Vec<String> = theme_choices().into_iter().map(|c| c.0).collect();
        assert!(skins.contains(&"cursed".to_string()));
        assert!(!skins.contains(&"steampunk".to_string()));
        assert!(!skins.contains(&"dracula".to_string()));
        assert_eq!(themes.len(), opnterm_skin::themes().len());
        assert_eq!(themes[0], "dracula");
        assert_eq!(every_choice().len(), skins.len() - 1 + themes.len());
        let d = palette(resolve("dracula", true));
        assert_eq!(d.term.background, "#282a36");
        assert_eq!(d.term.selection, "#44475a");
        assert!(d.css.contains(&("--term-bg", "#282a36".to_string())));
        assert_eq!(preview("nord").len(), 8);
        assert!(preview("nope").is_empty());
        // A skin without terminal colours keeps the page's old ones.
        let dark = palette(resolve("default-dark", true));
        assert_eq!(dark.term.background, "#16191e");
    }

    #[test]
    fn an_accent_and_a_terminal_theme_go_on_top() {
        let base = resolve("cursed", true);
        let p = palette_with(base, resolve("nord", true).into(), parse_hex("#3d7fe0"));
        assert!(p.css.contains(&("--accent", "#3d7fe0".to_string())));
        assert!(p.css.contains(&("--accent-text", "#000000".to_string())));
        assert!(
            p.css
                .contains(&("--selected", "rgba(61, 127, 224, 0.133)".to_string()))
        );
        assert_eq!(p.term, palette(resolve("nord", true)).term);
        assert_eq!(p.highlight, palette(resolve("nord", true)).highlight);
        // Without a terminal theme the accent colours the cursor and the
        // selection of a skin that has no terminal colours of its own.
        let q = palette_with(base, None, parse_hex("#1d3f8f"));
        assert_eq!(q.term.cursor, "#1d3f8f");
        assert!(q.css.contains(&("--accent-text", "#ffffff".to_string())));
        assert_eq!(parse_hex("#12345"), None);
    }

    #[test]
    fn an_imported_skin_shows_from_its_summary() {
        use opnterm_core::look::SyncedSkin;
        let src = include_str!("../../opnterm-skin/skins/cursed/skin.toml");
        let mut toml = src.replace("name = \"Cursed\"", "name = \"My Cursed\"");
        toml.push('\n');
        let strings = include_str!("../../opnterm-skin/skins/cursed/strings.toml");
        let synced =
            opnterm_skin::synced_skin("my-cursed", toml, Some(strings.to_string())).unwrap();
        let old = SyncedSkin {
            id: "old".into(),
            skin_toml: String::new(),
            strings_toml: None,
            summary: None,
        };
        set_user_skins(&[synced.clone(), old]);
        assert!(choices().contains(&("user:my-cursed".into(), "My Cursed".into())));
        assert!(!choices().iter().any(|c| c.0 == "user:old"));
        let mine = palette(resolve("user:my-cursed", true));
        let cursed = palette(resolve("cursed", true));
        assert_eq!(mine.css, {
            let mut c = cursed.css.clone();
            for (k, v) in &mut c {
                if *k == "--skin-name" {
                    *v = String::new();
                }
            }
            c
        });
        assert_eq!(mine.term, cursed.term);
        assert_eq!(mine.variants, cursed.variants);
        assert_eq!(mine.word("new_host", false), "Summon host");
        // The same skin again is not made again.
        let first = find("user:my-cursed").unwrap() as *const SkinData;
        set_user_skins(&[synced]);
        assert_eq!(find("user:my-cursed").unwrap() as *const SkinData, first);
        set_user_skins(&[]);
        assert!(find("user:my-cursed").is_none());
    }

    #[test]
    fn an_imported_skin_without_meter_follows_the_accent_override() {
        let toml = include_str!("../../opnterm-skin/skins/default-dark/skin.toml");
        let synced = opnterm_skin::synced_skin("plain", toml.to_string(), None).unwrap();
        set_user_skins(&[synced]);
        let skin = resolve("user:plain", true);
        assert!(!skin.colors.iter().any(|(k, _)| *k == "meter"));
        let accent = parse_hex("#12a4c8").unwrap();
        let p = palette_with(skin, None, Some(accent));
        assert!(p.css.contains(&("--meter", "#12a4c8".to_string())));
        set_user_skins(&[]);
    }

    #[test]
    fn named_profile_styles_lines() {
        let colors = palette(resolve("default-dark", true)).highlight;
        let mut l = Lines::new(&DeviceProfile::Named("cisco-ios".into()), colors);
        assert_eq!(l.label().as_deref(), Some("Highlighting: Cisco IOS"));
        let (spans, detected) = l.line(0, "GigabitEthernet0/1 is up, line protocol is up");
        assert!(!detected);
        assert!(!spans.is_empty());
        assert!(
            spans
                .iter()
                .all(|s| s[0] < s[1] && (s[2] >= 0 || s[3] >= 0))
        );
        // By name, as hosts saved before profiles had ids say.
        let l = Lines::new(&DeviceProfile::Named("Juniper Junos".into()), colors);
        assert!(matches!(l.choice(), Choice::Set(n) if n.contains("Junos")));
        let l = Lines::new(&DeviceProfile::Named("my-switch".into()), colors);
        assert_eq!(l.choice(), &Choice::Missing("my-switch".into()));
    }

    #[test]
    fn auto_detects_from_the_first_lines() {
        let colors = palette(resolve("default-dark", true)).highlight;
        let mut l = Lines::new(&DeviceProfile::Auto, colors);
        assert_eq!(l.label(), None);
        assert_eq!(l.line(0, "Welcome"), (Vec::new(), false));
        let (_, detected) = l.line(1, "Cisco IOS Software, C2960 Software (C2960-LANBASEK9-M)");
        assert!(detected, "{:?}", l.choice());
        assert!(matches!(l.choice(), Choice::Detected(n) if n == "Cisco IOS"));
        assert_eq!(l.profile_id(), Some("cisco-ios"));
        let (spans, again) = l.line(2, "Vlan10 is up, line protocol is up");
        assert!(!again);
        assert!(!spans.is_empty());
    }

    #[test]
    fn device_labels() {
        assert_eq!(device_label(&DeviceProfile::Auto), "Auto-detect");
        assert_eq!(device_label(&DeviceProfile::Named("junos".into())), "Junos");
        assert_eq!(
            device_label(&DeviceProfile::Named("my-switch".into())),
            "my-switch (made in the apps)"
        );
        let ids: Vec<String> = profile_choices().into_iter().map(|c| c.0).collect();
        assert_eq!(
            ids,
            [
                "cisco-ios",
                "junos",
                "linux",
                "macos",
                "edgeswitch",
                "windows"
            ],
            "by name, as in the apps"
        );
        assert_eq!(profile_name("linux").as_deref(), Some("Linux"));
    }

    #[test]
    fn auto_gives_up_after_the_first_lines() {
        let mut l = Lines::new(&DeviceProfile::Auto, [0; 10]);
        for row in 0..(DETECT_LINES as u64 + 5) {
            l.line(row, "plain text");
        }
        let (_, detected) = l.line(999, "Cisco IOS Software, C2960 Software");
        assert!(!detected);
        assert_eq!(l.choice(), &Choice::None);
    }
}
