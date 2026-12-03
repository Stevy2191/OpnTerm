// SPDX-License-Identifier: GPL-3.0-or-later
//! Unlock and sign-in animations: the shared list (ids, names, timings) the
//! app and the web client both offer, the setting that picks one, and the
//! skin's `unlock` variant. No drawing here: each client draws them itself.
//!
//! Every animation is at most [`MAX_DURATION_MS`] long and plays over the
//! change from the unlock (or sign-in) screen to the Dashboard; the work is
//! done before it starts, so it never delays anything.

use serde::Deserialize;

/// The longest an animation may last (the plan's limit).
pub const MAX_DURATION_MS: u32 = 3500;

/// One animation. Also the value of a skin's `unlock` variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlockStyle {
    /// The card heats from copper to white-hot and melts; a molten front
    /// pours down over the Dashboard, which cools to its colours (default).
    MoltenPour,
    /// Boot lines, then a jagged seam splits the screen and the halves peel
    /// apart with sparks.
    TornOpen,
    /// A gauge needle climbs, gears spin up, the screen judders and steam
    /// bursts in, then clears (Steampunk).
    PressureRelease,
    /// Blood drips from a pool at the top, floods the screen and drains off
    /// the bottom, leaving fading streaks (Cursed).
    RealBlood,
    /// Current runs around the card, circuit traces shoot to the screen's
    /// edges, and a polished copper sheet sweeps across and lifts away
    /// (Copper Circuit).
    LiveWire,
}

/// A named part of an animation, in milliseconds from its start. Phases
/// may overlap (the card still melts while the pour starts).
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

const MOLTEN_POUR: AnimationInfo = AnimationInfo {
    style: UnlockStyle::MoltenPour,
    name: "Molten pour",
    duration_ms: 3300,
    phases: &[
        phase("heat", 0, 1100),
        phase("melt", 1000, 1700),
        phase("pour", 1500, 2600),
        phase("cool", 1500, 3300),
    ],
};

const TORN_OPEN: AnimationInfo = AnimationInfo {
    style: UnlockStyle::TornOpen,
    name: "Torn open",
    duration_ms: 2550,
    phases: &[
        phase("boot", 0, 1500),
        phase("seam", 1500, 2400),
        phase("tear", 1650, 2550),
        phase("sparks", 1500, 2500),
    ],
};

const PRESSURE_RELEASE: AnimationInfo = AnimationInfo {
    style: UnlockStyle::PressureRelease,
    name: "Pressure release",
    duration_ms: 3400,
    phases: &[
        phase("build", 0, 1250),
        phase("steam", 1250, 2150),
        phase("clear", 2150, 3400),
    ],
};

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

const LIVE_WIRE: AnimationInfo = AnimationInfo {
    style: UnlockStyle::LiveWire,
    name: "Live wire",
    duration_ms: 3450,
    phases: &[
        phase("charge", 0, 1650),
        phase("plate", 1650, 2550),
        phase("lift", 2550, 3450),
    ],
};

impl UnlockStyle {
    /// Every animation, in the order Settings lists them.
    pub const ALL: [UnlockStyle; 5] = [
        UnlockStyle::MoltenPour,
        UnlockStyle::TornOpen,
        UnlockStyle::PressureRelease,
        UnlockStyle::RealBlood,
        UnlockStyle::LiveWire,
    ];

    /// What plays when neither the setting nor the skin picks one.
    pub const DEFAULT: UnlockStyle = UnlockStyle::MoltenPour;

    pub fn info(self) -> &'static AnimationInfo {
        match self {
            UnlockStyle::MoltenPour => &MOLTEN_POUR,
            UnlockStyle::TornOpen => &TORN_OPEN,
            UnlockStyle::PressureRelease => &PRESSURE_RELEASE,
            UnlockStyle::RealBlood => &REAL_BLOOD,
            UnlockStyle::LiveWire => &LIVE_WIRE,
        }
    }

    /// The id written in `skin.toml` and `settings.json`.
    pub fn key(self) -> &'static str {
        match self {
            UnlockStyle::MoltenPour => "molten_pour",
            UnlockStyle::TornOpen => "torn_open",
            UnlockStyle::PressureRelease => "pressure_release",
            UnlockStyle::RealBlood => "real_blood",
            UnlockStyle::LiveWire => "live_wire",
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

/// Settings > Appearance > Unlock animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnlockAnimation {
    /// The skin's `unlock` variant, else [`UnlockStyle::DEFAULT`].
    #[default]
    MatchSkin,
    Off,
    Specific(UnlockStyle),
}

impl UnlockAnimation {
    /// Every choice, in the order Settings lists them.
    pub const ALL: [UnlockAnimation; 7] = [
        UnlockAnimation::MatchSkin,
        UnlockAnimation::Specific(UnlockStyle::MoltenPour),
        UnlockAnimation::Specific(UnlockStyle::TornOpen),
        UnlockAnimation::Specific(UnlockStyle::PressureRelease),
        UnlockAnimation::Specific(UnlockStyle::RealBlood),
        UnlockAnimation::Specific(UnlockStyle::LiveWire),
        UnlockAnimation::Off,
    ];

