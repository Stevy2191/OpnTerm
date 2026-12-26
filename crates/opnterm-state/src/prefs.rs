// SPDX-License-Identifier: GPL-3.0-or-later
//! Terminal preferences, built from the app settings
//! ([`crate::Settings::terminal_prefs`]) and handed to every terminal view.

use crate::scrollbar::ScrollBarMode;

/// Default scrollback, in lines.
pub const DEFAULT_SCROLLBACK: u32 = 10_000;

#[derive(Debug, Clone, PartialEq)]
pub struct TerminalPrefs {
    /// Option (Alt) sends ESC-prefixed keys instead of composed characters.
    pub option_as_meta: bool,
    /// Selecting text copies it.
    pub copy_on_select: bool,
    /// Right-click pastes (instead of opening the terminal menu).
    pub right_click_paste: bool,
    /// Pasting several lines asks first.
    pub warn_multiline_paste: bool,
    /// Lines of scrollback per terminal.
    pub scrollback: u32,
    /// Terminal font family; `None` uses the skin's.
    pub font_family: Option<String>,
    /// Terminal font size; `None` uses the skin's. A host's own font size
    /// wins over this.
    pub font_size: Option<f32>,
    /// Session logs start each line with the time.
    pub log_timestamps: bool,
    /// When the scroll bar shows.
    pub scroll_bar: ScrollBarMode,
    /// SSH tabs show the host's CPU, memory and `/` in the status bar.
    pub host_stats: bool,
}

impl TerminalPrefs {
    pub const DEFAULT: TerminalPrefs = TerminalPrefs {
        option_as_meta: true,
        copy_on_select: false,
        right_click_paste: false,
        warn_multiline_paste: true,
        log_timestamps: false,
        scrollback: DEFAULT_SCROLLBACK,
        font_family: None,
        font_size: None,
        scroll_bar: ScrollBarMode::WhenScrolling,
        host_stats: true,
    };
}

impl Default for TerminalPrefs {
    fn default() -> Self {
        Self::DEFAULT
    }
}
