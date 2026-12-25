// SPDX-License-Identifier: GPL-3.0-or-later
//! The text of a file open in the editor (#157): lines, a cursor and a
//! selection, undo and redo, find, and the file's bytes as they were (its
//! encoding and line ends). No drawing here.

use crate::scripts::{self, ScriptEncoding};

/// The biggest file the editor opens.
pub const EDITOR_MAX_BYTES: u64 = 5_000_000;
/// The longest line it opens, in bytes (minified code is not for editing).
pub const EDITOR_MAX_LINE: usize = 20_000;
/// A tab shows up to the next multiple of this many columns.
pub const TAB_COLUMNS: usize = 4;
/// Undo steps kept.
const MAX_UNDO: usize = 5_000;

/// A place in the text: a line and a byte in it (at a character's edge).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub line: usize,
    pub byte: usize,
}

impl Pos {
    pub fn new(line: usize, byte: usize) -> Pos {
        Pos { line, byte }
    }
}

/// Why a file can't be edited here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotEditable {
    TooLarge,
    NotText,
    LongLines,
}

impl NotEditable {
    /// The question's title and text for the file `name`.
    pub fn text(self, name: &str) -> (String, &'static str) {
        match self {
            NotEditable::TooLarge => (
                format!("\u{201c}{name}\u{201d} is too large to edit here"),
                "OpnTerm edits files up to 5 MB.",
            ),
            NotEditable::NotText => (
                format!("\u{201c}{name}\u{201d} is not a text file"),
                "OpnTerm can\u{2019}t edit it here.",
            ),
            NotEditable::LongLines => (
                format!("\u{201c}{name}\u{201d} has very long lines"),
                "OpnTerm can\u{2019}t edit lines over 20,000 characters.",
            ),
        }
    }
}

/// The question asked before quitting or restarting (`what`) with files
/// open that are not saved; `None` when there are none.
pub fn unsaved_confirm_text(files: &[String], what: &str) -> Option<(String, String)> {
    let names: Vec<String> = files
        .iter()
        .map(|f| format!("\u{201c}{f}\u{201d}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let has = match names.len() {
        0 => return None,
        1 => "has changes that are not saved. They are lost.",
        _ => "have changes that are not saved. They are lost.",
    };
    Some((
        format!("{what} without saving?"),
        format!("{} {has}", join_and(&names)),
    ))
}

/// "a, b and c".
pub fn join_and(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The file's line ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineEnds {
    #[default]
    Lf,
    CrLf,
    /// Some of each: a `\r` stays part of its line, so lines that are not
    /// touched are saved as they were.
    Mixed,
}

impl LineEnds {
    pub fn label(self) -> &'static str {
        match self {
            LineEnds::Lf => "LF",
            LineEnds::CrLf => "CRLF",
            LineEnds::Mixed => "Mixed line ends",
        }
    }
}

/// One change, to undo or redo.
#[derive(Clone, Debug)]
struct Edit {
    at: Pos,
    removed: String,
    inserted: String,
    /// Cursor and selection before it.
    before: (Pos, Option<Pos>),
    /// The text's version before and after it.
    from: u64,
    to: u64,
}

/// What kind of change came last: typing on goes into the same undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Last {
    Other,
    Typed,
    Erased,
}

#[derive(Clone, Debug)]
pub struct CodeText {
    lines: Vec<String>,
    cursor: Pos,
    anchor: Option<Pos>,
    /// The column Up and Down aim for while they pass shorter lines.
    goal: Option<usize>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    last: Last,
    /// The text's version now: the same number is the same text.
    version: u64,
    next_version: u64,
    saved: u64,
    /// Text still being composed, in bytes of the cursor's line.
    composing: Option<(usize, usize)>,
    encoding: ScriptEncoding,
    ends: LineEnds,
}

impl CodeText {
    /// The text of a file's bytes, or why it can't be edited here.
    pub fn from_bytes(bytes: &[u8]) -> Result<CodeText, NotEditable> {
        if bytes.len() as u64 > EDITOR_MAX_BYTES {
            return Err(NotEditable::TooLarge);
        }
        let (text, encoding) = scripts::decode(bytes).map_err(|_| NotEditable::NotText)?;
        let mut t = CodeText::new(&text);
        if t.lines.iter().any(|l| l.len() > EDITOR_MAX_LINE) {
            return Err(NotEditable::LongLines);
        }
        t.encoding = encoding;
        Ok(t)
    }

    pub fn new(text: &str) -> CodeText {
        let breaks = text.matches('\n').count();
        let crlf = text.matches("\r\n").count();
        let ends = match crlf {
            0 => LineEnds::Lf,
            n if n == breaks => LineEnds::CrLf,
            _ => LineEnds::Mixed,
        };
        let lines = text
            .split('\n')
            .enumerate()
            .map(|(i, l)| match ends {
                // The last piece has no line end of its own.
                LineEnds::CrLf if i < breaks => l.strip_suffix('\r').unwrap_or(l),
                _ => l,
            })
            .map(str::to_string)
            .collect();
        CodeText {
            lines,
            cursor: Pos::default(),
            anchor: None,
            goal: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last: Last::Other,
            version: 0,
            next_version: 1,
            saved: 0,
            composing: None,
            encoding: ScriptEncoding::Utf8,
            ends,
        }
    }

