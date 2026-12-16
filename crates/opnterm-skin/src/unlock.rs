// SPDX-License-Identifier: GPL-3.0-or-later
//! The unlock and sign-in animation: its shared description (id, name,
//! timings), the setting that picks it, and the skin's `unlock` variant.
//! Only Real Blood (Cursed) is left. No drawing here: each client draws it
//! itself.
//!
//! Every animation is at most [`MAX_DURATION_MS`] long and plays over the
//! change from the unlock (or sign-in) screen to the Dashboard; the work is
//! done before it starts, so it never delays anything.

use serde::Deserialize;

/// The longest an animation may last (the plan's limit).
pub const MAX_DURATION_MS: u32 = 3500;

/// One animation. Also the value of a skin's `unlock` variant. Only Real
/// Blood is left; a skin naming a removed one (`molten_pour`, `torn_open`,
/// `pressure_release`, `live_wire`) loads with no unlock animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlockStyle {
    /// Blood drips from a pool at the top, floods the screen and drains off
    /// the bottom, leaving fading streaks (Cursed).
    RealBlood,
}

/// A named part of an animation, in milliseconds from its start. Phases
/// may overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Phase {
    pub name: &'static str,
    pub start_ms: u32,
    pub end_ms: u32,
}

impl Phase {
    /// How far through this phase `t_ms` is, from 0 to 1 (0 before it
    /// starts, 1 after it ends).
    pub fn progress(&self, t_ms: f32) -> f32 {
        let len = (self.end_ms - self.start_ms).max(1) as f32;
        ((t_ms - self.start_ms as f32) / len).clamp(0.0, 1.0)
    }

    /// Whether `t_ms` falls within this phase.
    pub fn contains(&self, t_ms: f32) -> bool {
        t_ms >= self.start_ms as f32 && t_ms < self.end_ms as f32
    }
}

/// The shared description of an animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationInfo {
    pub style: UnlockStyle,
    /// What Settings shows.
    pub name: &'static str,
    /// The whole animation, in milliseconds.
    pub duration_ms: u32,
    pub phases: &'static [Phase],
}

const fn phase(name: &'static str, start_ms: u32, end_ms: u32) -> Phase {
    Phase {
        name,
        start_ms,
        end_ms,
    }
}

const REAL_BLOOD: AnimationInfo = AnimationInfo {
    style: UnlockStyle::RealBlood,
    name: "Real blood",
    duration_ms: 3400,
    phases: &[
        phase("drip", 0, 1250),
        phase("flood", 1250, 2150),
        phase("drain", 2150, 3400),
    ],
};

impl UnlockStyle {
    /// Every animation.
    pub const ALL: [UnlockStyle; 1] = [UnlockStyle::RealBlood];

    pub fn info(self) -> &'static AnimationInfo {
        match self {
            UnlockStyle::RealBlood => &REAL_BLOOD,
        }
    }

    /// The id written in `skin.toml` and `settings.json`.
    pub fn key(self) -> &'static str {
        match self {
            UnlockStyle::RealBlood => "real_blood",
        }
    }

    pub fn from_key(s: &str) -> Option<UnlockStyle> {
        Self::ALL.into_iter().find(|a| a.key() == s)
    }

    pub fn name(self) -> &'static str {
        self.info().name
    }

    pub fn duration_ms(self) -> u32 {
        self.info().duration_ms
    }

    /// A phase by name.
    pub fn phase(self, name: &str) -> Option<&'static Phase> {
        self.info().phases.iter().find(|p| p.name == name)
    }
}

/// Settings > Appearance > Unlock animation: Match skin or Off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnlockAnimation {
    /// The skin's `unlock` variant (Real Blood on Cursed); every other
    /// skin unlocks straight to the Dashboard.
    #[default]
    MatchSkin,
    Off,
    /// Real Blood always. Not offered in Settings; kept so an old
    /// `real_blood` setting reads as it did.
    Specific(UnlockStyle),
}

