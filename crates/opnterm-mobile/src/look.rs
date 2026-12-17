// SPDX-License-Identifier: GPL-3.0-or-later
//! Skins and colour themes on the phone (#112): the desktop's skins (their
//! colours: the layouts are for big screens), the colour themes, the
//! account's imported skins, an accent colour and a terminal theme. The
//! app keeps the choice in its preferences; the account's look follows
//! the account (see [`Core::account_look`]) unless the phone keeps its own.
//! Colours go to Kotlin as ARGB.

use opnterm_core::look::{Look, SyncedSkin, USER_PREFIX};
use opnterm_skin::{Builtin, Rgba, Skin, builtin};

use crate::core::Core;
use crate::error::MobileError;

/// The look as the app keeps it (as the account syncs it).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LookPrefs {
    /// A skin or theme key, `system`, or `user:<id>`.
    pub theme: String,
    /// What `system` uses in light and dark mode.
    pub light: String,
    pub dark: String,
    /// `#rrggbb`; `None`: the theme's own.
    pub accent: Option<String>,
    /// The terminal's theme; `None`: the interface's.
    pub terminal: Option<String>,
}

impl From<Look> for LookPrefs {
    fn from(l: Look) -> Self {
        LookPrefs {
            theme: l.theme,
            light: l.light,
            dark: l.dark,
            accent: l.accent,
            terminal: l.terminal,
        }
    }
}

impl From<LookPrefs> for Look {
    fn from(l: LookPrefs) -> Self {
        use opnterm_core::look::{migrate_light_skin_key, migrate_skin_key};
        // A removed skin (Steampunk) is its replacement, so a saved look
        // never carries it: Default Light in the light slot, else Default Dark.
        Look {
            theme: migrate_skin_key(&l.theme).to_string(),
            light: migrate_light_skin_key(&l.light).to_string(),
            dark: migrate_skin_key(&l.dark).to_string(),
            accent: l
                .accent
                .as_deref()
                .and_then(opnterm_core::look::clean_accent),
            terminal: l.terminal.map(|k| migrate_skin_key(&k).to_string()),
        }
    }
}

/// The interface's colours, ARGB.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UiColors {
    pub name: String,
    pub dark: bool,
    pub bg: u32,
    pub sidebar: u32,
    pub titlebar: u32,
    pub panel: u32,
    pub input: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_text: u32,
    pub accent_soft: u32,
    /// Usage rings and bars: the skin's `meter`, else its accent.
    pub meter: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    pub danger_bg: u32,
}

/// A terminal's colours, ARGB: background, text, cursor, selection and
/// the 16 ANSI colours.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TermColors {
    pub bg: u32,
    pub fg: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: Vec<u32>,
}

/// One choice in Settings.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThemeChoice {
    pub key: String,
    pub name: String,
    /// "skin", "theme" or "imported".
    pub kind: String,
    /// Background, terminal background, accent, then the terminal's red,
    /// green, yellow, blue and magenta (ARGB).
    pub preview: Vec<u32>,
}

/// An accent colour Settings offers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Swatch {
    pub name: String,
    pub hex: String,
    pub argb: u32,
}

