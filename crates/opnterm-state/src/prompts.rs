// SPDX-License-Identifier: GPL-3.0-or-later
//! Rules for the unknown-host-key dialog. The dialog can appear while the
//! user is typing elsewhere, so a stray key must never trust a key.

use std::time::Duration;

/// Trust is ignored for this long after the dialog appears.
pub const TRUST_DELAY: Duration = Duration::from_secs(1);

/// Whether a Trust activation `elapsed` after the dialog appeared counts.
pub fn trust_allowed(elapsed: Duration) -> bool {
    elapsed >= TRUST_DELAY
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyAnswer {
    Trust,
    Cancel,
}

/// What a key press in the host-key dialog does. Plain Enter and Space do
/// nothing; Escape cancels; ⌘↩ (Ctrl+Enter off macOS) trusts, once
/// [`TRUST_DELAY`] has passed.
pub fn host_key_keypress(key: &str, secondary: bool, elapsed: Duration) -> Option<HostKeyAnswer> {
    match key {
        "escape" => Some(HostKeyAnswer::Cancel),
        "enter" if secondary && trust_allowed(elapsed) => Some(HostKeyAnswer::Trust),
        _ => None,
    }
}
