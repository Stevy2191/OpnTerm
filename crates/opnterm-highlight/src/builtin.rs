// SPDX-License-Identifier: GPL-3.0-or-later
//! Profiles shipped with the app.

use std::sync::OnceLock;

use crate::{Profile, parse_profile};

const SOURCES: [&str; 6] = [
    include_str!("../profiles/cisco-ios.toml"),
    include_str!("../profiles/edgeswitch.toml"),
    include_str!("../profiles/junos.toml"),
    include_str!("../profiles/linux.toml"),
    include_str!("../profiles/macos.toml"),
    include_str!("../profiles/windows.toml"),
];

/// The built-in profiles, in detection order (Cisco, EdgeSwitch, Junos,
/// Linux, macOS, Windows). Linux comes before macOS: Linux sessions are far more common,
/// and the default macOS prompts never match the Linux ones.
pub fn builtin_profiles() -> &'static [Profile] {
    static PROFILES: OnceLock<Vec<Profile>> = OnceLock::new();
    PROFILES.get_or_init(|| {
        SOURCES
            .iter()
            .map(|s| parse_profile(s).expect("built-in profile is valid"))
            .collect()
    })
}