    /// The file's bytes, encoded and with line ends as it was opened.
    pub fn to_bytes(&self) -> Vec<u8> {
        let sep = if self.ends == LineEnds::CrLf {
            "\r\n"
        } else {
            "\n"
        };
        scripts::encode_text(&self.lines.join(sep), self.encoding)
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn encoding(&self) -> ScriptEncoding {
        self.encoding
    }

    pub fn line_ends(&self) -> LineEnds {
        self.ends
    }

    pub fn cursor(&self) -> Pos {
        self.cursor
    }

    /// The cursor's line and column as shown, from 1.
    pub fn line_and_column(&self) -> (usize, usize) {
        let before = &self.lines[self.cursor.line][..self.cursor.byte];
        (self.cursor.line + 1, before.chars().count() + 1)
    }

    /// The text's version: the same number is the same text.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn is_unsaved(&self) -> bool {
        self.version != self.saved
    }

    /// `version` (see [`Self::version`]) is what the host has now. Typing
    /// after this is an undo step of its own.
    pub fn set_saved(&mut self, version: u64) {
        self.saved = version;
        self.last = Last::Other;
    }

    // ----- selection -----

    /// The selection, start first; `None` when nothing is selected.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor.filter(|a| *a != self.cursor)?;
        Some((a.min(self.cursor), a.max(self.cursor)))
    }

    pub fn selected_text(&self) -> String {
        self.selection()
            .map(|(a, b)| self.text_between(a, b))
            .unwrap_or_default()
    }

    fn text_between(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            return self.lines[a.line][a.byte..b.byte].to_string();
        }
        let mut out = self.lines[a.line][a.byte..].to_string();
        for l in &self.lines[a.line + 1..b.line] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        out.push_str(&self.lines[b.line][..b.byte]);
        out
    }

    pub fn select_all(&mut self) {
        self.move_to(Pos::default(), false);
        self.move_to(self.end(), true);
    }

    /// Selects from `a` to `b`, with the cursor at `b`.
    pub fn select(&mut self, a: Pos, b: Pos) {
        self.move_to(a, false);
        self.move_to(b, true);
    }

    /// Selects the word (or run of other characters) at `p`.
    pub fn select_word_at(&mut self, p: Pos) {
        let p = self.clamp(p);
        let line = &self.lines[p.line];
        let Some(c) = line[p.byte..]
            .chars()
            .next()
            .or_else(|| line[..p.byte].chars().next_back())
        else {
            return self.move_to(p, false);
        };
        let kind = char_kind(c);
        let start = line[..p.byte]
            .char_indices()
            .rev()
            .take_while(|(_, c)| char_kind(*c) == kind)
            .last()
            .map_or(p.byte, |(i, _)| i);
        let end = line[p.byte..]
            .char_indices()
            .find(|(_, c)| char_kind(*c) != kind)
            .map_or(line.len(), |(i, _)| p.byte + i);
        self.select(Pos::new(p.line, start), Pos::new(p.line, end));
    }

    /// Selects a whole line with its line end.
    pub fn select_line(&mut self, line: usize) {
        let line = line.min(self.lines.len() - 1);
        let end = if line + 1 < self.lines.len() {
            Pos::new(line + 1, 0)
        } else {
            Pos::new(line, self.lines[line].len())
        };
        self.select(Pos::new(line, 0), end);
    }

    // ----- moving -----

    pub fn end(&self) -> Pos {
        let line = self.lines.len() - 1;
        Pos::new(line, self.lines[line].len())
    }

    /// `p` as a place that exists, at a character's edge.
    pub fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        let l = &self.lines[line];
        let mut byte = p.byte.min(l.len());
        while !l.is_char_boundary(byte) {
            byte -= 1;
        }
        Pos::new(line, byte)
    }

    /// Moves the cursor; `extend` keeps (or starts) the selection.
    pub fn move_to(&mut self, p: Pos, extend: bool) {
        let p = self.clamp(p);
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = p;
        self.goal = None;
        self.last = Last::Other;
        self.composing = None;
    }

    fn before(&self, p: Pos) -> Pos {
        match self.lines[p.line][..p.byte].char_indices().next_back() {
            Some((i, _)) => Pos::new(p.line, i),
            None if p.line > 0 => Pos::new(p.line - 1, self.lines[p.line - 1].len()),
            None => p,
        }
    }

    fn after(&self, p: Pos) -> Pos {
        match self.lines[p.line][p.byte..].chars().next() {
            Some(c) => Pos::new(p.line, p.byte + c.len_utf8()),
            None if p.line + 1 < self.lines.len() => Pos::new(p.line + 1, 0),
            None => p,
        }
    }

    fn word_before(&self, p: Pos) -> Pos {
        if p.byte == 0 {
            return self.before(p);
        }
        let line = &self.lines[p.line][..p.byte];
        let trimmed = line.trim_end();
        let Some(kind) = trimmed.chars().next_back().map(char_kind) else {
            return Pos::new(p.line, 0);
        };
        let byte = trimmed
            .char_indices()
            .rev()
            .take_while(|(_, c)| char_kind(*c) == kind)
            .last()
            .map_or(0, |(i, _)| i);
        Pos::new(p.line, byte)
    }

    fn word_after(&self, p: Pos) -> Pos {
        let rest = &self.lines[p.line][p.byte..];
        if rest.is_empty() {
            return self.after(p);
        }
        let start = rest.len() - rest.trim_start().len();
        let Some(kind) = rest[start..].chars().next().map(char_kind) else {
            return Pos::new(p.line, self.lines[p.line].len());
        };
        let end = rest[start..]
            .char_indices()
            .find(|(_, c)| char_kind(*c) != kind)
            .map_or(rest.len(), |(i, _)| start + i);
        Pos::new(p.line, p.byte + end)
    }

    pub fn move_left(&mut self, extend: bool, word: bool) {
        let to = match self.selection() {
            Some((a, _)) if !extend && !word => a,
            _ if word => self.word_before(self.cursor),
            _ => self.before(self.cursor),
        };
        self.move_to(to, extend);
    }

    pub fn move_right(&mut self, extend: bool, word: bool) {
        let to = match self.selection() {
            Some((_, b)) if !extend && !word => b,
            _ if word => self.word_after(self.cursor),
            _ => self.after(self.cursor),
        };
        self.move_to(to, extend);
    }

    /// To the line's first letter, then (from there) to its very start.
    pub fn move_home(&mut self, extend: bool) {
        let l = &self.lines[self.cursor.line];
        let first = l.len() - l.trim_start().len();
        let byte = if self.cursor.byte == first { 0 } else { first };
        self.move_to(Pos::new(self.cursor.line, byte), extend);
    }

    pub fn move_end(&mut self, extend: bool) {
        self.move_to(Pos::new(self.cursor.line, usize::MAX), extend);
    }

    /// Up (negative) or down by whole lines, aiming for the same column.
    pub fn move_lines(&mut self, by: isize, extend: bool) {
        let goal = self
            .goal
            .unwrap_or_else(|| column_of(&self.lines[self.cursor.line], self.cursor.byte));
        let to = match self.cursor.line.checked_add_signed(by) {
            None => Pos::default(),
            Some(l) if l >= self.lines.len() => self.end(),
            Some(l) => Pos::new(l, byte_at_column(&self.lines[l], goal as f32)),
        };
        self.move_to(to, extend);
        self.goal = Some(goal);
    }

    // ----- changing -----

    /// Puts `text` in place of `a..b` without an undo step; returns its end.
    fn splice(&mut self, a: Pos, b: Pos, text: &str) -> Pos {
        let tail = self.lines[b.line][b.byte..].to_string();
        let mut new: Vec<String> = text.split('\n').map(str::to_string).collect();
        new[0].insert_str(0, &self.lines[a.line][..a.byte]);
        let last = new.len() - 1;
        let end = Pos::new(a.line + last, new[last].len());
        new[last].push_str(&tail);
        self.lines.splice(a.line..=b.line, new);
        end
    }

    fn change(&mut self, a: Pos, b: Pos, text: &str, kind: Last) {
        let removed = self.text_between(a, b);
        if removed.is_empty() && text.is_empty() {
            return;
        }
        let before = (self.cursor, self.anchor);
        self.cursor = self.splice(a, b, text);
        self.anchor = None;
        self.goal = None;
        self.composing = None;
        self.redo.clear();
        let to = self.next_version;
        self.next_version += 1;
        let from = std::mem::replace(&mut self.version, to);
        // Typing on, or erasing on, is one step.
        if self.last == kind
            && let Some(e) = self.undo.last_mut()
        {
            if kind == Last::Typed && removed.is_empty() && end_of(e.at, &e.inserted) == a {
                e.inserted.push_str(text);
                e.to = to;
                return;
            }
            if kind == Last::Erased && b == e.at && !removed.contains('\n') {
                e.removed.insert_str(0, &removed);
                e.at = a;
                e.to = to;
                return;
            }
        }
        self.undo.push(Edit {
            at: a,
            removed,
            inserted: text.to_string(),
            before,
            from,
            to,
        });
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.last = kind;
    }

    fn target(&self) -> (Pos, Pos) {
        self.selection().unwrap_or((self.cursor, self.cursor))
    }

    /// Text typed at the cursor, in place of the selection.
    pub fn type_text(&mut self, text: &str) {
        let (a, b) = self.target();
        // A new word starts a new step, so undo goes word by word.
        let starts_word = text.starts_with(char::is_whitespace);
        if starts_word || a != b {
            self.last = Last::Other;
        }
        self.change(a, b, text, Last::Typed);
    }

    /// Pasted text: `\r\n` becomes a plain line break.
    pub fn paste(&mut self, text: &str) {
        let (a, b) = self.target();
        self.change(a, b, &text.replace("\r\n", "\n"), Last::Other);
        self.last = Last::Other;
    }

    /// Enter: a new line indented as this one is.
    pub fn new_line(&mut self) {
        let (a, b) = self.target();
        let l = &self.lines[a.line];
        let indent = l.len() - l.trim_start_matches([' ', '\t']).len();
        let text = format!("\n{}", &l[..indent.min(a.byte)]);
        self.change(a, b, &text, Last::Other);
        self.last = Last::Other;
    }

    pub fn backspace(&mut self, word: bool) {
        let (a, b, kind) = match self.selection() {
            Some((a, b)) => (a, b, Last::Other),
            None if word => (self.word_before(self.cursor), self.cursor, Last::Other),
            None => (self.before(self.cursor), self.cursor, Last::Erased),
        };
        self.change(a, b, "", kind);
    }

    pub fn delete(&mut self, word: bool) {
        let (a, b) = match self.selection() {
            Some(s) => s,
            None if word => (self.cursor, self.word_after(self.cursor)),
            None => (self.cursor, self.after(self.cursor)),
        };
        self.change(a, b, "", Last::Other);
        self.last = Last::Other;
    }

    /// Erases back to the start of the line.
    pub fn delete_to_start(&mut self) {
        let (a, b) = self
            .selection()
            .unwrap_or((Pos::new(self.cursor.line, 0), self.cursor));
        self.change(a, b, "", Last::Other);
    }

    /// What Tab types here: a tab in a file indented with tabs, else as
    /// many spaces as its smallest indent.
    pub fn indent_unit(&self) -> String {
        let mut least = usize::MAX;
        for l in self.lines.iter().take(2_000) {
            if l.starts_with('\t') {
                return "\t".into();
            }
            let n = l.len() - l.trim_start_matches(' ').len();
            if n >= 2 && n < l.len() {
                least = least.min(n);
            }
        }
        " ".repeat(if least <= 8 { least } else { 4 })
    }

    /// Tab: indents the selected lines, or types an indent at the cursor.
    pub fn indent(&mut self) {
        let unit = self.indent_unit();
        match self.selection() {
            Some((a, b)) if a.line != b.line => self.reindent(|l| {
                if l.is_empty() {
                    l.to_string()
                } else {
                    format!("{unit}{l}")
                }
            }),
            _ if unit == "\t" => self.paste("\t"),
            _ => {
                let (a, _) = self.target();
                let col = column_of(&self.lines[a.line], a.byte);
                self.paste(&" ".repeat(unit.len() - col % unit.len()));
            }
        }
    }

    /// Shift+Tab: takes one indent off the lines of the selection.
    pub fn outdent(&mut self) {
        let n = self.indent_unit().len();
        self.reindent(|l| match l.strip_prefix('\t') {
            Some(rest) => rest.to_string(),
            None => {
                let have = l.len() - l.trim_start_matches(' ').len();
                l[have.min(n)..].to_string()
            }
        });
    }

    fn reindent(&mut self, f: impl Fn(&str) -> String) {
        let (a, b) = self.target();
        // A selection that ends at a line's start does not take that line.
        let last = if b.byte == 0 && b.line > a.line {
            b.line - 1
        } else {
            b.line
        };
        let old = &self.lines[a.line..=last];
        let new: Vec<String> = old.iter().map(|l| f(l)).collect();
        if new == old {
            return;
        }
        let selected = self.selection().is_some();
        let grew = |i: usize| new[i].len() as isize - old[i].len() as isize;
        let cursor = self.cursor;
        let shift = if cursor.line <= last {
            grew(cursor.line - a.line)
        } else {
            0
        };
        let end = Pos::new(last, self.lines[last].len());
        self.change(Pos::new(a.line, 0), end, &new.join("\n"), Last::Other);
        self.last = Last::Other;
        if selected {
            let end = if last < b.line {
                b
            } else {
                Pos::new(last, usize::MAX)
            };
            self.select(Pos::new(a.line, 0), end);
        } else {
            let byte = cursor.byte.saturating_add_signed(shift);
            self.move_to(Pos::new(cursor.line, byte), false);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        let Some(e) = self.undo.pop() else { return };
        self.splice(e.at, end_of(e.at, &e.inserted), &e.removed);
        (self.cursor, self.anchor) = e.before;
        self.after_undo(e.from);
        self.redo.push(e);
    }

    pub fn redo(&mut self) {
        let Some(e) = self.redo.pop() else { return };
        self.cursor = self.splice(e.at, end_of(e.at, &e.removed), &e.inserted);
        self.anchor = None;
        self.after_undo(e.to);
        self.undo.push(e);
    }

    fn after_undo(&mut self, version: u64) {
        self.version = version;
        self.last = Last::Other;
        self.goal = None;
        self.composing = None;
    }

    // ----- composing (accents, Chinese, Japanese) -----
    //
    // The system asks about the text in UTF-16 places; it is told of the
    // cursor's line only, which is all it composes in.

    /// The text being composed, in bytes of the cursor's line.
    pub fn composing(&self) -> Option<(usize, usize)> {
        self.composing
    }

    /// Shows `text` while it is composed, in place of what was before.
    pub fn compose(&mut self, text: &str) {
        self.finish_composing(text);
        let end = self.cursor.byte;
        self.composing = (!text.is_empty()).then(|| (end - text.len(), end));
    }

    /// Puts `text` in place of the composed text, if any, or types it.
    pub fn finish_composing(&mut self, text: &str) {
        if let Some((a, b)) = self.composing.take() {
            let line = self.cursor.line;
            self.change(Pos::new(line, a), Pos::new(line, b), text, Last::Other);
        } else {
            self.type_text(text);
        }
    }

    pub fn keep_composed(&mut self) {
        self.composing = None;
    }

    // ----- a browser's text area -----
    //
    // The web page types into a text area, which holds the text with plain
    // line breaks and counts in UTF-16. The file's own line ends stay here.

    /// The text as a text area holds it.
    pub fn plain_text(&self) -> String {
        let mut out = String::with_capacity(self.lines.iter().map(|l| l.len() + 1).sum());
        for (i, l) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&plain_line(l));
        }
        out
    }

    /// Where `p` is in [`Self::plain_text`], in UTF-16 units.
    pub fn plain_offset(&self, p: Pos) -> usize {
        let p = self.clamp(p);
        let before: usize = self.lines[..p.line]
            .iter()
            .map(|l| utf16_len(without_cr(l)) + 1)
            .sum();
        let line = &self.lines[p.line];
        before + utf16_len(&line[..p.byte.min(without_cr(line).len())])
    }

    /// The place `offset` UTF-16 units into [`Self::plain_text`].
    pub fn pos_at_plain(&self, offset: usize) -> Pos {
        let mut left = offset;
        for (n, l) in self.lines.iter().enumerate() {
            let l = without_cr(l);
            let len = utf16_len(l);
            if left <= len {
                return Pos::new(n, byte_at_utf16(l, left));
            }
            left -= len + 1;
        }
        self.end()
    }

    /// The text area's selection, with the cursor at `cursor`.
    pub fn set_plain_selection(&mut self, anchor: usize, cursor: usize) {
        let (a, c) = (self.pos_at_plain(anchor), self.pos_at_plain(cursor));
        let now = (self.anchor.unwrap_or(self.cursor), self.cursor);
        if now != (a, c) {
            self.select(a, c);
        }
    }

    /// The text area holds `new` now, with its cursor at `cursor`: takes
    /// over what changed, as one change, and leaves the rest (its line ends
    /// too) alone. `composing`: this goes on composing the same text, so it
    /// takes the place of the last change. Whether the text area must be
    /// given [`Self::plain_text`] again (a line was broken after a lone
    /// `\r`, which is part of the line end then).
    pub fn take_plain(&mut self, new: &str, cursor: usize, composing: bool) -> bool {
        self.take_change(new, cursor, composing);
        new.contains('\u{240d}') && self.plain_text() != new
    }

    fn take_change(&mut self, new: &str, cursor: usize, composing: bool) {
        if composing && let Some(e) = self.undo.pop() {
            self.splice(e.at, end_of(e.at, &e.inserted), &e.removed);
            (self.cursor, self.anchor) = e.before;
            self.after_undo(e.from);
        }
        let new: Vec<&str> = new.split('\n').collect();
        // The cursor's line and byte in the new text: what is after it was
        // there before.
        let mut at = Pos::new(new.len() - 1, new[new.len() - 1].len());
        let mut left = cursor;
        for (n, l) in new.iter().enumerate() {
            let len = utf16_len(l);
            if left <= len {
                at = Pos::new(n, byte_at_utf16(l, left));
                break;
            }
            left -= len + 1;
        }
        let old = &self.lines;
        let same = |o: usize, n: usize| plain_line(&old[o]) == new[n];
        let most = (new.len() - 1 - at.line).min(old.len() - 1);
        let after = (0..most)
            .take_while(|i| same(old.len() - 1 - i, new.len() - 1 - i))
            .count();
        let (old_end, new_end) = (old.len() - after, new.len() - after);
        let most = (old_end - 1).min(new_end - 1).min(at.line);
        let before = (0..most).take_while(|i| same(*i, *i)).count();
        // Within the first and the last line that differ.
        let (first, last) = (without_cr(&old[before]), without_cr(&old[old_end - 1]));
        let (new_first, new_last) = (new[before], new[new_end - 1]);
        let mut a = 0;
        let mut b = last.len();
        let mut new_a = 0;
        let mut new_b = new_last.len();
        let floor = if new_end - 1 == at.line { at.byte } else { 0 };
        for (o, n) in last.chars().rev().zip(new_last.chars().rev()) {
            if plain_char(o) != n || new_b - n.len_utf8() < floor {
                break;
            }
            b -= o.len_utf8();
            new_b -= n.len_utf8();
        }
        let (one_old, one_new) = (before + 1 == old_end, before + 1 == new_end);
        for (o, n) in first.chars().zip(new_first.chars()) {
            if plain_char(o) != n
                || (one_old && a + o.len_utf8() > b)
                || (one_new && new_a + n.len_utf8() > new_b)
            {
                break;
            }
            a += o.len_utf8();
            new_a += n.len_utf8();
        }
        let text = if one_new {
            new_first[new_a..new_b].to_string()
        } else {
            let mut t = new_first[new_a..].to_string();
            for l in &new[before + 1..new_end - 1] {
                t.push('\n');
                t.push_str(l);
            }
            t.push('\n');
            t.push_str(&new_last[..new_b]);
            t
        };
        let (a, b) = (Pos::new(before, a), Pos::new(old_end - 1, b));
        let kind = if a == b && text.chars().count() == 1 {
            if text.starts_with(char::is_whitespace) {
                self.last = Last::Other;
            }
            Last::Typed
        } else if text.is_empty() && b == self.cursor && self.selection().is_none() {
            Last::Erased
        } else {
            self.last = Last::Other;
            Last::Other
        };
        self.change(a, b, &text, kind);
        if kind == Last::Other {
            self.last = Last::Other;
        }
    }

    // ----- find -----

    /// Every place `what` is, ignoring the case of a-z, in order.
    pub fn find(&self, what: &str) -> Vec<(Pos, Pos)> {
        let w = what.as_bytes();
        if w.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (n, l) in self.lines.iter().enumerate() {
            let b = l.as_bytes();
            let mut i = 0;
            while i + w.len() <= b.len() {
                if b[i..i + w.len()].eq_ignore_ascii_case(w) {
                    out.push((Pos::new(n, i), Pos::new(n, i + w.len())));
                    i += w.len();
                } else {
                    i += 1;
                }
            }
        }
        out
    }
}

