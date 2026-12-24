// SPDX-License-Identifier: GPL-3.0-or-later
//! A text buffer with a cursor and a selection, for the UI's text fields.

/// Text plus a cursor and an optional selection, counted in chars.
/// Single-line unless created with [`LineEdit::multiline`] (used for
/// pasted private keys).
///
/// The selection runs from `anchor` (where it started) to `cursor` (where
/// it ends now); either can be the larger one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineEdit {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    multiline: bool,
    /// Keeps tabs (code, #18); otherwise they become spaces.
    tabs: bool,
    /// Up/Down remember the column they aim for while passing shorter
    /// lines: `(cursor after that move, column)`. Stale once the cursor
    /// moves any other way.
    goal: Option<(usize, usize)>,
    /// Text still being composed (an accent waiting for its letter,
    /// Chinese, Japanese), as `start..end` in chars: replaced until done.
    composing: Option<(usize, usize)>,
}

impl LineEdit {
    pub fn new(text: &str) -> Self {
        let mut e = Self::default();
        e.set(text);
        e
    }

    /// A multi-line buffer that also keeps tabs (a script's text).
    pub fn code(text: &str) -> Self {
        let mut e = Self {
            multiline: true,
            tabs: true,
            ..Self::default()
        };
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

    /// The number of chars.
    pub fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn byte(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map_or(self.text.len(), |(b, _)| b)
    }

    /// The selected chars as `start..end` (start < end), if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        (a != self.cursor).then(|| (a.min(self.cursor), a.max(self.cursor)))
    }

    /// The selection as a byte range of [`text`](Self::text), if any.
    pub fn selection_bytes(&self) -> Option<(usize, usize)> {
        self.selection().map(|(a, b)| (self.byte(a), self.byte(b)))
    }

    /// The selected text ("" when nothing is selected).
    pub fn selected_text(&self) -> &str {
        match self.selection_bytes() {
            Some((a, b)) => &self.text[a..b],
            None => "",
        }
    }

    /// Replaces the text; the cursor goes to the end and the selection is
    /// cleared.
    pub fn set(&mut self, text: &str) {
        self.text = clean(text, self.multiline, self.tabs);
        self.cursor = self.len();
        self.anchor = None;
        self.composing = None;
    }

    /// The text being composed, as `start..end` in chars.
    pub fn composing(&self) -> Option<(usize, usize)> {
        self.composing
    }

    /// Shows `s` as the text being composed, in place of what was composed
    /// so far (or the selection). An empty `s` gives it up.
    pub fn compose(&mut self, s: &str) {
        self.select_composed();
        self.insert(s);
        let n = clean(s, self.multiline, self.tabs).chars().count();
        self.composing = (n > 0).then(|| (self.cursor - n, self.cursor));
    }

    /// Composing is done: `s` takes the composed text's place.
    pub fn finish_composing(&mut self, s: &str) {
        self.select_composed();
        self.insert(s);
    }

    /// Chars `a..b` counted in UTF-16.
    pub fn utf16_of(&self, a: usize, b: usize) -> std::ops::Range<usize> {
        let upto = |n: usize| self.text.chars().take(n).map(char::len_utf16).sum();
        upto(a)..upto(b)
    }

    /// The chars (`start`, `end`) of a range counted in UTF-16, within the
    /// text.
    pub fn chars_of(&self, r: &std::ops::Range<usize>) -> (usize, usize) {
        let upto = |n: usize| {
            let mut seen = 0;
            self.text
                .chars()
                .take_while(|c| {
                    seen += c.len_utf16();
                    seen <= n
                })
                .count()
        };
        let a = upto(r.start);
        (a, upto(r.end).max(a))
    }

    /// Composing ends with the text as it stands.
    pub fn keep_composed(&mut self) {
        self.composing = None;
    }

    fn select_composed(&mut self) {
        if let Some((a, b)) = self.composing.take() {
            self.anchor = Some(a);
            self.cursor = b;
        }
    }

