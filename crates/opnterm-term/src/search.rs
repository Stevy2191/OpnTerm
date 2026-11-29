// SPDX-License-Identifier: GPL-3.0-or-later
//! Search and text extraction over scrollback + screen.
//!
//! Line convention (same as alacritty): `0` is the top screen row, negative
//! values are scrollback (`-1` is the newest history line).

use std::ops::Range;

use crate::model::TerminalModel;

/// A search hit. `line` uses the alacritty convention (0 = top screen row,
/// negative = scrollback); `cols` is the half-open column range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub line: i32,
    pub cols: Range<u16>,
}

impl TerminalModel {
    /// Find all occurrences of `needle` across scrollback and screen, oldest first.
    pub fn search(&self, needle: &str, case_sensitive: bool) -> Vec<Match> {
        if needle.is_empty() {
            return Vec::new();
        }
        // Case folding without a per-char allocation (this runs over the
        // whole scrollback on every keystroke in the search bar).
        let fold = |c: char, out: &mut Vec<char>| {
            if case_sensitive {
                out.push(c);
            } else if c.is_ascii() {
                out.push(c.to_ascii_lowercase());
            } else {
                out.extend(c.to_lowercase());
            }
        };
        let mut pat: Vec<char> = Vec::new();
        for c in needle.chars() {
            fold(c, &mut pat);
        }
        let mut out = Vec::new();
        // (char, column) per non-spacer cell, expanded by case folding.
        let mut hay: Vec<(char, u16)> = Vec::new();
        let mut folded: Vec<char> = Vec::new();
        for line in self.first_line()..=self.last_line() {
            hay.clear();
            self.for_each_cell(line, |col, ch| {
                folded.clear();
                fold(ch, &mut folded);
                hay.extend(folded.iter().map(|f| (*f, col)));
            });
            if hay.len() < pat.len() {
                continue;
            }
            let mut i = 0;
            while i + pat.len() <= hay.len() {
                if hay[i].0 != pat[0] {
                    i += 1;
                    continue;
                }
                if hay[i..i + pat.len()]
                    .iter()
                    .map(|h| h.0)
                    .eq(pat.iter().copied())
                {
                    let start = hay[i].1;
                    let last = hay[i + pat.len() - 1].1;
                    let width = self.cell_width(line, last);
                    out.push(Match {
                        line,
                        cols: start..last + width,
                    });
                    i += pat.len();
                } else {
                    i += 1;
                }
            }
        }
        out
    }

    /// Text between two `(line, col)` points (inclusive, either order). Trailing
    /// spaces are trimmed per line; soft-wrapped lines are joined without a newline.
    pub fn selection_text(&self, start: (i32, u16), end: (i32, u16)) -> String {
        let (s, e) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let (first, last) = (self.first_line(), self.last_line());
        let mut out = String::new();
        for line in s.0.max(first)..=e.0.min(last) {
            let from = if line == s.0 { s.1 } else { 0 };
            let to = if line == e.0 { e.1 } else { u16::MAX };
            let mut text = String::new();
            for (col, ch) in self.line_cells(line) {
                if col >= from && col <= to {
                    text.push(ch);
                    text.extend(self.line_zerowidth(line, col));
                }
            }
            let wrapped = self.line_wrapped(line);
            // A wrapped line is full to the edge: its trailing spaces are content.
            if wrapped && line < e.0.min(last) {
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end_matches(' '));
                if line < e.0.min(last) {
                    out.push('\n');
                }
            }
        }
        out
    }
}

/// State of the search bar: the query, its hits and the current hit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchState {
    pub query: String,
    pub matches: Vec<Match>,
    /// Index into `matches` of the current hit.
    pub active: Option<usize>,
}

impl SearchState {
    /// Replaces the hits; the current hit becomes the newest one (closest to
    /// the prompt), since searches usually look back from the bottom.
    pub fn set_matches(&mut self, matches: Vec<Match>) {
        self.active = matches.len().checked_sub(1);
        self.matches = matches;
    }

    /// Moves to the previous (older, further up) hit, wrapping around.
    pub fn older(&mut self) {
        let n = self.matches.len();
        if n == 0 {
            return;
        }
        self.active = Some(self.active.map_or(n - 1, |i| (i + n - 1) % n));
    }

    /// Moves to the next (newer, further down) hit, wrapping around.
    pub fn newer(&mut self) {
        let n = self.matches.len();
        if n == 0 {
            return;
        }
        self.active = Some(self.active.map_or(0, |i| (i + 1) % n));
    }

    pub fn active_match(&self) -> Option<&Match> {
        self.active.and_then(|i| self.matches.get(i))
    }

    /// The text moved up by `lines` (new output pushed it into history).
    pub fn shift_up(&mut self, lines: i32) {
        for m in &mut self.matches {
            m.line -= lines;
        }
    }

    /// "3/12", or "0/0" without hits.
    pub fn counter(&self) -> String {
        match self.active {
            Some(i) => format!("{}/{}", i + 1, self.matches.len()),
            None => format!("0/{}", self.matches.len()),
        }
    }
}
