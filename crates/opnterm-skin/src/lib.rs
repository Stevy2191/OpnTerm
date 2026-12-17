// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Skin format: tokens, variants, strings, contrast validation, built-in skins.
pub mod contrast;
#[cfg(feature = "package")]
pub mod package;
pub mod strings;
pub mod tokens;
pub mod unlock;
pub mod variants;

pub use contrast::{SkinWarning, contrast_ratio};
pub use strings::{Strings, default_strings};
pub use tokens::{Rgba, Tokens};
pub use unlock::{UnlockAnimation, UnlockStyle};
pub use variants::{
    ButtonStyle, CardStyle, DotStyle, FrameStyle, SectionHeaderStyle, StatusBarStyle, TabShape,
    TerminalFrame, TitleStyle, Variants,
};

pub use opnterm_highlight::Slot;
use serde::Deserialize;
use std::collections::BTreeMap;
#[cfg(feature = "package")]
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub version: String,
    pub min_app_version: String,
    #[serde(default)]
    pub license: String,
}

#[derive(Debug, Clone)]
pub struct Skin {
    pub manifest: Manifest,
    pub tokens: Tokens,
    pub variants: Variants,
    pub strings: Strings,
    pub ansi: [Rgba; 16],
    /// Output-highlighting colours by slot; missing slots use
    /// `default_highlight`.
    pub highlight: BTreeMap<Slot, Rgba>,
}

/// The highlight colours of mockup 1, used for slots a skin leaves out.
pub fn default_highlight(slot: Slot) -> Rgba {
    match slot {
        Slot::Interface => Rgba::rgb(0x79, 0xb8, 0xff),
        Slot::Up => Rgba::rgb(0x5f, 0xd0, 0x8a),
        Slot::Down => Rgba::rgb(0xf0, 0xa3, 0x5e),
        Slot::Ip => Rgba::rgb(0xc3, 0xa6, 0xff),
        Slot::Mac => Rgba::rgb(0xe5, 0xa3, 0xc8),
        Slot::Vlan => Rgba::rgb(0xe5, 0xc0, 0x7b),
        Slot::Log => Rgba::rgb(0xf7, 0xc4, 0x8f),
        Slot::Prompt => Rgba::rgb(0x7f, 0xd3, 0xe3),
        Slot::Error => Rgba::rgb(0xff, 0x6b, 0x6b),
        Slot::Warning => Rgba::rgb(0xe5, 0xc0, 0x7b),
    }
}

impl Skin {
    /// An optional colour from `[colors]` ("brass", "blood"…), else
    /// `fallback`.
    pub fn color_or(&self, key: &str, fallback: Rgba) -> Rgba {
        self.tokens.colors.get(key).copied().unwrap_or(fallback)
    }

    /// The colour this skin gives a highlight slot.
    pub fn highlight_color(&self, slot: Slot) -> Rgba {
        self.highlight
            .get(&slot)
            .copied()
            .unwrap_or_else(|| default_highlight(slot))
    }

    fn color(&self, key: &str) -> Rgba {
        self.tokens
            .colors
            .get(key)
            .copied()
            .unwrap_or(Rgba::rgb(0xff, 0x00, 0xff))
    }

    /// The terminal's own colours. Colour themes set them (`term.bg`,
    /// `term.fg`, `term.cursor`, `term.selection`); for the other skins
    /// they come from the interface: the background, the text (also the
    /// cursor) and the accent (the selection).
    pub fn term_colors(&self) -> TermColors {
        let mut selection = self.color("accent");
        selection.a = 0x55;
        TermColors {
            bg: self.color_or("term.bg", self.color("bg")),
            fg: self.color_or("term.fg", self.color("text")),
            cursor: self.color_or("term.cursor", self.color("text")),
            selection: self.color_or("term.selection", selection),
        }
    }

