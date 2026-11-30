// SPDX-License-Identifier: GPL-3.0-or-later
//! Profiles shipped with the app.

use std::sync::OnceLock;

use crate::{Profile, parse_profile};

const SOURCES: [&str; 3] = [
    include_str!("../profiles/cisco-ios.toml"),
    include_str!("../profiles/junos.toml"),
    include_str!("../profiles/linux.toml"),
];

/// The built-in profiles, in detection order (Cisco, Junos, Linux).
pub fn builtin_profiles() -> &'static [Profile] {
    static PROFILES: OnceLock<Vec<Profile>> = OnceLock::new();
    PROFILES.get_or_init(|| {
        SOURCES
            .iter()
            .map(|s| parse_profile(s).expect("built-in profile is valid"))
            .collect()
    })
}
