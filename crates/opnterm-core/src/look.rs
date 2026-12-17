// SPDX-License-Identifier: GPL-3.0-or-later
//! How the apps look (#112), synced per account: the theme (a skin or a
//! colour theme), the light and dark themes "System" switches between, an
//! accent colour and the terminal's theme. It is one record of the
//! account, filed under a hidden workspace id worked out from the account
//! ([`account_look_workspace`]): never listed as a workspace, and kept when
//! any workspace is deleted. Every device signed in to the account follows
//! it; a device can keep its own look instead (a setting of that device,
//! which never syncs). Older versions skip the record kinds they don't
//! know.
//!
//! Imported skins sync too, as their `skin.toml` and `strings.toml` only
//! ([`SyncedSkin`]): fonts and pictures stay on the device that imported
//! them, and other devices use the default fonts.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ids::{AccountId, WorkspaceId};

/// The theme value that follows the device's light or dark setting.
pub const SYSTEM: &str = "system";
/// The prefix of an imported skin's theme value (`user:<id>`).
pub const USER_PREFIX: &str = "user:";
/// The most an imported skin's synced files may hold, together.
pub const MAX_SKIN_BYTES: usize = 64 * 1024;

/// Skins that were removed, with the built-in that replaces each. A saved
/// theme key naming one loads the replacement and saves back its key.
pub const REMOVED_SKINS: &[(&str, &str)] = &[("steampunk", "default-dark")];

/// `key`, or the skin that replaced it if it was removed (Steampunk is
/// Default Dark now). Any other key, known or not, is returned as it is.
pub fn migrate_skin_key(key: &str) -> &str {
    REMOVED_SKINS
        .iter()
        .find(|(old, _)| *old == key)
        .map_or(key, |(_, new)| new)
}

fn migrated_key<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let key = String::deserialize(d)?;
    Ok(migrate_skin_key(&key).to_string())
}

/// [`migrate_skin_key`] for the light half of a "Match system" pair: a
/// removed skin there is the default light, not the default dark.
pub fn migrate_light_skin_key(key: &str) -> &str {
    match migrate_skin_key(key) {
        k if k != key => "default-light",
        k => k,
    }
}

fn migrated_light_key<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let key = String::deserialize(d)?;
    Ok(migrate_light_skin_key(&key).to_string())
}

fn migrated_opt_key<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.map(|k| migrate_skin_key(&k).to_string()))
}

/// The synced look. Theme values are keys: a built-in's (`dracula`,
/// `nord`), [`SYSTEM`], or `user:<id>` for an imported skin. A key
/// this version doesn't know shows the default and is kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    #[serde(deserialize_with = "migrated_key")]
    pub theme: String,
    /// What [`SYSTEM`] uses in light mode.
    #[serde(deserialize_with = "migrated_light_key")]
    pub light: String,
    /// What [`SYSTEM`] uses in dark mode.
    #[serde(deserialize_with = "migrated_key")]
    pub dark: String,
    /// `#rrggbb` on top of the theme; `None`: the theme's own.
    pub accent: Option<String>,
    /// The terminal's theme; `None`: the interface theme's colours.
    #[serde(deserialize_with = "migrated_opt_key")]
    pub terminal: Option<String>,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            theme: "default-dark".into(),
            light: "default-light".into(),
            dark: "default-dark".into(),
            accent: None,
            terminal: None,
        }
    }
}

impl Look {
    /// The theme in use, with "System" worked out.
    pub fn current(&self, system_dark: bool) -> &str {
        if self.theme == SYSTEM {
            if system_dark { &self.dark } else { &self.light }
        } else {
            &self.theme
        }
    }

    /// The accent as `#rrggbb` if it is one.
    pub fn accent_hex(&self) -> Option<&str> {
        self.accent.as_deref().filter(|a| is_hex_colour(a))
    }
}

/// The accent colours Settings offers, besides "Theme default": name
/// and `#rrggbb`. Each reads well with black or white text on it.
pub const ACCENT_SWATCHES: &[(&str, &str)] = &[
    ("Red", "#e04f4f"),
    ("Orange", "#e87b35"),
    ("Amber", "#e0a82e"),
    ("Lime", "#8cc13f"),
    ("Green", "#3fa85f"),
    ("Teal", "#2aa198"),
    ("Cyan", "#3bb4d8"),
    ("Blue", "#3d7fe0"),
    ("Indigo", "#6c6fd8"),
    ("Purple", "#9b5de0"),
    ("Pink", "#e05aa8"),
    ("Grey", "#8a939f"),
];

