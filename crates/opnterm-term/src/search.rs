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
        let fold = |c: char| -> Vec<char> {
            if case_sensitive {
                vec![c]
            } else {
                c.to_lowercase().collect()
            }
        };
        let pat: Vec<char> = needle.chars().flat_map(fold).collect();
        let mut out = Vec::new();
        for line in self.first_line()..=self.last_line() {
            // (char, column) per non-spacer cell, expanded by case folding.
            let mut hay: Vec<(char, u16)> = Vec::new();
            for (col, ch) in self.line_cells(line) {
                for f in fold(ch) {
                    hay.push((f, col));
                }
            }
            if hay.len() < pat.len() {
                continue;
            }
            let mut i = 0;
            while i + pat.len() <= hay.len() {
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