    /// Removes the selected text; returns whether there was any.
    fn delete_selection(&mut self) -> bool {
        let Some((a, b)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let (ba, bb) = (self.byte(a), self.byte(b));
        self.text.replace_range(ba..bb, "");
        self.cursor = a;
        self.anchor = None;
        true
    }

    /// Inserts at the cursor, replacing the selection. In a single-line
    /// buffer line breaks and tabs become spaces; other control characters
    /// are dropped.
    pub fn insert(&mut self, s: &str) {
        self.composing = None;
        self.delete_selection();
        let s = clean(s, self.multiline, self.tabs);
        let at = self.byte(self.cursor);
        self.text.insert_str(at, &s);
        self.cursor += s.chars().count();
    }

    /// Deletes the selection, or the char before the cursor.
    pub fn backspace(&mut self) {
        self.composing = None;
        if self.delete_selection() || self.cursor == 0 {
            return;
        }
        let (a, b) = (self.byte(self.cursor - 1), self.byte(self.cursor));
        self.text.replace_range(a..b, "");
        self.cursor -= 1;
    }

    /// Deletes the selection, or the char after the cursor.
    pub fn delete(&mut self) {
        self.composing = None;
        if self.delete_selection() || self.cursor >= self.len() {
            return;
        }
        let (a, b) = (self.byte(self.cursor), self.byte(self.cursor + 1));
        self.text.replace_range(a..b, "");
    }

    /// Deletes the selection, or back to the start of the word (⌥⌫).
    pub fn delete_word_back(&mut self) {
        if self.selection().is_none() {
            self.anchor = Some(self.word_start(self.cursor));
        }
        self.delete_selection();
    }

    /// Deletes the selection, or back to the start of the line (⌘⌫).
    pub fn delete_to_start(&mut self) {
        if self.selection().is_none() {
            self.anchor = Some(self.line_start(self.cursor));
        }
        self.delete_selection();
    }

    /// Moves the cursor to `pos` (clamped). With `extend` the selection
    /// grows or shrinks to it; without, the selection is cleared.
    pub fn move_to(&mut self, pos: usize, extend: bool) {
        self.composing = None;
        let pos = pos.min(self.len());
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = pos;
    }

    /// Left one char (or word). Without `extend`, a selection collapses to
    /// its start instead.
    pub fn move_left(&mut self, extend: bool, word: bool) {
        if let (false, Some((a, _))) = (extend, self.selection()) {
            return self.move_to(a, false);
        }
        let to = if word {
            self.word_start(self.cursor)
        } else {
            self.cursor.saturating_sub(1)
        };
        self.move_to(to, extend);
    }

    /// Right one char (or word). Without `extend`, a selection collapses to
    /// its end instead.
    pub fn move_right(&mut self, extend: bool, word: bool) {
        if let (false, Some((_, b))) = (extend, self.selection()) {
            return self.move_to(b, false);
        }
        let to = if word {
            self.word_end(self.cursor)
        } else {
            self.cursor + 1
        };
        self.move_to(to, extend);
    }

    /// To the start of the line (the whole text when single-line).
    pub fn move_home(&mut self, extend: bool) {
        self.move_to(self.line_start(self.cursor), extend);
    }

    /// To the end of the line (the whole text when single-line).
    pub fn move_end(&mut self, extend: bool) {
        self.move_to(self.line_end(self.cursor), extend);
    }

    /// Up one line, keeping the column where it can (multi-line text). On
    /// the first line, to the start of the text.
    pub fn move_up(&mut self, extend: bool) {
        let start = self.line_start(self.cursor);
        if start == 0 {
            return self.move_to(0, extend);
        }
        let column = self.goal_column(start);
        let prev_start = self.line_start(start - 1);
        let prev_len = start - 1 - prev_start;
        self.move_to(prev_start + column.min(prev_len), extend);
        self.goal = Some((self.cursor, column));
    }

    /// Down one line, keeping the column where it can (multi-line text). On
    /// the last line, to the end of the text.
    pub fn move_down(&mut self, extend: bool) {
        let end = self.line_end(self.cursor);
        if end >= self.len() {
            return self.move_to(self.len(), extend);
        }
        let column = self.goal_column(self.line_start(self.cursor));
        let next_start = end + 1;
        let next_len = self.line_end(next_start) - next_start;
        self.move_to(next_start + column.min(next_len), extend);
        self.goal = Some((self.cursor, column));
    }

    /// The column Up/Down aim for: the remembered one while the cursor is
    /// still where the last Up/Down left it, else the current column.
    fn goal_column(&self, line_start: usize) -> usize {
        match self.goal {
            Some((at, column)) if at == self.cursor => column,
            _ => self.cursor - line_start,
        }
    }

    pub fn left(&mut self) {
        self.move_left(false, false);
    }

    pub fn right(&mut self) {
        self.move_right(false, false);
    }

    pub fn home(&mut self) {
        self.move_to(0, false);
    }

    pub fn end(&mut self) {
        self.move_to(self.len(), false);
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.len();
    }

    /// Selects the word (or run of spaces or punctuation) at `pos`, for a
    /// double-click.
    pub fn select_word_at(&mut self, pos: usize) {
        let chars: Vec<char> = self.text.chars().collect();
        let pos = pos.min(chars.len());
        // A click just past the last char picks the char before it.
        let probe = if pos == chars.len() {
            pos.saturating_sub(1)
        } else {
            pos
        };
        let Some(&c) = chars.get(probe) else {
            return;
        };
        let kind = char_kind(c);
        let mut a = probe;
        while a > 0 && char_kind(chars[a - 1]) == kind {
            a -= 1;
        }
        let mut b = probe + 1;
        while b < chars.len() && char_kind(chars[b]) == kind {
            b += 1;
        }
        self.anchor = Some(a);
        self.cursor = b;
    }

    /// The char index for a byte offset into `text` (rounded down to a char
    /// boundary), for mapping a click position back to the buffer.
    pub fn char_index(text: &str, byte: usize) -> usize {
        text.char_indices().take_while(|(b, _)| *b < byte).count()
    }

    /// The text split at the cursor.
    pub fn split(&self) -> (&str, &str) {
        self.text.split_at(self.byte(self.cursor))
    }

    /// Where the word before `pos` starts: back over spaces and punctuation,
    /// then over the word.
    fn word_start(&self, pos: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = pos.min(chars.len());
        while i > 0 && char_kind(chars[i - 1]) != CharKind::Word {
            i -= 1;
        }
        while i > 0 && char_kind(chars[i - 1]) == CharKind::Word {
            i -= 1;
        }
        i
    }

    /// Where the word after `pos` ends.
    fn word_end(&self, pos: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = pos.min(chars.len());
        while i < chars.len() && char_kind(chars[i]) != CharKind::Word {
            i += 1;
        }
        while i < chars.len() && char_kind(chars[i]) == CharKind::Word {
            i += 1;
        }
        i
    }

    fn line_start(&self, pos: usize) -> usize {
        self.text
            .chars()
            .take(pos)
            .collect::<Vec<_>>()
            .iter()
            .rposition(|c| *c == '\n')
            .map_or(0, |i| i + 1)
    }

    fn line_end(&self, pos: usize) -> usize {
        self.text
            .chars()
            .skip(pos)
            .position(|c| c == '\n')
            .map_or(self.len(), |i| pos + i)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharKind {
    Word,
    Space,
    Other,
}

/// Letters, digits and `_` make up words. Punctuation such as `-`, `.`,
/// `:` and `/` splits them, as in most Mac text fields, so ⌥← stops inside
/// `10.0.0.1` and `core-sw-01`.
fn char_kind(c: char) -> CharKind {
    if c.is_alphanumeric() || c == '_' {
        CharKind::Word
    } else if c.is_whitespace() {
        CharKind::Space
    } else {
        CharKind::Other
    }
}

fn clean(s: &str, multiline: bool, tabs: bool) -> String {
    let s = s.replace("\r\n", "\n");
    s.chars()
        .filter_map(|c| match c {
            '\t' if tabs => Some('\t'),
            '\n' if multiline => Some('\n'),
            '\r' if multiline => Some('\n'),
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}
