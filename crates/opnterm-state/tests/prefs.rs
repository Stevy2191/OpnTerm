// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_state::{DEFAULT_SCROLLBACK, TerminalPrefs};

#[test]
fn terminal_prefs_defaults() {
    let p = TerminalPrefs::default();
    assert!(p.option_as_meta);
    assert_eq!(p.scrollback, 10_000);
    assert_eq!(DEFAULT_SCROLLBACK, 10_000);
}