pub(crate) fn argb(c: Rgba) -> u32 {
    (u32::from(c.a) << 24) | (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

fn color(skin: &Skin, key: &str) -> Rgba {
    skin.tokens
        .colors
        .get(key)
        .copied()
        .unwrap_or(Rgba::rgb(0x80, 0x80, 0x80))
}

pub(crate) fn term_colors(skin: &Skin) -> TermColors {
    let t = skin.term_colors();
    TermColors {
        bg: argb(t.bg),
        fg: argb(t.fg),
        cursor: argb(t.cursor),
        selection: argb(t.selection),
        ansi: skin.ansi.iter().map(|c| argb(*c)).collect(),
    }
}

fn ui_colors(skin: &Skin) -> UiColors {
    let c = |k: &str| argb(color(skin, k));
    UiColors {
        name: skin.manifest.name.clone(),
        dark: skin.is_dark(),
        bg: c("bg"),
        sidebar: c("bg.sidebar"),
        titlebar: c("bg.titlebar"),
        panel: c("bg.panel"),
        input: c("bg.input"),
        border: c("border"),
        text: c("text"),
        muted: c("text.muted"),
        accent: c("accent"),
        accent_text: c("accent.text"),
        accent_soft: c("accent.soft"),
        meter: argb(skin.tokens.meter()),
        success: c("success"),
        warning: c("warning"),
        danger: c("danger"),
        danger_bg: c("danger.bg"),
    }
}

fn preview(skin: &Skin) -> Vec<u32> {
    let t = skin.term_colors();
    [
        color(skin, "bg"),
        t.bg,
        color(skin, "accent"),
        skin.ansi[1],
        skin.ansi[2],
        skin.ansi[3],
        skin.ansi[4],
        skin.ansi[5],
    ]
    .into_iter()
    .map(argb)
    .collect()
}

/// The skins and themes the phone resolves keys against: the built-ins
/// and the account's imported skins (that this version can read).
pub(crate) struct Skins {
    imported: Vec<(String, Skin)>,
}

impl Skins {
    pub(crate) fn new(synced: &[SyncedSkin]) -> Skins {
        let imported = synced
            .iter()
            .filter_map(|s| {
                let l = opnterm_skin::parse_skin(&s.skin_toml, s.strings_toml.as_deref()).ok()?;
                Some((format!("{USER_PREFIX}{}", s.id), l.skin))
            })
            .collect();
        Skins { imported }
    }

    /// The skin `key` names; `None` for one this version doesn't know.
    fn find(&self, key: &str) -> Option<Skin> {
        // A removed skin (Steampunk) is its replacement (Default Dark).
        let key = opnterm_core::look::migrate_skin_key(key);
        Builtin::from_key(key).map(|b| builtin(b).skin).or_else(|| {
            self.imported
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, s)| s.clone())
        })
    }

    /// The interface's skin for `prefs`: "Match system" worked out, an
    /// unknown key gives the default for the system's mode.
    fn interface(&self, prefs: &LookPrefs, system_dark: bool) -> Skin {
        let look: Look = prefs.clone().into();
        let key = look.current(system_dark);
        self.find(key).unwrap_or_else(|| {
            builtin(if system_dark {
                Builtin::DefaultDark
            } else {
                Builtin::DefaultLight
            })
            .skin
        })
    }

    /// The skin with the terminal theme and the accent on top.
    pub(crate) fn chosen(&self, prefs: &LookPrefs, system_dark: bool) -> Skin {
        let mut skin = self.interface(prefs, system_dark);
        if let Some(t) = prefs.terminal.as_deref().and_then(|k| self.find(k)) {
            skin = skin.with_terminal_of(&t);
        }
        if let Some(a) = prefs
            .accent
            .as_deref()
            .and_then(opnterm_core::look::clean_accent)
            .and_then(|a| Rgba::parse(&a).ok())
        {
            skin = skin.with_accent(a);
        }
        skin
    }

    /// The terminal colours for a host: its own theme if it has one this
    /// version knows, else the app's.
    pub(crate) fn terminal(
        &self,
        prefs: &LookPrefs,
        system_dark: bool,
        host: Option<&str>,
    ) -> TermColors {
        match host.and_then(|k| self.find(k)) {
            Some(own) => term_colors(&own),
            None => term_colors(&self.chosen(prefs, system_dark)),
        }
    }

    fn choices(&self) -> Vec<ThemeChoice> {
        let builtins = opnterm_skin::builtins().iter().map(|b| {
            let s = builtin(*b).skin;
            ThemeChoice {
                key: b.key().to_string(),
                name: b.title().to_string(),
                kind: if b.is_theme() { "theme" } else { "skin" }.into(),
                preview: preview(&s),
            }
        });
        let imported = self.imported.iter().map(|(k, s)| ThemeChoice {
            key: k.clone(),
            name: s.manifest.name.clone(),
            kind: "imported".into(),
            preview: preview(s),
        });
        builtins.chain(imported).collect()
    }
}

