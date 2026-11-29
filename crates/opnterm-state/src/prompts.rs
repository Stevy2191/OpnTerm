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

// ----- changed host key -----

use opnterm_core::repo::KnownHostEntry;

/// The entry that replaces the saved key after the user confirmed a changed
/// host key: the saved entry for `host:port` whose fingerprint is
/// `expected`, with the new fingerprint `got`. `None` when no such entry
/// is saved (nothing to replace).
pub fn mismatch_replacement(
    known: &[KnownHostEntry],
    host: &str,
    port: u16,
    expected: &str,
    got: &str,
) -> Option<KnownHostEntry> {
    let host = host.to_lowercase();
    known
        .iter()
        .find(|e| {
            e.host.to_lowercase() == host && e.port == port && e.fingerprint_sha256 == expected
        })
        .map(|e| KnownHostEntry {
            fingerprint_sha256: got.to_string(),
            ..e.clone()
        })
}