impl UnlockAnimation {
    /// The choices Settings lists, in order.
    pub const ALL: [UnlockAnimation; 2] = [UnlockAnimation::MatchSkin, UnlockAnimation::Off];

    /// The value written in `settings.json`.
    pub fn key(self) -> &'static str {
        match self {
            UnlockAnimation::MatchSkin => "match_skin",
            UnlockAnimation::Off => "off",
            UnlockAnimation::Specific(s) => s.key(),
        }
    }

    /// Reads a saved value; anything unknown or removed (`molten_pour`,
    /// `torn_open`, `pressure_release`, `live_wire`, a typo, or one from a
    /// newer OpnTerm) is Match skin.
    pub fn from_key(s: &str) -> UnlockAnimation {
        match s {
            "off" => UnlockAnimation::Off,
            _ => UnlockStyle::from_key(s).map_or(UnlockAnimation::MatchSkin, Self::Specific),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            UnlockAnimation::MatchSkin => "Match skin",
            UnlockAnimation::Off => "Off",
            UnlockAnimation::Specific(s) => s.name(),
        }
    }

    /// What plays, given the skin's `unlock` variant: `None` for no
    /// animation.
    pub fn resolve(self, skin: Option<UnlockStyle>) -> Option<UnlockStyle> {
        match self {
            UnlockAnimation::MatchSkin => skin,
            UnlockAnimation::Off => None,
            UnlockAnimation::Specific(s) => Some(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_animation_fits_the_limit_and_its_phases() {
        for s in UnlockStyle::ALL {
            let info = s.info();
            assert_eq!(info.style, s);
            assert!(info.duration_ms > 0 && info.duration_ms <= MAX_DURATION_MS);
            assert!(!info.phases.is_empty());
            for p in info.phases {
                assert!(p.start_ms < p.end_ms, "{} {}", s.key(), p.name);
                assert!(p.end_ms <= info.duration_ms, "{} {}", s.key(), p.name);
            }
            let end = info.phases.iter().map(|p| p.end_ms).max().unwrap();
            assert_eq!(end, info.duration_ms, "{}", s.key());
        }
    }

    #[test]
    fn only_real_blood_is_left() {
        assert_eq!(UnlockStyle::ALL.map(|s| s.key()), ["real_blood"]);
        assert_eq!(
            UnlockStyle::from_key("real_blood"),
            Some(UnlockStyle::RealBlood)
        );
        for gone in ["molten_pour", "torn_open", "pressure_release", "live_wire"] {
            assert_eq!(UnlockStyle::from_key(gone), None, "{gone}");
        }
        for a in UnlockAnimation::ALL {
            assert_eq!(UnlockAnimation::from_key(a.key()), a);
        }
    }

    #[test]
    fn saved_setting_values() {
        use UnlockAnimation::*;
        assert_eq!(UnlockAnimation::from_key(""), MatchSkin);
        assert_eq!(UnlockAnimation::from_key("confetti"), MatchSkin);
        assert_eq!(UnlockAnimation::default(), MatchSkin);
        assert_eq!(UnlockAnimation::from_key("match_skin"), MatchSkin);
        assert_eq!(UnlockAnimation::from_key("off"), Off);
        for gone in ["molten_pour", "torn_open", "pressure_release", "live_wire"] {
            assert_eq!(UnlockAnimation::from_key(gone), MatchSkin, "{gone}");
        }
        // Real blood still reads as it did: always Real blood.
        assert_eq!(
            UnlockAnimation::from_key("real_blood"),
            Specific(UnlockStyle::RealBlood)
        );
        assert_eq!(
            UnlockAnimation::from_key("real_blood").resolve(None),
            Some(UnlockStyle::RealBlood)
        );
    }

    #[test]
    fn resolver() {
        use UnlockAnimation::*;
        use UnlockStyle::*;
        // Match skin plays Real blood only for a skin that asks for it.
        assert_eq!(MatchSkin.resolve(None), None);
        assert_eq!(MatchSkin.resolve(Some(RealBlood)), Some(RealBlood));
        assert_eq!(Off.resolve(Some(RealBlood)), None);
        assert_eq!(Off.resolve(None), None);
    }

    #[test]
    fn settings_list_order() {
        assert_eq!(
            UnlockAnimation::ALL.map(|a| a.label()),
            ["Match skin", "Off"]
        );
    }

    #[test]
    fn phase_progress() {
        let p = UnlockStyle::RealBlood.phase("flood").unwrap();
        assert_eq!(p.progress(0.0), 0.0);
        assert_eq!(p.progress(1250.0), 0.0);
        assert!((p.progress(1700.0) - 0.5).abs() < 1e-6);
        assert_eq!(p.progress(9999.0), 1.0);
        assert!(p.contains(1250.0) && !p.contains(2150.0));
        assert!(UnlockStyle::RealBlood.phase("nope").is_none());
    }

    #[test]
    fn built_in_skins_pick_their_animation() {
        use crate::{Builtin, builtin, builtins};
        for &b in builtins() {
            let unlock = builtin(b).skin.variants.unlock;
            if b == Builtin::Cursed {
                assert_eq!(unlock, Some(UnlockStyle::RealBlood));
            } else {
                assert_eq!(unlock, None, "{b:?}");
                assert_eq!(UnlockAnimation::MatchSkin.resolve(unlock), None);
            }
        }
    }

    const SKIN: &str = r##"ansi = ["#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#000000", "#ffffff"]
[manifest]
name = "T"
author = "T"
version = "1.0.0"
min_app_version = "0.1.0"
license = "MIT"
[tokens]
ui_font = "A"
mono_font = "B"
ui_size = 13.0
mono_size = 13.0
radius = 6.0
[colors]
"bg" = "#000000"
"bg.sidebar" = "#000000"
"bg.titlebar" = "#000000"
"bg.panel" = "#000000"
"bg.input" = "#000000"
"border" = "#333333"
"text" = "#ffffff"
"text.muted" = "#cccccc"
"accent" = "#ffffff"
"accent.text" = "#000000"
"accent.soft" = "#ffffff22"
"success" = "#00ff00"
"warning" = "#ffff00"
"danger" = "#ff0000"
"danger.bg" = "#330000"
"##;

    #[test]
    fn skin_variant_parses_and_removed_values_are_plain() {
        let t = format!("{SKIN}[variants]\nunlock = \"real_blood\"\n");
        let skin = crate::parse_skin(&t, None).unwrap().skin;
        assert_eq!(skin.variants.unlock, Some(UnlockStyle::RealBlood));
        let none = crate::parse_skin(SKIN, None).unwrap().skin;
        assert_eq!(none.variants.unlock, None);
        // A removed or unknown value loads, with no animation.
        for v in ["pressure_release", "molten_pour", "live_wire", "confetti"] {
            let t = format!("{SKIN}[variants]\nunlock = \"{v}\"\n");
            let skin = crate::parse_skin(&t, None).unwrap().skin;
            assert_eq!(skin.variants.unlock, None, "{v}");
        }
        let later = format!("{SKIN}[variants]\nsomething_newer = \"x\"\n");
        assert!(crate::parse_skin(&later, None).is_ok());
    }

    #[test]
    fn the_variant_is_documented() {
        let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let keys = UnlockStyle::ALL.map(|s| s.key());
        let readme = flat(include_str!("../README.md"));
        let list = format!("`unlock` ({})", keys.join("|"));
        assert!(readme.contains(&list), "README: {list}");
        let docs = flat(include_str!("../../../docs/CUSTOMIZING.md"));
        let list = format!("`unlock` ({})", keys.join(", "));
        assert!(docs.contains(&list), "CUSTOMIZING.md: {list}");
    }
}
