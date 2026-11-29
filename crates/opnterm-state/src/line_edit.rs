// SPDX-License-Identifier: GPL-3.0-or-later
//! A text buffer with a cursor, for the UI's text fields.

/// Text plus a cursor, counted in chars. Single-line unless created with
/// [`LineEdit::multiline`] (used for pasted private keys).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineEdit {
    text: String,
    cursor: usize,
    multiline: bool,
}

impl LineEdit {
    pub fn new(text: &str) -> Self {
        let mut e = Self::default();
        e.set(text);
        e
    }

    /// A buffer that keeps line breaks (`\r\n` becomes `\n`).
    pub fn multiline(text: &str) -> Self {
        let mut e = Self {
            multiline: true,
            ..Self::default()
        };
        e.set(text);
        e
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    fn byte(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map_or(self.text.len(), |(b, _)| b)
    }

    /// Replaces the text; the cursor goes to the end.
    pub fn set(&mut self, text: &str) {
        self.text = clean(text, self.multiline);
        self.cursor = self.len();
    }

    /// Inserts at the cursor. In a single-line buffer line breaks and tabs
    /// become spaces; other control characters are dropped.
    pub fn insert(&mut self, s: &str) {
        let s = clean(s, self.multiline);
        let at = self.byte(self.cursor);
        self.text.insert_str(at, &s);
        self.cursor += s.chars().count();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let (a, b) = (self.byte(self.cursor - 1), self.byte(self.cursor));
        self.text.replace_range(a..b, "");
        self.cursor -= 1;
    }

    pub fn delete(&mut self) {
        if self.cursor >= self.len() {
            return;
        }
        let (a, b) = (self.byte(self.cursor), self.byte(self.cursor + 1));
        self.text.replace_range(a..b, "");
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.len());
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.len();
    }

    /// The text split at the cursor.
    pub fn split(&self) -> (&str, &str) {
        self.text.split_at(self.byte(self.cursor))
    }
}

fn clean(s: &str, multiline: bool) -> String {
    let s = s.replace("\r\n", "\n");
    s.chars()
        .filter_map(|c| match c {
            '\n' if multiline => Some('\n'),
            '\r' if multiline => Some('\n'),
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}
