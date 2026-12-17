// SPDX-License-Identifier: GPL-3.0-or-later
//! The sign-in animation the web page plays, and which choice plays it.
//!
//! The only animation is Real Blood, which Cursed names in its `unlock`; the
//! setting is "Match skin" (the skin's own, so every other skin goes straight
//! in) or "Off". The admin sets the server's default; each person may choose
//! their own (`opnterm_proto::AccountPreferences`, kept on their account so
//! it follows them to other browsers). Values the page does not know (a
//! removed animation such as `molten_pour`, or one from a newer server) read
//! as Match skin. Nothing plays when the browser asks for reduced motion.
//! The page draws Real Blood in `static/style.css`.

use opnterm_proto::DEFAULT_SIGNIN_ANIMATION;

/// The id that turns the animation off.
pub const OFF: &str = "off";
/// The id for "the skin's own animation".
pub const MATCH_SKIN: &str = DEFAULT_SIGNIN_ANIMATION;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Animation {
    pub id: &'static str,
    pub name: &'static str,
    /// How long it plays (at most about 3.5 s, by the plan).
    pub ms: u32,
}

/// Cursed's animation. Still readable as a saved choice (it plays on any
/// skin), though the setting no longer lists it.
pub const REAL_BLOOD: Animation = Animation {
    id: "real_blood",
    name: "Real blood",
    ms: 2400,
};

/// The animations the page can draw.
pub const ANIMATIONS: [Animation; 1] = [REAL_BLOOD];

/// What the setting offers, in order: (id, label).
pub const CHOICES: [(&str, &str); 2] = [(MATCH_SKIN, "Match skin"), (OFF, "Off")];

/// The animation with `id`, if the page has it.
pub fn find(id: &str) -> Option<Animation> {
    ANIMATIONS.iter().copied().find(|a| a.id == id)
}

/// A saved or sent id as the page reads it: a known one as it is, anything
/// else (removed, a typo, a newer server's) as Match skin.
pub fn normalize(id: &str) -> &str {
    if id == OFF || find(id).is_some() {
        id
    } else {
        MATCH_SKIN
    }
}

/// The name to show for `id` (Match skin for an id the page does not know).
pub fn name_of(id: &str) -> &'static str {
    match normalize(id) {
        OFF => "Off",
        MATCH_SKIN => "Match skin",
        other => find(other).map_or("Match skin", |a| a.name),
    }
}

/// What plays after signing in: the person's own choice, else the server's
/// default, else Match skin. Match skin plays the skin's own `unlock`
/// (`skin_unlock`, from [`crate::look::Palette::unlock`]) and nothing for a
/// skin without one; "off" and reduced motion play nothing.
pub fn resolve(
    own: Option<&str>,
    server: Option<&str>,
    skin_unlock: Option<&str>,
    reduced_motion: bool,
) -> Option<Animation> {
    let id = normalize(own.or(server).unwrap_or(MATCH_SKIN));
    if reduced_motion || id == OFF {
        return None;
    }
    if id == MATCH_SKIN {
        return skin_unlock.and_then(find);
    }
    find(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_skin_plays_real_blood_only_for_a_skin_that_names_it() {
        assert_eq!(
            resolve(None, None, Some("real_blood"), false),
            Some(REAL_BLOOD)
        );
        assert_eq!(resolve(None, None, None, false), None);
        assert_eq!(resolve(None, Some(MATCH_SKIN), Some("none"), false), None);
        assert_eq!(
            resolve(Some(MATCH_SKIN), Some(OFF), Some("real_blood"), false),
            Some(REAL_BLOOD)
        );
    }

    #[test]
    fn own_choice_then_server_default() {
        assert_eq!(
            resolve(Some(OFF), Some(MATCH_SKIN), Some("real_blood"), false),
            None
        );
        assert_eq!(resolve(None, Some(OFF), Some("real_blood"), false), None);
        // A saved real_blood still reads: it plays on any skin.
        assert_eq!(
            resolve(Some("real_blood"), None, None, false),
            Some(REAL_BLOOD)
        );
        assert_eq!(
            resolve(None, Some("real_blood"), None, false),
            Some(REAL_BLOOD)
        );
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
            assert_eq!(resolve(Some(gone), None, None, false), None, "{gone}");
            assert_eq!(
                resolve(Some(gone), None, Some("real_blood"), false),
                Some(REAL_BLOOD),
                "{gone}"
            );
            assert_eq!(name_of(gone), "Match skin");
        }
    }

    #[test]
    fn reduced_motion_plays_nothing() {
        assert_eq!(
            resolve(Some("real_blood"), None, Some("real_blood"), true),
            None
        );
        assert_eq!(resolve(None, None, Some("real_blood"), true), None);
    }

    #[test]
    fn short_enough_and_valid_ids() {
        for a in ANIMATIONS {
            assert!(a.ms <= 3500, "{}", a.id);
            assert!(opnterm_proto::valid_animation_id(a.id));
        }
        for (id, _) in CHOICES {
            assert!(opnterm_proto::valid_animation_id(id));
        }
        assert_eq!(name_of(OFF), "Off");
        assert_eq!(name_of("real_blood"), "Real blood");
        assert_eq!(name_of(MATCH_SKIN), "Match skin");
    }
}