    /// This skin with the terminal colours of `other` (Settings >
    /// Terminal, or a host's own terminal theme): its 16 colours,
    /// background, text, cursor, selection and output highlighting.
    pub fn with_terminal_of(&self, other: &Skin) -> Skin {
        let mut s = self.clone();
        let t = other.term_colors();
        for (k, v) in [
            ("term.bg", t.bg),
            ("term.fg", t.fg),
            ("term.cursor", t.cursor),
            ("term.selection", t.selection),
        ] {
            s.tokens.colors.insert(k.to_string(), v);
        }
        s.ansi = other.ansi;
        s.highlight = other.highlight.clone();
        s
    }

    /// This skin with `accent` for buttons, selection, switches, active
    /// tabs and highlights: the accent's text turns black or white,
    /// whichever reads better, and the soft accent follows.
    pub fn with_accent(&self, accent: Rgba) -> Skin {
        let mut s = self.clone();
        let accent = Rgba { a: 0xff, ..accent };
        let text = accent_text(accent);
        let c = &mut s.tokens.colors;
        c.insert("accent".into(), accent);
        c.insert("accent.text".into(), text);
        c.insert("accent.soft".into(), Rgba { a: 0x22, ..accent });
        s
    }

    /// Whether the interface is dark (its background is).
    pub fn is_dark(&self) -> bool {
        contrast_ratio(self.color("bg"), Rgba::rgb(0, 0, 0))
            < contrast_ratio(self.color("bg"), Rgba::rgb(0xff, 0xff, 0xff))
    }
}

/// A terminal's own colours, besides its 16 ANSI colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermColors {
    pub bg: Rgba,
    pub fg: Rgba,
    pub cursor: Rgba,
    pub selection: Rgba,
}

/// Black or white, whichever reads better on `bg`.
pub fn accent_text(bg: Rgba) -> Rgba {
    let (black, white) = (Rgba::rgb(0, 0, 0), Rgba::rgb(0xff, 0xff, 0xff));
    if contrast_ratio(black, bg) >= contrast_ratio(white, bg) {
        black
    } else {
        white
    }
}

/// The accent colours Settings offers, besides "Theme default".
pub fn accent_swatches() -> Vec<(&'static str, Rgba)> {
    opnterm_core::look::ACCENT_SWATCHES
        .iter()
        .filter_map(|(n, hex)| Some((*n, Rgba::parse(hex).ok()?)))
        .collect()
}