/// `#rrggbb` (any case).
pub fn is_hex_colour(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// A typed accent as kept: `#rrggbb` in lower case, from `rrggbb`,
/// `#rgb` or `#rrggbb`; `None` if it is not a colour.
pub fn clean_accent(text: &str) -> Option<String> {
    let t = text.trim();
    let h = t.strip_prefix('#').unwrap_or(t);
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let full = match h.len() {
        3 => h.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => h.to_string(),
        _ => return None,
    };
    Some(format!("#{}", full.to_ascii_lowercase()))
}

/// The hidden workspace id an account's look and skins are filed under.
/// It has no name record, so no app lists it as a workspace.
pub fn account_look_workspace(account: AccountId) -> WorkspaceId {
    WorkspaceId(Uuid::new_v5(&account.0, b"opnterm account look"))
}

/// The record id of the look: the same on every device.
pub fn look_id(ws: WorkspaceId) -> Uuid {
    Uuid::new_v5(&ws.0, b"opnterm look")
}

/// An imported skin, as synced: its id (the folder name it was imported
/// as), its two text files, and what the web page needs to show it
/// (which carries no TOML reader).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncedSkin {
    pub id: String,
    pub skin_toml: String,
    #[serde(default)]
    pub strings_toml: Option<String>,
    #[serde(default)]
    pub summary: Option<SkinSummary>,
}

/// A skin's colours, fonts, layout and wording, read from its files by
/// the device that syncs it. Colours are RGBA.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkinSummary {
    pub name: String,
    /// `[colors]`: key and colour.
    pub colors: Vec<(String, [u8; 4])>,
    pub ansi: Vec<[u8; 4]>,
    /// Output highlighting, in the highlight slots' order.
    pub highlight: Vec<[u8; 4]>,
    pub ui_font: String,
    pub mono_font: String,
    pub display_font: String,
    pub ui_size: f32,
    pub radius: f32,
    /// The layout: the page's `data-*` name and the value.
    pub variants: Vec<(String, String)>,
    /// The wording the skin changes.
    pub strings: Vec<(String, String)>,
}

impl SyncedSkin {
    /// Small enough to sync.
    pub fn fits(&self) -> bool {
        self.skin_toml.len() + self.strings_toml.as_ref().map_or(0, String::len) <= MAX_SKIN_BYTES
    }
}

/// The record id of an imported skin: the same on every device that
/// imports or receives it.
pub fn skin_id(ws: WorkspaceId, id: &str) -> Uuid {
    Uuid::new_v5(&ws.0, format!("opnterm skin {id}").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_saved_on_steampunk_reads_as_default_dark() {
        let old = r#"{"theme":"steampunk","light":"steampunk","dark":"steampunk","terminal":"steampunk"}"#;
        let l: Look = serde_json::from_str(old).unwrap();
        assert_eq!(l.theme, "default-dark");
        assert_eq!(l.light, "default-light");
        assert_eq!(l.dark, "default-dark");
        assert_eq!(l.terminal.as_deref(), Some("default-dark"));
        // Saving writes the new key.
        let saved = serde_json::to_string(&l).unwrap();
        assert!(!saved.contains("steampunk"), "{saved}");
        // Other keys, known or not, are kept as they are.
        let l: Look = serde_json::from_str(r#"{"theme":"from-the-future","dark":"nord"}"#).unwrap();
        assert_eq!(l.theme, "from-the-future");
        assert_eq!(l.dark, "nord");
        assert_eq!(migrate_skin_key("user:steampunk"), "user:steampunk");
    }

    #[test]
    fn system_switches_between_the_chosen_pair() {
        let mut l = Look {
            theme: SYSTEM.into(),
            light: "solarized-light".into(),
            dark: "nord".into(),
            ..Look::default()
        };
        assert_eq!(l.current(true), "nord");
        assert_eq!(l.current(false), "solarized-light");
        l.theme = "dracula".into();
        assert_eq!(l.current(false), "dracula");
    }

    #[test]
    fn accents_are_kept_as_lower_case_hex() {
        assert_eq!(clean_accent("#AbC"), Some("#aabbcc".into()));
        assert_eq!(clean_accent(" 3d7fe0 "), Some("#3d7fe0".into()));
        assert_eq!(clean_accent("#3d7fe"), None);
        assert_eq!(clean_accent("blue"), None);
        let l = Look {
            accent: Some("nope".into()),
            ..Look::default()
        };
        assert_eq!(l.accent_hex(), None);
    }

    #[test]
    fn an_older_or_newer_record_reads() {
        let l: Look = serde_json::from_str(r#"{"theme":"nord","sparkle":true}"#).unwrap();
        assert_eq!(l.theme, "nord");
        assert_eq!(l.dark, "default-dark");
        let a = AccountId(Uuid::new_v4());
        let ws = account_look_workspace(a);
        assert_eq!(ws, account_look_workspace(a));
        assert_ne!(ws.0, a.0);
        assert_eq!(look_id(ws), look_id(ws));
        assert_ne!(skin_id(ws, "a"), skin_id(ws, "b"));
    }
}