/// The match to go to from `from`: the next one at or after it (or, back,
/// the last one before it), going round at the ends.
pub fn next_match(found: &[(Pos, Pos)], from: Pos, back: bool) -> Option<usize> {
    if found.is_empty() {
        return None;
    }
    Some(if back {
        found
            .iter()
            .rposition(|(a, _)| *a < from)
            .unwrap_or(found.len() - 1)
    } else {
        found.iter().position(|(a, _)| *a >= from).unwrap_or(0)
    })
}

/// A line without the `\r` kept from its line end.
fn without_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// A text area would break the line at a `\r` inside it: it gets a sign.
fn plain_char(c: char) -> char {
    if c == '\r' { '\u{240d}' } else { c }
}

/// A line as a text area holds it.
pub fn plain_line(line: &str) -> std::borrow::Cow<'_, str> {
    let l = without_cr(line);
    if l.contains('\r') {
        l.replace('\r', "\u{240d}").into()
    } else {
        l.into()
    }
}

fn utf16_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    }
}

/// The byte of `line` that is `units` UTF-16 units in.
fn byte_at_utf16(line: &str, units: usize) -> usize {
    if line.is_ascii() {
        return units.min(line.len());
    }
    let mut left = units;
    for (i, c) in line.char_indices() {
        if left < c.len_utf16() {
            return i;
        }
        left -= c.len_utf16();
    }
    line.len()
}

