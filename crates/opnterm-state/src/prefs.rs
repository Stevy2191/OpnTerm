// SPDX-License-Identifier: GPL-3.0-or-later
//! Terminal preferences. Placeholder until Settings land (Task 23): the
//! values are the defaults, read through one struct so Settings can supply
//! them later without touching the terminal view.

/// Default scrollback, in lines.
pub const DEFAULT_SCROLLBACK: u32 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalPrefs {
    /// Option (Alt) sends ESC-prefixed keys instead of composed characters.
    pub option_as_meta: bool,
    /// Lines of scrollback per terminal.
    pub scrollback: u32,
}

impl TerminalPrefs {
    pub const DEFAULT: TerminalPrefs = TerminalPrefs {
        option_as_meta: true,
        scrollback: DEFAULT_SCROLLBACK,
    };
}

impl Default for TerminalPrefs {
    fn default() -> Self {
        Self::DEFAULT
    }
}
