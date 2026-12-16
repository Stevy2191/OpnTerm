// SPDX-License-Identifier: GPL-3.0-or-later
use crate::SkinError;
use std::collections::BTreeMap;

pub const REQUIRED_COLORS: &[&str] = &[
    "bg",
    "bg.sidebar",
    "bg.titlebar",
    "bg.panel",
    "bg.input",
    "border",
    "text",
    "text.muted",
    "accent",
    "accent.text",
    "accent.soft",
    "success",
    "warning",
    "danger",
    "danger.bg",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Rgba { r, g, b, a: 255 }
    }

    /// Parse `#rrggbb` or `#rrggbbaa` (case-insensitive).
    pub fn parse(s: &str) -> Result<Rgba, SkinError> {
        let bad = || SkinError::BadColor(s.to_string());
        let h = s.strip_prefix('#').ok_or_else(bad)?;
        if !h.is_ascii() || (h.len() != 6 && h.len() != 8) {
            return Err(bad());
        }
        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map_err(|_| bad());
        Ok(Rgba {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if h.len() == 8 { byte(6)? } else { 255 },
        })
    }
    /// `#rrggbb` (the alpha left out).
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

#[derive(Debug, Clone)]
pub struct Tokens {
    pub colors: BTreeMap<String, Rgba>,
    pub ui_font: String,
    pub mono_font: String,
    pub ui_size: f32,
    pub mono_size: f32,
    pub radius: f32,
    /// Headings and the title in decorated skins (`None`: the UI font).
    pub display_font: Option<String>,
}

impl Tokens {
    /// The colour of usage rings, bars and gauges: the optional `meter`
    /// colour, else `accent`. Danger and warning colours still override it
    /// over a threshold.
    pub fn meter(&self) -> Rgba {
        self.colors
            .get("meter")
            .or_else(|| self.colors.get("accent"))
            .copied()
            .unwrap_or_default()
    }
}