/// A variant's value as `skin.toml` writes it: `IndexCard` is
/// "index_card".
fn snake(v: impl std::fmt::Debug) -> String {
    let mut out = String::new();
    for (i, ch) in format!("{v:?}").chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// The layout as the web page's `data-*` attributes: name and value.
pub fn page_variants(v: &Variants) -> [(&'static str, String); 10] {
    [
        ("tab", snake(v.tab)),
        ("status", snake(v.status_bar)),
        ("button", snake(v.button)),
        ("section", snake(v.section_header)),
        ("frame", snake(v.frame)),
        ("title", snake(v.title)),
        ("dot", snake(v.status_dot)),
        ("term-frame", snake(v.terminal_frame)),
        ("card", snake(v.card)),
        // The sign-in animation "Match skin" plays: `real_blood`, else none.
        ("unlock", v.unlock.map_or("none", |u| u.key()).to_string()),
    ]
}

/// The wording a skin changes: key and its words.
pub fn changed_strings(strings: &Strings) -> Vec<(String, String)> {
    default_strings()
        .keys()
        .filter_map(|k| {
            let said = strings.get(k, false);
            (said != strings.get(k, true)).then(|| (k.clone(), said.to_string()))
        })
        .collect()
}

/// What the web page needs to show a skin (#112): it reads no TOML.
pub fn summary(skin: &Skin) -> opnterm_core::look::SkinSummary {
    let rgba = |c: Rgba| [c.r, c.g, c.b, c.a];
    let t = &skin.tokens;
    let mut colors: Vec<(String, [u8; 4])> = t
        .colors
        .iter()
        .map(|(k, v)| (k.clone(), rgba(*v)))
        .collect();
    // `meter` always resolved (else the accent), for the web page.
    if !t.colors.contains_key("meter") {
        colors.push(("meter".to_string(), rgba(t.meter())));
    }
    opnterm_core::look::SkinSummary {
        name: skin.manifest.name.clone(),
        colors,
        ansi: skin.ansi.iter().map(|c| rgba(*c)).collect(),
        highlight: Slot::ALL
            .iter()
            .map(|s| rgba(skin.highlight_color(*s)))
            .collect(),
        ui_font: t.ui_font.clone(),
        mono_font: t.mono_font.clone(),
        display_font: t.display_font.clone().unwrap_or_else(|| t.ui_font.clone()),
        ui_size: t.ui_size,
        radius: t.radius,
        variants: page_variants(&skin.variants)
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        strings: changed_strings(&skin.strings),
    }
}

/// An imported skin's files, ready to sync: `None` if they don't read.
pub fn synced_skin(
    id: &str,
    skin_toml: String,
    strings_toml: Option<String>,
) -> Option<opnterm_core::look::SyncedSkin> {
    let loaded = parse_skin(&skin_toml, strings_toml.as_deref()).ok()?;
    Some(opnterm_core::look::SyncedSkin {
        id: id.to_string(),
        summary: Some(summary(&loaded.skin)),
        skin_toml,
        strings_toml,
    })
}

/// The colour themes' authors and licences, for the About screen:
/// `(theme, credit, licence)`.
pub fn theme_credits() -> Vec<(String, String, String)> {
    themes()
        .iter()
        .map(|b| {
            let m = builtin(*b).skin.manifest;
            (m.name, m.author, m.license)
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct LoadedSkin {
    pub skin: Skin,
    pub warnings: Vec<SkinWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkinError {
    Toml(String),
    MissingColor(String),
    BadColor(String),
    TooNew(String),
}

impl std::fmt::Display for SkinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SkinError::Toml(e) => write!(f, "invalid skin file: {e}"),
            SkinError::MissingColor(k) => write!(f, "skin is missing required color '{k}'"),
            SkinError::BadColor(k) => write!(f, "invalid color value: {k}"),
            SkinError::TooNew(v) => write!(f, "skin needs OpnTerm {v} or newer"),
        }
    }
}
impl std::error::Error for SkinError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    DefaultDark,
    DefaultLight,
    /// The original cyan Default Dark, kept for those who prefer it.
    Classic,
    Copper,
    Cursed,
    // Colour themes (#112): well-known palettes on the default layout.
    Dracula,
    CatppuccinMocha,
    CatppuccinLatte,
    Nord,
    SolarizedDark,
    SolarizedLight,
    TokyoNight,
    OneDark,
    GruvboxDark,
    GruvboxLight,
}

impl Builtin {
    /// The id used in settings and `.opnskin` exports.
    pub fn key(self) -> &'static str {
        match self {
            Builtin::DefaultDark => "default-dark",
            Builtin::DefaultLight => "default-light",
            Builtin::Classic => "classic",
            Builtin::Copper => "copper",
            Builtin::Cursed => "cursed",
            Builtin::Dracula => "dracula",
            Builtin::CatppuccinMocha => "catppuccin-mocha",
            Builtin::CatppuccinLatte => "catppuccin-latte",
            Builtin::Nord => "nord",
            Builtin::SolarizedDark => "solarized-dark",
            Builtin::SolarizedLight => "solarized-light",
            Builtin::TokyoNight => "tokyo-night",
            Builtin::OneDark => "one-dark",
            Builtin::GruvboxDark => "gruvbox-dark",
            Builtin::GruvboxLight => "gruvbox-light",
        }
    }

    /// The name Settings shows (the skin's manifest name).
    pub fn title(self) -> &'static str {
        match self {
            Builtin::DefaultDark => "Default Dark",
            Builtin::DefaultLight => "Default Light",
            Builtin::Classic => "Classic",
            Builtin::Copper => "Copper Circuit",
            Builtin::Cursed => "Cursed",
            Builtin::Dracula => "Dracula",
            Builtin::CatppuccinMocha => "Catppuccin Mocha",
            Builtin::CatppuccinLatte => "Catppuccin Latte",
            Builtin::Nord => "Nord",
            Builtin::SolarizedDark => "Solarized Dark",
            Builtin::SolarizedLight => "Solarized Light",
            Builtin::TokyoNight => "Tokyo Night",
            Builtin::OneDark => "One Dark",
            Builtin::GruvboxDark => "Gruvbox Dark",
            Builtin::GruvboxLight => "Gruvbox Light",
        }
    }

    /// A colour theme (Dracula, Nord…) rather than a skin with its own
    /// layout: it sets colours only and uses the default layout.
    pub fn is_theme(self) -> bool {
        !SKINS.contains(&self)
    }

    pub fn from_key(key: &str) -> Option<Builtin> {
        builtins().iter().copied().find(|b| b.key() == key)
    }

    pub(crate) fn sources(self) -> (&'static str, Option<&'static str>) {
        match self {
            Builtin::DefaultDark => (
                include_str!("../skins/default-dark/skin.toml"),
                Some(include_str!("../skins/default-dark/strings.toml")),
            ),
            Builtin::DefaultLight => (include_str!("../skins/default-light/skin.toml"), None),
            Builtin::Classic => (include_str!("../skins/classic/skin.toml"), None),
            Builtin::Copper => (include_str!("../skins/copper/skin.toml"), None),
            Builtin::Cursed => (
                include_str!("../skins/cursed/skin.toml"),
                Some(include_str!("../skins/cursed/strings.toml")),
            ),
            Builtin::Dracula => (include_str!("../skins/dracula/skin.toml"), None),
            Builtin::CatppuccinMocha => (include_str!("../skins/catppuccin-mocha/skin.toml"), None),
            Builtin::CatppuccinLatte => (include_str!("../skins/catppuccin-latte/skin.toml"), None),
            Builtin::Nord => (include_str!("../skins/nord/skin.toml"), None),
            Builtin::SolarizedDark => (include_str!("../skins/solarized-dark/skin.toml"), None),
            Builtin::SolarizedLight => (include_str!("../skins/solarized-light/skin.toml"), None),
            Builtin::TokyoNight => (include_str!("../skins/tokyo-night/skin.toml"), None),
            Builtin::OneDark => (include_str!("../skins/one-dark/skin.toml"), None),
            Builtin::GruvboxDark => (include_str!("../skins/gruvbox-dark/skin.toml"), None),
            Builtin::GruvboxLight => (include_str!("../skins/gruvbox-light/skin.toml"), None),
        }
    }
}

