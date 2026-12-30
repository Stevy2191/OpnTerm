// SPDX-License-Identifier: GPL-3.0-or-later
//! The sign-in animation setting, as the web page reads it.
//!
//! Once someone is in, Cursed plays Real Blood as the desktop app does
//! (`apps/opnterm-web/static/blood.js`), and on every other skin the torn
//! edge runs over the page (`static/tear.js`); "Off" turns both off. The setting is on the account and the admin sets the
//! server's default (`opnterm_proto::AccountPreferences`), so the desktop
//! app, which plays Real Blood on Cursed, follows it too. Stored values read
//! exactly as before: `real_blood` (saved by an older page) is known;
//! anything else (a removed animation such as `molten_pour`, or one from a
//! newer server) reads as Match skin.

use opnterm_proto::DEFAULT_SIGNIN_ANIMATION;

/// The id that turns the animation off.
pub const OFF: &str = "off";
/// The id for "the skin's own animation".
pub const MATCH_SKIN: &str = DEFAULT_SIGNIN_ANIMATION;
/// Cursed's animation: a saved choice the web still reads.
pub const REAL_BLOOD: &str = "real_blood";

/// What the setting offers, in order: (id, label).
pub const CHOICES: [(&str, &str); 2] = [(MATCH_SKIN, "Match skin"), (OFF, "Off")];

/// A saved or sent id as the page reads it: a known one as it is, anything
/// else (removed, a typo, a newer server's) as Match skin.
pub fn normalize(id: &str) -> &str {
    if id == OFF || id == REAL_BLOOD {
        id
    } else {
        MATCH_SKIN
    }
}

/// The name to show for `id` (Match skin for an id the page does not know).
pub fn name_of(id: &str) -> &'static str {
    match normalize(id) {
        OFF => "Off",
        REAL_BLOOD => "Real blood",
        _ => "Match skin",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_ids_read_as_they_are() {
        assert_eq!(normalize(OFF), OFF);
        assert_eq!(normalize(REAL_BLOOD), REAL_BLOOD);
        assert_eq!(normalize(MATCH_SKIN), MATCH_SKIN);
    }

    #[test]
    fn removed_and_unknown_ids_read_as_match_skin() {
        for gone in [
            "molten_pour",
            "torn_open",
            "pressure_release",
            "live_wire",
            "confetti",
            "",
        ] {
            assert_eq!(normalize(gone), MATCH_SKIN, "{gone}");
            assert_eq!(name_of(gone), "Match skin");
        }
    }

    #[test]
    fn choices_and_names() {
        for (id, _) in CHOICES {
            assert!(opnterm_proto::valid_animation_id(id));
        }
        assert!(opnterm_proto::valid_animation_id(REAL_BLOOD));
        assert_eq!(CHOICES.map(|c| c.1), ["Match skin", "Off"]);
        assert_eq!(name_of(OFF), "Off");
        assert_eq!(name_of(REAL_BLOOD), "Real blood");
        assert_eq!(name_of(MATCH_SKIN), "Match skin");
    }
}