    /// The value written in `settings.json`.
    pub fn key(self) -> &'static str {
        match self {
            UnlockAnimation::MatchSkin => "match_skin",
            UnlockAnimation::Off => "off",
            UnlockAnimation::Specific(s) => s.key(),
        }
    }

    /// Reads a saved value; anything unknown (a typo, or an animation from
    /// a newer OpnTerm) is Match skin.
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

    /// What plays, given the skin's `unlock` variant: `None` for Off.
    pub fn resolve(self, skin: Option<UnlockStyle>) -> Option<UnlockStyle> {
        match self {
            UnlockAnimation::MatchSkin => Some(skin.unwrap_or(UnlockStyle::DEFAULT)),
            UnlockAnimation::Off => None,
            UnlockAnimation::Specific(s) => Some(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_animation_fits_the_limit_and_its_phases() {
        for s in UnlockStyle::ALL {
            let info = s.info();
            assert_eq!(info.style, s);
            assert!(info.duration_ms > 0 && info.duration_ms <= MAX_DURATION_MS);
            assert!(!info.phases.is_empty());
            for p in info.phases {
                assert!(p.start_ms < p.end_ms, "{} {}", s.key(), p.name);
                assert!(p.end_ms <= info.duration_ms, "{} {}", s.key(), p.name);
            }
            // The last phase ends with the animation.
            let end = info.phases.iter().map(|p| p.end_ms).max().unwrap();
            assert_eq!(end, info.duration_ms, "{}", s.key());
        }
    }

    #[test]
    fn keys_and_names_are_unique_and_round_trip() {
        let keys: std::collections::HashSet<_> = UnlockStyle::ALL.iter().map(|s| s.key()).collect();
        let names: std::collections::HashSet<_> =
            UnlockStyle::ALL.iter().map(|s| s.name()).collect();
        assert_eq!(keys.len(), 5);
        assert_eq!(names.len(), 5);
        for s in UnlockStyle::ALL {
            assert_eq!(UnlockStyle::from_key(s.key()), Some(s));
        }
        assert_eq!(
            UnlockStyle::ALL.map(|s| s.key()),
            [
                "molten_pour",
                "torn_open",
                "pressure_release",
                "real_blood",
                "live_wire"
            ]
        );
        for a in UnlockAnimation::ALL {
            assert_eq!(UnlockAnimation::from_key(a.key()), a);
        }
    }

    #[test]
    fn unknown_setting_values_are_match_skin() {
        assert_eq!(UnlockAnimation::from_key(""), UnlockAnimation::MatchSkin);
        assert_eq!(
            UnlockAnimation::from_key("confetti"),
            UnlockAnimation::MatchSkin
        );
        assert_eq!(UnlockAnimation::default(), UnlockAnimation::MatchSkin);
    }

    #[test]
    fn resolver() {
        use UnlockAnimation::*;
        use UnlockStyle::*;
        // Match skin: the skin's variant, else Molten pour.
        assert_eq!(MatchSkin.resolve(None), Some(MoltenPour));
        assert_eq!(MatchSkin.resolve(Some(RealBlood)), Some(RealBlood));
        assert_eq!(
            MatchSkin.resolve(Some(PressureRelease)),
            Some(PressureRelease)
        );
        // A specific choice wins over the skin.
        assert_eq!(Specific(TornOpen).resolve(Some(RealBlood)), Some(TornOpen));
        assert_eq!(Specific(LiveWire).resolve(None), Some(LiveWire));
        // Off plays nothing.
        assert_eq!(Off.resolve(Some(RealBlood)), None);
        assert_eq!(Off.resolve(None), None);
    }

    #[test]
    fn settings_list_order() {
        let labels = UnlockAnimation::ALL.map(|a| a.label());
        assert_eq!(
            labels,
            [
                "Match skin",
                "Molten pour",
                "Torn open",
                "Pressure release",
                "Real blood",
                "Live wire",
                "Off"
            ]
        );
    }

    #[test]
    fn phase_progress() {
        let p = UnlockStyle::LiveWire.phase("plate").unwrap();
        assert_eq!(p.progress(0.0), 0.0);
        assert_eq!(p.progress(1650.0), 0.0);
        assert!((p.progress(2100.0) - 0.5).abs() < 1e-6);
        assert_eq!(p.progress(9999.0), 1.0);
        assert!(p.contains(1650.0) && !p.contains(2550.0));
        assert!(UnlockStyle::MoltenPour.phase("nope").is_none());
    }

    #[test]
    fn built_in_skins_pick_their_animation() {
        use crate::{Builtin, builtin};
        let skin = |b| builtin(b).skin.variants.unlock;
        assert_eq!(skin(Builtin::Steampunk), Some(UnlockStyle::PressureRelease));
        assert_eq!(skin(Builtin::Cursed), Some(UnlockStyle::RealBlood));
        for b in [
            Builtin::DefaultDark,
            Builtin::DefaultLight,
            Builtin::Classic,
        ] {
            assert_eq!(skin(b), None, "{b:?}");
            assert_eq!(
                UnlockAnimation::MatchSkin.resolve(skin(b)),
                Some(UnlockStyle::MoltenPour)
            );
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
    fn skin_variant_parses_and_unknown_values_are_refused() {
        for s in UnlockStyle::ALL {
            let t = format!("{SKIN}[variants]\nunlock = \"{}\"\n", s.key());
            let skin = crate::parse_skin(&t, None).unwrap().skin;
            assert_eq!(skin.variants.unlock, Some(s));
        }
        let none = crate::parse_skin(SKIN, None).unwrap().skin;
        assert_eq!(none.variants.unlock, None);
        let bad = format!("{SKIN}[variants]\nunlock = \"confetti\"\n");
        assert!(crate::parse_skin(&bad, None).is_err());
        // A key this version does not know is ignored (as older apps ignore
        // `unlock`); only unknown values are refused.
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
