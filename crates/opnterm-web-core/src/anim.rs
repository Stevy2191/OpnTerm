// SPDX-License-Identifier: GPL-3.0-or-later
//! The sign-in animations the web page offers, and which one plays.
//!
//! The admin sets the server's default; each person may choose their own
//! (`opnterm_proto::AccountPreferences`, kept on their account so it follows
//! them to other browsers). Ids the page does not know (a newer server or
//! app may offer more) play the default. Nothing plays when the browser asks
//! for reduced motion.
//!
//! This list stands in for the plan's shared list of animations (phase 3a);
//! the page draws each one in `static/style.css`, as a short placeholder until
//! phase 3c brings the real drawings.

use opnterm_proto::DEFAULT_SIGNIN_ANIMATION;

/// The id that turns the animation off.
pub const OFF: &str = "off";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Animation {
    pub id: &'static str,
    pub name: &'static str,
    /// How long it plays (at most about 3.5 s, by the plan).
    pub ms: u32,
}

pub const MOLTEN_POUR: Animation = Animation {
    id: DEFAULT_SIGNIN_ANIMATION,
    name: "Molten pour",
    ms: 1600,
};

pub const TORN_OPEN: Animation = Animation {
    id: "torn_open",
    name: "Torn open",
    ms: 1400,
};

/// What the page offers, the default first.
pub const ANIMATIONS: [Animation; 2] = [MOLTEN_POUR, TORN_OPEN];

/// The animation with `id`, if the page has it.
pub fn find(id: &str) -> Option<Animation> {
    ANIMATIONS.iter().copied().find(|a| a.id == id)
}

/// The name to show for `id` ("Off", or the default's name for an id the
/// page does not know).
pub fn name_of(id: &str) -> &'static str {
    if id == OFF {
        "Off"
    } else {
        find(id).unwrap_or(MOLTEN_POUR).name
    }
}

/// What plays after signing in: the person's own choice, else the server's
/// default, else Molten pour; nothing for "off" or with reduced motion.
pub fn resolve(own: Option<&str>, server: Option<&str>, reduced_motion: bool) -> Option<Animation> {
    let id = own.or(server).unwrap_or(DEFAULT_SIGNIN_ANIMATION);
    if reduced_motion || id == OFF {
        return None;
    }
    Some(find(id).unwrap_or(MOLTEN_POUR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_choice_then_server_default_then_molten_pour() {
        assert_eq!(resolve(None, None, false), Some(MOLTEN_POUR));
        assert_eq!(resolve(None, Some("torn_open"), false), Some(TORN_OPEN));
        assert_eq!(
            resolve(Some("molten_pour"), Some("torn_open"), false),
            Some(MOLTEN_POUR)
        );
        assert_eq!(resolve(Some(OFF), Some("torn_open"), false), None);
        assert_eq!(resolve(None, Some(OFF), false), None);
        // An id from a newer server plays the default.
        assert_eq!(resolve(Some("live_wire"), None, false), Some(MOLTEN_POUR));
    }

    #[test]
    fn reduced_motion_plays_nothing() {
        assert_eq!(resolve(Some("torn_open"), None, true), None);
        assert_eq!(resolve(None, None, true), None);
    }

    #[test]
    fn short_enough_and_valid_ids() {
        for a in ANIMATIONS {
            assert!(a.ms <= 3500, "{}", a.id);
            assert!(opnterm_proto::valid_animation_id(a.id));
        }
        assert!(opnterm_proto::valid_animation_id(OFF));
        assert_eq!(name_of(OFF), "Off");
        assert_eq!(name_of("torn_open"), "Torn open");
        assert_eq!(name_of("unknown"), "Molten pour");
    }
}