/// Where `text` ends when it starts at `at`.
fn end_of(at: Pos, text: &str) -> Pos {
    match text.rfind('\n') {
        None => Pos::new(at.line, at.byte + text.len()),
        Some(i) => Pos::new(at.line + text.matches('\n').count(), text.len() - i - 1),
    }
}

#[derive(PartialEq, Eq)]
enum CharKind {
    Space,
    Word,
    Other,
}

fn char_kind(c: char) -> CharKind {
    if c.is_whitespace() {
        CharKind::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharKind::Word
    } else {
        CharKind::Other
    }
}

/// A line as drawn: tabs as spaces, and other control characters as a dot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub text: String,
    /// For each byte of the line, and its end: the byte in `text`.
    at: Vec<usize>,
}

impl Drawn {
    pub fn new(line: &str) -> Drawn {
        let mut text = String::with_capacity(line.len());
        let mut at = Vec::with_capacity(line.len() + 1);
        let mut col = 0;
        for c in line.chars() {
            at.extend(std::iter::repeat_n(text.len(), c.len_utf8()));
            if c == '\t' {
                let n = TAB_COLUMNS - col % TAB_COLUMNS;
                text.extend(std::iter::repeat_n(' ', n));
                col += n;
            } else {
                text.push(if c.is_control() { '\u{b7}' } else { c });
                col += 1;
            }
        }
        at.push(text.len());
        Drawn { text, at }
    }