/// The accent colours Settings offers, besides "Theme default".
#[uniffi::export]
pub fn accent_swatches() -> Vec<Swatch> {
    opnterm_skin::accent_swatches()
        .into_iter()
        .map(|(name, c)| Swatch {
            name: name.to_string(),
            hex: c.hex(),
            argb: argb(c),
        })
        .collect()
}

/// A typed accent as kept (`#rrggbb`), or `None` if it is not a colour.
#[uniffi::export]
pub fn clean_accent(text: String) -> Option<String> {
    opnterm_core::look::clean_accent(&text)
}

/// The colour themes' credits, for About: "Nord: … (MIT)".
#[uniffi::export]
pub fn theme_credits() -> Vec<String> {
    opnterm_skin::theme_credits()
        .into_iter()
        .map(|(name, who, licence)| format!("{name}: {who} ({licence})"))
        .collect()
}

/// The look before any setting: Match system with the default pair.
/// `prefs` as the synced look would hold it: a removed skin (Steampunk)
/// is its replacement.
#[uniffi::export]
pub fn migrated_look(prefs: LookPrefs) -> LookPrefs {
    Look::from(prefs).into()
}

#[uniffi::export]
pub fn default_look() -> LookPrefs {
    Look {
        theme: opnterm_core::look::SYSTEM.into(),
        ..Look::default()
    }
    .into()
}

impl Core {
    /// The imported skins of the unlocked accounts.
    pub(crate) fn skins(&self) -> Skins {
        let data = self.data();
        let mut synced = Vec::new();
        for a in data.accounts().iter().map(|r| r.id) {
            if let Ok(s) = data.account_skins(a) {
                synced.extend(s);
            }
        }
        Skins::new(&synced)
    }
}

#[uniffi::export]
impl Core {
    /// Every skin and theme to pick: the skins, the colour themes, then the
    /// account's imported skins.
    pub fn look_choices(&self) -> Vec<ThemeChoice> {
        self.skins().choices()
    }

    /// The interface's colours for `prefs`.
    pub fn ui_colors(&self, prefs: LookPrefs, system_dark: bool) -> UiColors {
        ui_colors(&self.skins().chosen(&prefs, system_dark))
    }

    /// The terminal's colours for `prefs`, or a host's own terminal theme.
    pub fn term_colors(
        &self,
        prefs: LookPrefs,
        system_dark: bool,
        host_theme: Option<String>,
    ) -> TermColors {
        self.skins()
            .terminal(&prefs, system_dark, host_theme.as_deref())
    }

    /// The account's look: of the first unlocked account that has one.
    pub fn account_look(&self) -> Option<LookPrefs> {
        let data = self.data();
        data.accounts()
            .iter()
            .find_map(|r| data.account_look(r.id).ok().flatten())
            .map(Into::into)
    }

