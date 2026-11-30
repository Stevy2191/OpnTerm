// SPDX-License-Identifier: GPL-3.0-or-later
//! The highlighting profiles on this Mac, shared by every terminal tab.

use std::sync::Arc;

use gpui::{App, Global};
use opnterm_state::ProfileLibrary;

/// The profile library, as a global. `generation` changes whenever the
/// library does, so tabs know to pick their profile again.
#[derive(Clone)]
pub struct Profiles {
    pub lib: Arc<ProfileLibrary>,
    pub generation: u64,
}

impl Global for Profiles {}

impl Profiles {
    /// The installed library (built-ins only before the app installs one).
    pub fn lib(cx: &App) -> Arc<ProfileLibrary> {
        cx.try_global::<Profiles>()
            .map(|p| p.lib.clone())
            .unwrap_or_else(|| Arc::new(ProfileLibrary::builtin_only()))
    }

    pub fn generation(cx: &App) -> u64 {
        cx.try_global::<Profiles>().map_or(0, |p| p.generation)
    }

    /// Replaces the library and redraws every window.
    pub fn install(lib: ProfileLibrary, cx: &mut App) {
        let generation = Profiles::generation(cx) + 1;
        cx.set_global(Profiles {
            lib: Arc::new(lib),
            generation,
        });
        cx.refresh_windows();
    }
}