/// The skins with their own layout, in the order Settings lists them.
const SKINS: &[Builtin] = &[
    Builtin::DefaultDark,
    Builtin::DefaultLight,
    Builtin::Classic,
    Builtin::Copper,
    Builtin::Cursed,
];

/// The colour themes, in the order Settings lists them.
const THEMES: &[Builtin] = &[
    Builtin::Dracula,
    Builtin::CatppuccinMocha,
    Builtin::CatppuccinLatte,
    Builtin::Nord,
    Builtin::SolarizedDark,
    Builtin::SolarizedLight,
    Builtin::TokyoNight,
    Builtin::OneDark,
    Builtin::GruvboxDark,
    Builtin::GruvboxLight,
];

/// Every built-in: the skins, then the colour themes.
pub fn builtins() -> &'static [Builtin] {
    static ALL: std::sync::OnceLock<Vec<Builtin>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| SKINS.iter().chain(THEMES).copied().collect())
}

/// The skins with their own layout.
pub fn skins() -> &'static [Builtin] {
    SKINS
}

/// The colour themes (#112).
pub fn themes() -> &'static [Builtin] {
    THEMES
}

#[derive(Deserialize)]
struct RawTokens {
    ui_font: String,
    mono_font: String,
    ui_size: f32,
    mono_size: f32,
    radius: f32,
    #[serde(default)]
    display_font: Option<String>,
}

