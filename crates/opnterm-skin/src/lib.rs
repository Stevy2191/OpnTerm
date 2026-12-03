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
    Steampunk,
    Cursed,
}

impl Builtin {
    /// The id used in settings and `.opnskin` exports.
    pub fn key(self) -> &'static str {
        match self {
            Builtin::DefaultDark => "default-dark",
            Builtin::DefaultLight => "default-light",
            Builtin::Classic => "classic",
            Builtin::Copper => "copper",
            Builtin::Steampunk => "steampunk",
            Builtin::Cursed => "cursed",
        }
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
            Builtin::Steampunk => (
                include_str!("../skins/steampunk/skin.toml"),
                Some(include_str!("../skins/steampunk/strings.toml")),
            ),
            Builtin::Cursed => (
                include_str!("../skins/cursed/skin.toml"),
                Some(include_str!("../skins/cursed/strings.toml")),
            ),
        }
    }
}

/// Every built-in skin, in the order Settings lists them.
pub fn builtins() -> &'static [Builtin] {
    &[
        Builtin::DefaultDark,
        Builtin::DefaultLight,
        Builtin::Classic,
        Builtin::Copper,
        Builtin::Steampunk,
        Builtin::Cursed,
    ]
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
