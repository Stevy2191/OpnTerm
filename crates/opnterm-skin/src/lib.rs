// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Skin format: tokens, variants, strings, contrast validation, built-in skins.
pub mod contrast;
pub mod strings;
pub mod tokens;
pub mod variants;

pub use contrast::{SkinWarning, contrast_ratio};
pub use strings::{Strings, default_strings};
pub use tokens::{Rgba, Tokens};
pub use variants::{ButtonStyle, SectionHeaderStyle, StatusBarStyle, TabShape, Variants};

pub use opnterm_highlight::Slot;
use serde::Deserialize;
use std::collections::BTreeMap;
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
}

#[derive(Deserialize)]
struct RawTokens {
    ui_font: String,
    mono_font: String,
    ui_size: f32,
    mono_size: f32,
    radius: f32,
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
    let (skin, strings) = match which {
        Builtin::DefaultDark => (
            include_str!("../skins/default-dark/skin.toml"),
            Some(include_str!("../skins/default-dark/strings.toml")),
        ),
        Builtin::DefaultLight => (include_str!("../skins/default-light/skin.toml"), None),
    };
    parse_skin(skin, strings).expect("built-in skin must be valid")
}