#[derive(Deserialize)]
struct RawSkin {
    manifest: Manifest,
    tokens: RawTokens,
    colors: BTreeMap<String, String>,
    #[serde(default)]
    variants: Variants,
    ansi: Vec<String>,
    #[serde(default)]
    highlight: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RawStrings {
    #[serde(default)]
    strings: BTreeMap<String, String>,
}

/// Parse a skin from TOML text plus optional strings TOML.
pub fn parse_skin(skin_toml: &str, strings_toml: Option<&str>) -> Result<LoadedSkin, SkinError> {
    let raw: RawSkin = toml::from_str(skin_toml).map_err(|e| SkinError::Toml(e.to_string()))?;
    let min = semver::Version::parse(&raw.manifest.min_app_version)
        .map_err(|e| SkinError::Toml(format!("min_app_version: {e}")))?;
    let app = semver::Version::parse(opnterm_core::VERSION)
        .map_err(|e| SkinError::Toml(format!("app version: {e}")))?;
    if min > app {
        return Err(SkinError::TooNew(raw.manifest.min_app_version.clone()));
    }
    let mut colors = BTreeMap::new();
    for (k, v) in &raw.colors {
        colors.insert(k.clone(), Rgba::parse(v)?);
    }
    for k in tokens::REQUIRED_COLORS {
        if !colors.contains_key(*k) {
            return Err(SkinError::MissingColor((*k).to_string()));
        }
    }
    if raw.ansi.len() != 16 {
        return Err(SkinError::Toml(format!(
            "ansi must have 16 colors, found {}",
            raw.ansi.len()
        )));
    }
    let mut ansi = [Rgba::default(); 16];
    for (i, s) in raw.ansi.iter().enumerate() {
        ansi[i] = Rgba::parse(s)?;
    }
    // Unknown slot names are ignored so a skin made for a newer app loads.
    let mut highlight = BTreeMap::new();
    for (k, v) in &raw.highlight {
        if let Some(slot) = Slot::from_key(k) {
            highlight.insert(slot, Rgba::parse(v)?);
        }
    }
    let strings = match strings_toml {
        Some(t) => {
            let rs: RawStrings = toml::from_str(t).map_err(|e| SkinError::Toml(e.to_string()))?;
            Strings::new(rs.strings)
        }
        None => Strings::default(),
    };
    let skin = Skin {
        manifest: raw.manifest,
        tokens: Tokens {
            colors,
            ui_font: raw.tokens.ui_font,
            mono_font: raw.tokens.mono_font,
            ui_size: raw.tokens.ui_size,
            mono_size: raw.tokens.mono_size,
            radius: raw.tokens.radius,
            display_font: raw.tokens.display_font,
        },
        variants: raw.variants,
        strings,
        ansi,
        highlight,
    };
    let mut warnings = contrast::check(&skin.tokens);
    if let Some(bg) = skin.tokens.colors.get("bg") {
        warnings.extend(contrast::check_highlight(*bg, |s| skin.highlight_color(s)));
    }
    Ok(LoadedSkin { skin, warnings })
}

/// Load `skin.toml` (required) and `strings.toml` (optional) from a directory.
#[cfg(feature = "package")]
pub fn load_skin_dir(dir: &Path) -> Result<LoadedSkin, SkinError> {
    let skin_toml = std::fs::read_to_string(dir.join("skin.toml"))
        .map_err(|e| SkinError::Toml(format!("skin.toml: {e}")))?;
    let strings_toml = match std::fs::read_to_string(dir.join("strings.toml")) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(SkinError::Toml(format!("strings.toml: {e}"))),
    };
    parse_skin(&skin_toml, strings_toml.as_deref())
}

pub fn builtin(which: Builtin) -> LoadedSkin {
    let (skin, strings) = which.sources();
    parse_skin(skin, strings).expect("built-in skin must be valid")
}