    /// Where byte `byte` of the line is in the drawn text.
    pub fn drawn(&self, byte: usize) -> usize {
        self.at[byte.min(self.at.len() - 1)]
    }

    /// The byte of the line drawn at `drawn`: the nearer edge of a tab.
    pub fn byte(&self, drawn: usize) -> usize {
        let i = self.at.partition_point(|d| *d < drawn);
        if i >= self.at.len() {
            return self.at.len() - 1;
        }
        let here = self.at[i];
        // The first byte of the character that starts there.
        let first = |v: usize| self.at.partition_point(|d| *d < v);
        if here > drawn && i > 0 {
            let prev = self.at[i - 1];
            if drawn - prev < here - drawn {
                return first(prev);
            }
        }
        i
    }
}

/// The column (from 0) byte `byte` of `line` is drawn at.
fn column_of(line: &str, byte: usize) -> usize {
    let mut col = 0;
    for c in line[..byte].chars() {
        col += if c == '\t' {
            TAB_COLUMNS - col % TAB_COLUMNS
        } else {
            1
        };
    }
    col
}

/// The byte of `line` nearest to column `column`.
fn byte_at_column(line: &str, column: f32) -> usize {
    let mut col = 0;
    for (i, c) in line.char_indices() {
        let w = if c == '\t' {
            TAB_COLUMNS - col % TAB_COLUMNS
        } else {
            1
        };
        if column < col as f32 + w as f32 / 2.0 {
            return i;
        }
        col += w;
    }
    line.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &CodeText) -> String {
        String::from_utf8(t.to_bytes()).unwrap()
    }

    #[test]
    fn unsaved_files_are_named() {
        assert_eq!(unsaved_confirm_text(&[], "Quit"), None);
        let (title, body) = unsaved_confirm_text(&["a.conf".into()], "Quit").unwrap();
        assert_eq!(title, "Quit without saving?");
        assert_eq!(
            body,
            "\u{201c}a.conf\u{201d} has changes that are not saved. They are lost."
        );
        let (_, body) = unsaved_confirm_text(&["a".into(), "b".into()], "Restart").unwrap();
        assert!(body.starts_with("\u{201c}a\u{201d} and \u{201c}b\u{201d} have"));
    }

    #[test]
    fn bytes_come_back_as_they_were() {
        for s in [
            &b""[..],
            b"a",
            b"a\n",
            b"a\r\nb\r\n",
            b"a\r\nb",
            b"a\r\nb\nc\r",
            b"\xEF\xBB\xBFkey=1\r\n",
            b"\xFF\xFEa\0\r\0\n\0b\0",
            "t\u{e9}st \u{4f60}\n\n\n".as_bytes(),
        ] {
            assert_eq!(CodeText::from_bytes(s).unwrap().to_bytes(), s, "{s:?}");
        }
        assert_eq!(CodeText::new("a\r\nb\r\n").line_ends(), LineEnds::CrLf);
        assert_eq!(CodeText::new("a\r\nb\n").line_ends(), LineEnds::Mixed);
    }

    /// Types into a text area: `with` in place of `a..b` (UTF-16 units).
    fn area(t: &mut CodeText, a: usize, b: usize, with: &str) {
        t.set_plain_selection(a, b);
        let mut v: Vec<u16> = t.plain_text().encode_utf16().collect();
        v.splice(a..b, with.encode_utf16());
        let cursor = a + with.encode_utf16().count();
        if t.take_plain(&String::from_utf16(&v).unwrap(), cursor, false) {
            return;
        }
        assert_eq!(t.plain_text(), String::from_utf16(&v).unwrap());
        assert_eq!(t.plain_offset(t.cursor()), cursor);
    }

    #[test]
    fn a_text_areas_changes() {
        let s = "a\r\nb\u{e9}\u{1f600}x\nc\rd\r\n\r\nend";
        let plain = "a\nb\u{e9}\u{1f600}x\nc\u{240d}d\n\nend";
        let mut t = CodeText::new(s);
        assert_eq!(t.plain_text(), plain);
        let n = plain.encode_utf16().count();
        for i in 0..=n {
            // Half of a surrogate pair goes to its start.
            let back = t.plain_offset(t.pos_at_plain(i));
            assert!(back == i || (back + 1 == i && i == 5), "{i} {back}");
        }
        // Every way to replace a part, and back again.
        for a in 0..=n {
            for b in a..=n {
                if a == 5 || b == 5 {
                    continue;
                }
                for with in ["", "b", "x\ny", "\n", "\n\nend"] {
                    area(&mut t, a, b, with);
                    if t.can_undo() {
                        t.undo();
                    }
                    assert_eq!(text(&t), s, "{a}..{b} {with:?}");
                }
            }
        }
        // The other lines keep their line ends.
        area(&mut t, 0, 1, "A");
        assert_eq!(text(&t), "A\r\nb\u{e9}\u{1f600}x\nc\rd\r\n\r\nend");
    }

    #[test]
    fn a_text_areas_undo_steps() {
        let mut t = CodeText::new("aa b\n");
        for (i, c) in ["a", "a", " ", "c"].iter().enumerate() {
            area(&mut t, 1 + i, 1 + i, c);
        }
        assert_eq!(text(&t), "aaa ca b\n");
        t.undo();
        assert_eq!(text(&t), "aaaa b\n");
        t.undo();
        assert_eq!(text(&t), "aa b\n");
        assert!(!t.is_unsaved());
        area(&mut t, 3, 4, "");
        area(&mut t, 2, 3, "");
        assert_eq!(text(&t), "aa\n");
        // Composing is one step, however often it changes.
        t.take_plain("aan\n", 3, false);
        t.take_plain("aani\n", 4, true);
        t.take_plain("aa\u{4f60}\n", 3, true);
        assert_eq!(text(&t), "aa\u{4f60}\n");
        t.undo();
        assert_eq!(text(&t), "aa\n");
    }

    #[test]
    fn a_new_line_gets_the_files_line_end() {
        let mut t = CodeText::new("a\r\nb\r\n");
        t.move_end(false);
        t.new_line();
        t.paste("x\r\ny");
        assert_eq!(text(&t), "a\r\nx\r\ny\r\nb\r\n");
        // In a mixed file, lines that are not touched stay as they are.
        let mut t = CodeText::new("a\r\nb\nc");
        t.move_to(Pos::new(2, 1), false);
        t.type_text("!");
        assert_eq!(text(&t), "a\r\nb\nc!");
    }

    #[test]
    fn what_is_refused() {
        assert_eq!(
            CodeText::from_bytes(b"PK\0\x01").err(),
            Some(NotEditable::NotText)
        );
        assert_eq!(
            CodeText::from_bytes(b"\x89PNG\xff").err(),
            Some(NotEditable::NotText)
        );
        let long = "x".repeat(EDITOR_MAX_LINE + 1);
        assert_eq!(
            CodeText::from_bytes(long.as_bytes()).err(),
            Some(NotEditable::LongLines)
        );
        let big = "x\n".repeat(EDITOR_MAX_BYTES as usize / 2 + 1);
        assert_eq!(
            CodeText::from_bytes(big.as_bytes()).err(),
            Some(NotEditable::TooLarge)
        );
    }

    #[test]
    fn undo_goes_back_to_saved() {
        let mut t = CodeText::new("one\ntwo\n");
        assert!(!t.is_unsaved());
        t.move_to(Pos::new(0, 3), false);
        for c in ["a", "b", " ", "c"] {
            t.type_text(c);
        }
        assert_eq!(text(&t), "oneab c\ntwo\n");
        assert!(t.is_unsaved());
        t.undo();
        assert_eq!(text(&t), "oneab\ntwo\n");
        t.undo();
        assert_eq!(text(&t), "one\ntwo\n");
        assert!(!t.is_unsaved());
        assert_eq!(t.cursor(), Pos::new(0, 3));
        t.redo();
        t.redo();
        assert_eq!(text(&t), "oneab c\ntwo\n");
        t.undo();
        t.undo();
        t.undo();
        // Another change at the same depth is not the saved text.
        t.type_text("z");
        assert!(t.is_unsaved());
        assert!(!t.can_redo());
    }

    #[test]
    fn typing_after_a_save_is_unsaved_and_undoes_to_it() {
        let mut t = CodeText::new("");
        t.type_text("a");
        let v = t.version();
        // Typed while it was being saved.
        t.type_text("b");
        t.set_saved(v);
        assert!(t.is_unsaved());
        t.set_saved(t.version());
        t.type_text("c");
        assert!(t.is_unsaved());
        t.undo();
        assert_eq!(text(&t), "ab");
        assert!(!t.is_unsaved());
    }

    #[test]
    fn erasing() {
        let mut t = CodeText::new("one two\nthree");
        t.move_to(Pos::new(1, 0), false);
        t.backspace(false);
        assert_eq!(text(&t), "one twothree");
        t.undo();
        t.move_to(Pos::new(0, 7), false);
        t.backspace(true);
        assert_eq!(text(&t), "one \nthree");
        t.backspace(false);
        t.backspace(false);
        assert_eq!(text(&t), "on\nthree");
        t.undo();
        assert_eq!(text(&t), "one \nthree");
        t.delete(false);
        assert_eq!(text(&t), "one three");
        t.select_all();
        t.delete(false);
        assert_eq!(text(&t), "");
        t.backspace(false);
        t.undo();
        assert_eq!(text(&t), "one three");
        assert_eq!(t.selected_text(), "one three");
    }

    #[test]
    fn selecting() {
        let mut t = CodeText::new("a_b = c\n\u{e9}t\u{e9}\nend");
        t.select_word_at(Pos::new(0, 1));
        assert_eq!(t.selected_text(), "a_b");
        t.select_word_at(Pos::new(1, 2));
        assert_eq!(t.selected_text(), "\u{e9}t\u{e9}");
        t.select_line(0);
        assert_eq!(t.selected_text(), "a_b = c\n");
        t.type_text("X");
        assert_eq!(text(&t), "X\u{e9}t\u{e9}\nend");
        t.select(Pos::new(0, 1), Pos::new(1, 1));
        assert_eq!(t.selected_text(), "\u{e9}t\u{e9}\ne");
        // Left and Right go to the selection's ends.
        t.move_left(false, false);
        assert_eq!(t.cursor(), Pos::new(0, 1));
        // A place inside a character goes to its start.
        t.move_to(Pos::new(0, 2), false);
        assert_eq!(t.cursor(), Pos::new(0, 1));
    }

    #[test]
    fn up_and_down_keep_the_column() {
        let mut t = CodeText::new("abcdef\nab\n\tcdef\nx");
        t.move_to(Pos::new(0, 5), false);
        t.move_lines(1, false);
        assert_eq!(t.cursor(), Pos::new(1, 2));
        t.move_lines(1, false);
        // Column 5: the tab is 4 wide.
        assert_eq!(t.cursor(), Pos::new(2, 2));
        t.move_lines(-2, true);
        assert_eq!(t.cursor(), Pos::new(0, 5));
        t.move_lines(-1, false);
        assert_eq!(t.cursor(), Pos::default());
        t.move_lines(99, false);
        assert_eq!(t.cursor(), t.end());
    }

    #[test]
    fn words() {
        let mut t = CodeText::new("listen  80;\nnext");
        t.move_right(false, true);
        assert_eq!(t.cursor().byte, 6);
        t.move_right(false, true);
        assert_eq!(t.cursor().byte, 10);
        t.move_right(false, true);
        t.move_right(false, true);
        assert_eq!(t.cursor(), Pos::new(1, 0));
        t.move_left(false, true);
        t.move_left(false, true);
        t.move_left(false, true);
        assert_eq!(t.cursor(), Pos::new(0, 8));
        t.move_left(false, true);
        assert_eq!(t.cursor(), Pos::new(0, 0));
    }

    #[test]
    fn indenting() {
        let mut t = CodeText::new("a:\n  b: 1\nc:\n");
        t.move_to(Pos::new(1, 5), false);
        t.new_line();
        assert_eq!(text(&t), "a:\n  b: \n  1\nc:\n");
        t.undo();
        t.move_to(Pos::new(2, 0), false);
        t.indent();
        assert_eq!(text(&t), "a:\n  b: 1\n  c:\n");
        t.select(Pos::new(0, 0), Pos::new(3, 0));
        t.indent();
        assert_eq!(text(&t), "  a:\n    b: 1\n    c:\n");
        t.outdent();
        t.outdent();
        assert_eq!(text(&t), "a:\nb: 1\nc:\n");
        t.undo();
        assert_eq!(text(&t), "a:\n  b: 1\n  c:\n");
        // Without a selection the cursor stays on its letter.
        t.move_to(Pos::new(1, 3), false);
        t.outdent();
        assert_eq!(t.cursor(), Pos::new(1, 1));
        let mut t = CodeText::new("all:\n\tmake\n");
        t.indent();
        assert_eq!(text(&t), "\tall:\n\tmake\n");
        assert_eq!(CodeText::new("").indent_unit(), "    ");
    }

    #[test]
    fn finding() {
        let t = CodeText::new("Proxy_pass proxy\nnone\nPROXY \u{e9}");
        let f = t.find("proxy");
        assert_eq!(f.len(), 3);
        assert_eq!(f[2].0, Pos::new(2, 0));
        assert_eq!(next_match(&f, Pos::new(0, 1), false), Some(1));
        assert_eq!(next_match(&f, Pos::new(2, 1), false), Some(0));
        assert_eq!(next_match(&f, Pos::new(0, 0), true), Some(2));
        assert_eq!(next_match(&f, Pos::new(2, 0), true), Some(1));
        assert!(t.find("").is_empty());
        assert_eq!(t.find("\u{e9}").len(), 1);
        assert_eq!(next_match(&[], Pos::default(), false), None);
    }

    #[test]
    fn composing() {
        let mut t = CodeText::new("caf\n");
        t.move_end(false);
        t.compose("\u{b4}");
        assert_eq!(t.composing(), Some((3, 5)));
        t.finish_composing("\u{e9}");
        assert_eq!(text(&t), "caf\u{e9}\n");
        assert_eq!(t.composing(), None);
        t.compose("x");
        t.compose("");
        assert_eq!(text(&t), "caf\u{e9}\n");
    }

    #[test]
    fn drawing_tabs() {
        let d = Drawn::new("\ta\tb\r\u{e9}");
        assert_eq!(d.text, "    a   b\u{b7}\u{e9}");
        assert_eq!(d.drawn(0), 0);
        assert_eq!(d.drawn(1), 4);
        assert_eq!(d.drawn(2), 5);
        assert_eq!(d.drawn(3), 8);
        assert_eq!(d.byte(0), 0);
        assert_eq!(d.byte(1), 0);
        assert_eq!(d.byte(3), 1);
        assert_eq!(d.byte(5), 2);
        assert_eq!(d.byte(99), 7);
        assert_eq!(d.byte(d.text.len()), 7);
    }
}
