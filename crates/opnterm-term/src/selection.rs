// SPDX-License-Identifier: GPL-3.0-or-later
//! Mouse selection: simple (drag), word (double click) and line (triple
//! click), with range normalisation and expansion.
//!
//! Positions are `(line, col)` in the alacritty convention (0 = top screen
//! row, negative = scrollback), so a selection stays on its text while the
//! viewport scrolls.

use crate::model::TerminalModel;

/// `(line, col)`.
pub type GridPos = (i32, u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Simple,
    Word,
    Line,
}

impl SelectionKind {
    /// 1 click: simple, 2: word, 3 or more: line.
    pub fn from_clicks(count: usize) -> Self {
        match count {
            0 | 1 => SelectionKind::Simple,
            2 => SelectionKind::Word,
            _ => SelectionKind::Line,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub kind: SelectionKind,
    pub anchor: GridPos,
    pub head: GridPos,
}

/// An ordered, inclusive selection range after word/line expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelRange {
    pub start: GridPos,
    pub end: GridPos,
}

impl SelRange {
    pub fn contains(&self, line: i32, col: u16) -> bool {
        (line, col) >= self.start && (line, col) <= self.end
    }
}

impl Selection {
    pub fn new(kind: SelectionKind, at: GridPos) -> Self {
        Selection {
            kind,
            anchor: at,
            head: at,
        }
    }

    pub fn extend(&mut self, to: GridPos) {
        self.head = to;
    }

    /// A plain click without a drag selects nothing.
    pub fn is_empty(&self) -> bool {
        self.kind == SelectionKind::Simple && self.anchor == self.head
    }

    /// The text moved up by `lines` (new output pushed it into history).
    pub fn shift_up(&mut self, lines: i32) {
        self.anchor.0 -= lines;
        self.head.0 -= lines;
    }

    /// `(anchor, head)` in document order.
    fn ordered(&self) -> (GridPos, GridPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

/// Characters that belong to a "word" for double-click selection. Paths,
/// URLs, hostnames and `user@host` select as one word.
pub fn is_word_char(c: char) -> bool {
    !c.is_whitespace()
        && !matches!(
            c,
            '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '|' | ',' | ';'
        )
}

impl TerminalModel {
    /// Columns `(first, last)` (inclusive) of the word under `pos`. A
    /// non-word cell is its own "word".
    pub fn word_at(&self, pos: GridPos) -> (u16, u16) {
        let (line, col) = pos;
        if line < self.first_line() || line > self.last_line() {
            return (col, col);
        }
        let cells = self.line_cells(line);
        // The cell covering `col` (a wide char's spacer maps to the char).
        let Some(i) = cells.iter().rposition(|(c, _)| *c <= col) else {
            return (col, col);
        };
        let end_of = |j: usize| cells[j].0 + self.cell_width(line, cells[j].0) - 1;
        if !is_word_char(cells[i].1) {
            return (cells[i].0, end_of(i));
        }
        let mut a = i;
        while a > 0 && is_word_char(cells[a - 1].1) {
            a -= 1;
        }
        let mut b = i;
        while b + 1 < cells.len() && is_word_char(cells[b + 1].1) {
            b += 1;
        }
        (cells[a].0, end_of(b))
    }

    /// The selection's range after expansion, or `None` when it is empty.
    pub fn selection_range(&self, sel: &Selection) -> Option<SelRange> {
        if sel.is_empty() {
            return None;
        }
        let (a, b) = sel.ordered();
        let last_col = self.columns().saturating_sub(1) as u16;
        Some(match sel.kind {
            SelectionKind::Simple => SelRange { start: a, end: b },
            SelectionKind::Word => SelRange {
                start: (a.0, self.word_at(a).0),
                end: (b.0, self.word_at(b).1),
            },
            SelectionKind::Line => SelRange {
                start: (a.0, 0),
                end: (b.0, last_col),
            },
        })
    }

    /// The selected text, or `None` when nothing is selected.
    pub fn selected_text(&self, sel: &Selection) -> Option<String> {
        let r = self.selection_range(sel)?;
        Some(self.selection_text(r.start, r.end))
    }
}