    /// Saves a look changed on the phone for every unlocked account (it
    /// syncs with their next round).
    pub fn save_account_look(&self, prefs: LookPrefs) -> Result<(), MobileError> {
        let look: Look = prefs.into();
        let mut data = self.data();
        let accounts: Vec<_> = data
            .accounts()
            .iter()
            .map(|r| r.id)
            .filter(|a| data.is_account_unlocked(*a))
            .collect();
        for a in accounts {
            data.save_account_look(a, &look)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(theme: &str) -> LookPrefs {
        LookPrefs {
            theme: theme.into(),
            ..default_look()
        }
    }

    #[test]
    fn a_saved_look_never_carries_steampunk() {
        let p = LookPrefs {
            theme: "steampunk".into(),
            light: "steampunk".into(),
            dark: "steampunk".into(),
            accent: None,
            terminal: Some("steampunk".into()),
        };
        let l: Look = p.clone().into();
        assert_eq!(l.theme, "default-dark");
        assert_eq!(l.light, "default-light");
        assert_eq!(l.dark, "default-dark");
        assert_eq!(l.terminal.as_deref(), Some("default-dark"));
        let m = migrated_look(p);
        assert_eq!(m.theme, "default-dark");
        assert_eq!(m.light, "default-light");
    }

    #[test]
    fn meter_is_the_skin_meter_else_the_accent() {
        let skins = Skins::new(&[]);
        for key in ["nord", "cursed", "copper"] {
            let skin = skins.chosen(&prefs(key), true);
            let c = ui_colors(&skin);
            assert_eq!(c.meter, argb(skin.tokens.meter()), "{key}");
            if !skin.tokens.colors.contains_key("meter") {
                assert_eq!(c.meter, c.accent, "{key}");
            }
        }
    }

    #[test]
    fn themes_accent_and_terminal_resolve() {
        let skins = Skins::new(&[]);
        let nord = skins.chosen(&prefs("nord"), false);
        assert_eq!(ui_colors(&nord).bg, 0xff2e3440);
        assert!(ui_colors(&nord).dark);
        // System follows the pair.
        let sys = prefs("system");
        assert_eq!(ui_colors(&skins.chosen(&sys, true)).name, "Default Dark");
        assert_eq!(ui_colors(&skins.chosen(&sys, false)).name, "Default Light");
        // An accent on top, with readable text.
        let mut p = prefs("dracula");
        p.accent = Some("3d7fe0".into());
        let c = ui_colors(&skins.chosen(&p, true));
        assert_eq!(c.accent, 0xff3d7fe0);
        assert_eq!(c.accent_soft >> 24, 0x22);
        // A terminal theme apart from the interface, and a host's own.
        p.terminal = Some("gruvbox-dark".into());
        let t = skins.terminal(&p, true, None);
        assert_eq!(t.bg, 0xff282828);
        assert_eq!(t.ansi.len(), 16);
        let own = skins.terminal(&p, true, Some("solarized-light"));
        assert_eq!(own.bg, 0xfffdf6e3);
        let unknown = skins.terminal(&p, true, Some("aurora"));
        assert_eq!(unknown, t);
        // An unknown theme shows the default for the mode.
        assert_eq!(
            ui_colors(&skins.chosen(&prefs("aurora"), false)).name,
            "Default Light"
        );
    }

    #[test]
    fn a_saved_steampunk_is_default_dark_in_either_mode() {
        let skins = Skins::new(&[]);
        for dark in [true, false] {
            assert_eq!(
                ui_colors(&skins.chosen(&prefs("steampunk"), dark)).bg,
                ui_colors(&builtin(Builtin::DefaultDark).skin).bg
            );
        }
    }

    #[test]
    fn choices_list_skins_themes_and_imported_skins() {
        let src = include_str!("../../opnterm-skin/skins/copper/skin.toml")
            .replace("name = \"Copper Circuit\"", "name = \"My Copper\"");
        let synced = opnterm_skin::synced_skin("my-copper", src, None).unwrap();
        let skins = Skins::new(&[synced]);
        let c = skins.choices();
        assert!(c.iter().any(|t| t.key == "cursed" && t.kind == "skin"));
        assert!(c.iter().any(|t| t.key == "nord" && t.kind == "theme"));
        let mine = c.iter().find(|t| t.key == "user:my-copper").unwrap();
        assert_eq!(
            (mine.name.as_str(), mine.kind.as_str()),
            ("My Copper", "imported")
        );
        assert!(c.iter().all(|t| t.preview.len() == 8));
        assert_eq!(
            ui_colors(&skins.chosen(&prefs("user:my-copper"), true)).bg,
            ui_colors(&builtin(Builtin::Copper).skin).bg
        );
        assert_eq!(accent_swatches().len(), 12);
        assert_eq!(theme_credits().len(), opnterm_skin::themes().len());
        assert_eq!(clean_accent("#ABC".into()), Some("#aabbcc".into()));
    }
}
