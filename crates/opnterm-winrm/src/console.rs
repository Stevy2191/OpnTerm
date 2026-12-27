// SPDX-License-Identifier: GPL-3.0-or-later
//! The line editor. WinRM carries commands and results, not a screen, so the
//! prompt, the keys and the drawing are done here. No I/O and no async: bytes
//! go in, [`Act`]s come out.

use std::collections::VecDeque;
use std::fmt;

use unicode_width::UnicodeWidthChar;
use zeroize::Zeroizing;

use crate::keys::{Key, Keys};

/// What a script asks for.
pub enum Ask {
    Line,
    Secret,
    /// One of `labels`, where `&` stands before a label's letter. The answer
    /// is its place in the list, as a number.
    Choice {
        labels: Vec<String>,
        default: Option<usize>,
    },
}

/// What is to be done after a key or a call.
pub enum Act {
    /// Send these bytes to the terminal.
    Draw(Vec<u8>),
    Run(String),
    Answer(Zeroizing<String>),
    /// Ask the host for completions. `cursor` counts UTF-16 units, as .NET
    /// does.
    Complete {
        line: String,
        cursor: usize,
    },
    Interrupt,
    Exit,
}

impl fmt::Debug for Act {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Draw(bytes) => write!(f, "Draw({:?})", String::from_utf8_lossy(bytes)),
            Self::Run(line) => write!(f, "Run({line:?})"),
            Self::Answer(_) => f.write_str("Answer(***)"),
            Self::Complete { line, cursor } => write!(f, "Complete({line:?}, {cursor})"),
            Self::Interrupt => f.write_str("Interrupt"),
            Self::Exit => f.write_str("Exit"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    Error,
    Warning,
    Verbose,
    Debug,
}

const HISTORY: usize = 1000;
/// Keys kept while a command runs.
const TYPED_AHEAD: usize = 1 << 18;
/// The longest unfinished line of output a question goes on after.
const PARTIAL: usize = 4096;
/// Stands before each further line of a block.
const MORE: &str = ">> ";
const TAB: &str = "    ";
const RESET: &str = "\x1b[0m";

enum Mode {
    /// A command runs; keys wait.
    Running,
    Command,
    Asking(Ask),
}

/// The completions being gone through.
struct Cycle {
    options: Vec<String>,
    shown: usize,
    /// Where the shown one stands in the line, in bytes.
    start: usize,
}

pub struct Console {
    cols: usize,
    mode: Mode,
    keys: Keys,
    typed_ahead: VecDeque<Key>,

    /// What stands before the line: cleaned, colours kept.
    prompt: String,
    line: Zeroizing<String>,
    /// In bytes.
    cursor: usize,
    /// The terminal's cursor, in rows below the prompt's first.
    row: usize,
    before_esc: Option<(Zeroizing<String>, usize)>,
    /// A `Complete` is out.
    completing: bool,
    cycle: Option<Cycle>,

    history: VecDeque<String>,
    /// The entry shown, and the line it replaced.
    recalled: Option<(usize, String)>,

    /// The output's last line, while it has no end.
    partial: String,
    /// The last block given to run is still the last thing on the screen.
    just_run: bool,
    out: String,
    acts: Vec<Act>,
}

impl Console {
    pub fn new(cols: u16) -> Self {
        Self {
            cols: usize::from(cols).max(4),
            mode: Mode::Running,
            keys: Keys::default(),
            typed_ahead: VecDeque::new(),
            prompt: String::new(),
            line: Zeroizing::default(),
            cursor: 0,
            row: 0,
            before_esc: None,
            completing: false,
            cycle: None,
            history: VecDeque::new(),
            recalled: None,
            partial: String::new(),
            just_run: false,
            out: String::new(),
            acts: Vec::new(),
        }
    }

    /// The host is ready for a command.
    pub fn prompt(&mut self, text: &str) -> Vec<Act> {
        self.leave_line();
        self.row = 0;
        self.prompt = clean(text);
        self.edit(Mode::Command, "");
        self.work_off();
        self.finish()
    }

    /// A script asks something. It goes on after the output's last line.
    pub fn ask(&mut self, text: &str, ask: Ask) -> Vec<Act> {
        self.leave_line();
        if self.partial.len() > PARTIAL {
            self.partial.clear();
            self.out.push_str("\r\n");
        }
        self.row = walk(self.cols, &self.partial).row;
        self.prompt = std::mem::take(&mut self.partial);
        self.prompt.push_str(&clean(text));
        if let Ask::Choice { labels, default } = &ask {
            if !text.is_empty() && !text.ends_with('\n') {
                self.prompt.push('\n');
            }
            self.prompt.push_str(&choices(labels, *default));
        }
        self.edit(Mode::Asking(ask), "");
        self.work_off();
        self.finish()
    }

    pub fn input(&mut self, bytes: &[u8]) -> Vec<Act> {
        for key in self.keys.feed(bytes) {
            if !matches!(self.mode, Mode::Running) {
                self.key(key);
            } else if matches!(key, Key::CtrlC) {
                self.typed_ahead.clear();
                self.act(Act::Interrupt);
            } else if self.typed_ahead.len() < TYPED_AHEAD {
                self.typed_ahead.push_back(key);
            }
        }
        self.finish()
    }

    /// The answer to [`Act::Complete`]: `options` for the `len` units from
    /// `start`, both in UTF-16 units. Dropped if a key came in between.
    pub fn completed(&mut self, start: usize, len: usize, options: Vec<String>) -> Vec<Act> {
        if std::mem::take(&mut self.completing) {
            let options: Vec<String> = options
                .iter()
                .map(|o| clean(o).replace(['\n', '\x1b'], ""))
                .collect();
            let place = byte_at(&self.line, start).zip(byte_at(&self.line, start + len));
            if let (Some((start, end)), Some(first)) = (place, options.first()) {
                self.replace(start, end, &first.clone());
                self.cycle = Some(Cycle {
                    options,
                    shown: 0,
                    start,
                });
                self.redraw();
            }
        }
        self.finish()
    }

    /// The host says that `block`, just given to run, has no end yet: more
    /// lines follow.
    pub fn incomplete(&mut self, block: String) -> Vec<Act> {
        if self.history.back() == Some(&block) {
            self.history.pop_back();
        }
        if !self.just_run {
            self.leave_line();
            self.row = 0;
        }
        self.edit(Mode::Command, &(block + "\n"));
        self.work_off();
        self.finish()
    }

    /// Text from the host. It draws colours, and nothing else a terminal
    /// could do.
    pub fn output(&mut self, text: &str, style: Style) -> Vec<Act> {
        let text = clean(text);
        if text.is_empty() {
            return self.finish();
        }
        self.just_run = false;
        let editing = !matches!(self.mode, Mode::Running);
        if editing {
            self.rewind();
        }
        let colour = match style {
            Style::Plain => "",
            Style::Error => "\x1b[31m",
            Style::Warning | Style::Verbose | Style::Debug => "\x1b[33m",
        };
        self.out.push_str(colour);
        self.out.push_str(&text.replace('\n', "\r\n"));
        if !colour.is_empty() || text.contains('\x1b') {
            self.out.push_str(RESET);
        }
        if editing {
            if !text.ends_with('\n') {
                self.out.push_str("\r\n");
            }
            self.row = 0;
            self.redraw();
        } else if let Some(end) = text.rfind('\n') {
            self.partial = text[end + 1..].to_owned();
        } else if self.partial.len() <= PARTIAL {
            self.partial.push_str(&text);
        }
        self.finish()
    }

    /// The terminal has a new width, and has already wrapped its lines anew.
    pub fn resize(&mut self, cols: u16) -> Vec<Act> {
        self.cols = usize::from(cols).max(4);
        if !matches!(self.mode, Mode::Running) {
            self.row = self.places().1.row;
            self.redraw();
        }
        self.finish()
    }

    fn act(&mut self, act: Act) {
        if !self.out.is_empty() {
            let drawn = std::mem::take(&mut self.out).into_bytes();
            self.acts.push(Act::Draw(drawn));
        }
        self.acts.push(act);
    }

    fn finish(&mut self) -> Vec<Act> {
        if !self.out.is_empty() {
            let drawn = std::mem::take(&mut self.out).into_bytes();
            self.acts.push(Act::Draw(drawn));
        }
        std::mem::take(&mut self.acts)
    }

    /// Leaves the line being edited, if one is.
    fn leave_line(&mut self) {
        if !matches!(self.mode, Mode::Running) {
            self.end_line();
            self.mode = Mode::Running;
        }
    }

    fn edit(&mut self, mode: Mode, line: &str) {
        // A command starts on a line of its own; a question goes on.
        if matches!(mode, Mode::Command) && !self.partial.is_empty() {
            self.partial.clear();
            self.out.push_str("\r\n");
        }
        self.mode = mode;
        self.set_line(line);
        self.recalled = None;
        self.before_esc = None;
        self.completing = false;
        self.cycle = None;
        self.out.push_str("\x1b[?2004h");
        self.redraw();
    }

    /// The keys that came while a command ran.
    fn work_off(&mut self) {
        while !matches!(self.mode, Mode::Running) {
            let Some(key) = self.typed_ahead.pop_front() else {
                break;
            };
            self.key(key);
        }
    }

    fn key(&mut self, key: Key) {
        if !matches!(key, Key::Tab | Key::BackTab) {
            self.completing = false;
            self.cycle = None;
        }
        let before_esc = self.before_esc.take();
        match key {
            Key::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
            Key::Paste(text) => self.paste(&text),
            Key::Enter => self.enter(),
            Key::Tab => self.tab(true),
            Key::BackTab => self.tab(false),
            Key::Esc => {
                self.before_esc = Some((self.line.clone(), self.cursor));
                self.replace(0, self.line.len(), "");
                self.redraw();
            }
            Key::NotEsc => {
                if let Some((line, cursor)) = before_esc {
                    self.line = line;
                    self.cursor = cursor;
                    self.redraw();
                }
            }
            Key::Backspace => self.remove(self.left(), self.cursor),
            Key::Delete => self.remove(self.cursor, self.right()),
            Key::KillLeft => self.remove(0, self.cursor),
            Key::KillRight => self.remove(self.cursor, self.line.len()),
            Key::KillWord => self.remove(self.word_left(), self.cursor),
            Key::Left => self.go(self.left()),
            Key::Right => self.go(self.right()),
            Key::WordLeft => self.go(self.word_left()),
            Key::WordRight => self.go(self.word_right()),
            Key::Home => self.go(0),
            Key::End => self.go(self.line.len()),
            Key::Up => self.recall(true),
            Key::Down => self.recall(false),
            Key::CtrlC => self.cancel(),
            Key::CtrlD if !self.line.is_empty() => self.remove(self.cursor, self.right()),
            Key::CtrlD => {
                if matches!(self.mode, Mode::Command) {
                    self.end_line();
                    self.mode = Mode::Running;
                    self.act(Act::Exit);
                }
            }
            Key::CtrlL => {
                self.out.push_str("\x1b[H\x1b[2J");
                self.row = 0;
                self.redraw();
            }
        }
    }

    // The line.

    fn left(&self) -> usize {
        // Characters without a width belong to the one before them.
        let mut before = self.line[..self.cursor].char_indices().rev();
        before.find(|(_, c)| width(*c) > 0).map_or(0, |(at, _)| at)
    }

    fn right(&self) -> usize {
        let mut after = self.line[self.cursor..].char_indices().skip(1);
        after
            .find(|(_, c)| width(*c) > 0)
            .map_or(self.line.len(), |(at, _)| self.cursor + at)
    }

    fn word_left(&self) -> usize {
        let before = self.line[..self.cursor].trim_end();
        before
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(at, c)| at + c.len_utf8())
    }

    fn word_right(&self) -> usize {
        let after = &self.line[self.cursor..];
        let word = after.find(char::is_whitespace).unwrap_or(after.len());
        let rest = after[word..].trim_start();
        self.line.len() - rest.len()
    }

    fn set_line(&mut self, line: &str) {
        self.line = Zeroizing::new(line.to_owned());
        self.cursor = self.line.len();
    }

    /// Puts `text` in the place of a part of the line, the cursor after it.
    fn replace(&mut self, start: usize, end: usize, text: &str) {
        // A new string each time it grows, so that a secret's old one is
        // wiped and not only freed.
        let len = self.line.len() - (end - start) + text.len();
        let mut line = Zeroizing::new(String::with_capacity(len));
        line.push_str(&self.line[..start]);
        line.push_str(text);
        line.push_str(&self.line[end..]);
        self.line = line;
        self.cursor = start + text.len();
    }

    fn insert(&mut self, text: &str) {
        let at_end = self.cursor == self.line.len();
        self.replace(self.cursor, self.cursor, text);
        if at_end {
            // Only what is new: a block longer than the screen could not be
            // drawn again.
            let from = self.cursor - text.len();
            let shown = self.shown(from);
            self.out.push_str(&shown);
            let (end, _) = self.places();
            self.settle(end);
        } else {
            self.redraw();
        }
    }

    fn remove(&mut self, start: usize, end: usize) {
        if start < end {
            self.replace(start, end, "");
            self.redraw();
        }
    }

    fn go(&mut self, to: usize) {
        self.cursor = to;
        let (_, cursor) = self.places();
        self.move_to(cursor);
    }

    fn paste(&mut self, text: &str) {
        let text = Zeroizing::new(text.replace("\r\n", "\n").replace('\r', "\n"));
        let mut text = Zeroizing::new(
            text.chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .collect::<String>(),
        );
        if self.cursor == self.line.len() {
            // The person still presses Enter.
            let len = text.trim_end_matches('\n').len();
            text.truncate(len);
        }
        match &self.mode {
            Mode::Asking(Ask::Secret) => text.retain(|c| c != '\n'),
            Mode::Asking(_) => text = Zeroizing::new(text.replace('\n', " ")),
            _ => {}
        }
        self.insert(&text);
    }

    fn cancel(&mut self) {
        self.finish_row();
        self.out.push_str("^C\r\n");
        self.row = 0;
        if matches!(self.mode, Mode::Command) {
            self.edit(Mode::Command, "");
        } else {
            self.out.push_str("\x1b[?2004l");
            self.set_line("");
            self.mode = Mode::Running;
            self.typed_ahead.clear();
            self.act(Act::Interrupt);
        }
    }

    fn enter(&mut self) {
        let line = match &self.mode {
            Mode::Command => return self.enter_command(),
            Mode::Asking(Ask::Choice { labels, default }) => {
                match choose(labels, *default, self.line.trim()) {
                    Some(n) => Zeroizing::new(n.to_string()),
                    None => {
                        self.finish_row();
                        self.out.push_str("\r\n");
                        self.row = 0;
                        self.set_line("");
                        return self.redraw();
                    }
                }
            }
            _ => self.line.clone(),
        };
        self.end_line();
        self.mode = Mode::Running;
        self.act(Act::Answer(line));
    }

    fn enter_command(&mut self) {
        let line = self.line.to_string();
        let command = line.trim();
        if !command.is_empty() && self.history.back() != Some(&line) {
            self.history.push_back(line.clone());
            if self.history.len() > HISTORY {
                self.history.pop_front();
            }
        }
        self.end_line();
        let is = |name: &str| command.eq_ignore_ascii_case(name);
        if command.is_empty() {
            self.edit(Mode::Command, "");
        } else if is("cls") || is("clear") || is("Clear-Host") {
            self.out.push_str("\x1b[H\x1b[2J\x1b[3J");
            self.edit(Mode::Command, "");
        } else if is_exit(command) {
            self.mode = Mode::Running;
            self.act(Act::Exit);
        } else {
            self.mode = Mode::Running;
            // Where `incomplete` finds the block again.
            self.row = self.places().0.row + 1;
            self.just_run = true;
            self.act(Act::Run(line));
        }
    }

    fn recall(&mut self, back: bool) {
        if !matches!(self.mode, Mode::Command) || self.history.is_empty() {
            return;
        }
        let (at, unfinished) = match self.recalled.take() {
            Some((0, unfinished)) if back => (0, unfinished),
            Some((at, unfinished)) if back => (at - 1, unfinished),
            Some((at, unfinished)) => (at + 1, unfinished),
            None if back => (self.history.len() - 1, self.line.to_string()),
            None => return,
        };
        match self.history.get(at).cloned() {
            Some(line) => {
                self.set_line(&line);
                self.recalled = Some((at, unfinished));
            }
            None => self.set_line(&unfinished),
        }
        self.redraw();
    }

    fn tab(&mut self, forward: bool) {
        if !matches!(self.mode, Mode::Command) || self.completing {
            return;
        }
        if let Some(mut cycle) = self.cycle.take() {
            let count = cycle.options.len();
            let end = cycle.start + cycle.options[cycle.shown].len();
            cycle.shown = (cycle.shown + if forward { 1 } else { count - 1 }) % count;
            let option = cycle.options[cycle.shown].clone();
            self.replace(cycle.start, end, &option);
            self.cycle = Some(cycle);
            self.redraw();
        } else if !self.line.trim().is_empty() {
            self.completing = true;
            let cursor = self.line[..self.cursor].encode_utf16().count();
            let line = self.line.to_string();
            self.act(Act::Complete { line, cursor });
        }
    }

    // Drawing.

    /// The line from byte `from` as the screen has it.
    fn shown(&self, from: usize) -> Zeroizing<String> {
        let line = &self.line[from..];
        Zeroizing::new(match self.mode {
            Mode::Asking(Ask::Secret) => line
                .chars()
                .filter(|c| width(*c) > 0)
                .map(|_| '*')
                .collect(),
            _ => line
                .replace('\n', &format!("\r\n{MORE}"))
                .replace('\t', TAB),
        })
    }

    /// Where the line ends, and where its cursor is.
    fn places(&self) -> (Place, Place) {
        let mut place = walk(self.cols, &self.prompt);
        place.add_text(&self.shown(0)[..self.shown_len()]);
        let cursor = place.before(self.next_width());
        place.add_text(&self.shown(self.cursor));
        (place.before(1), cursor)
    }

    /// The length of what is shown of the line up to the cursor.
    fn shown_len(&self) -> usize {
        self.shown(0).len() - self.shown(self.cursor).len()
    }

    fn next_width(&self) -> usize {
        match self.shown(self.cursor).chars().next() {
            Some(c) if !c.is_control() => width(c),
            _ => 1,
        }
    }

    /// After text was written up to `end`: takes the terminal's cursor out of
    /// the row's edge, where terminals differ. The space wraps the row the
    /// way more text would.
    fn settle(&mut self, end: Place) {
        if end.col == 0 && end.wrapped {
            self.out.push_str(" \r\x1b[K");
        }
        self.row = end.row;
    }

    fn redraw(&mut self) {
        self.rewind();
        self.out.push_str(RESET);
        self.out.push_str(&self.prompt.replace('\n', "\r\n"));
        self.out.push_str(RESET);
        let shown = self.shown(0);
        self.out.push_str(&shown);
        let (end, cursor) = self.places();
        self.settle(end);
        self.move_to(cursor);
    }

    /// To the prompt's first row, clearing all below.
    fn rewind(&mut self) {
        if self.row > 0 {
            self.out.push_str(&format!("\x1b[{}A", self.row));
        }
        self.out.push_str("\r\x1b[J");
        self.row = 0;
    }

    fn move_to(&mut self, to: Place) {
        if to.row < self.row {
            self.out.push_str(&format!("\x1b[{}A", self.row - to.row));
        } else if to.row > self.row {
            self.out.push_str(&format!("\x1b[{}B", to.row - self.row));
        }
        self.out.push('\r');
        if to.col > 0 {
            self.out.push_str(&format!("\x1b[{}C", to.col));
        }
        self.row = to.row;
    }

    fn finish_row(&mut self) {
        let (end, _) = self.places();
        self.move_to(end);
    }

    /// Leaves the finished line where it is and goes below it.
    fn end_line(&mut self) {
        self.finish_row();
        self.out.push_str("\r\n\x1b[?2004l");
        self.row = 0;
    }
}

/// A place on the screen, from the prompt's first cell.
#[derive(Clone, Copy)]
struct Place {
    cols: usize,
    row: usize,
    /// `cols` itself when the row is just full.
    col: usize,
    /// The row began because the one before it was full.
    wrapped: bool,
}

impl Place {
    fn add_text(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                '\n' => {
                    self.row += 1;
                    self.col = 0;
                    self.wrapped = false;
                }
                '\r' => {}
                c => {
                    let width = width(c);
                    if width > 0 {
                        *self = self.before(width);
                        self.col += width;
                        self.wrapped = false;
                    }
                }
            }
        }
    }

    /// Where a character of this width would go.
    fn before(self, width: usize) -> Self {
        if self.col + width <= self.cols {
            return self;
        }
        Self {
            row: self.row + 1,
            col: 0,
            wrapped: true,
            ..self
        }
    }
}

/// The place after `text`, cleaned text that may hold colours.
fn walk(cols: usize, text: &str) -> Place {
    let mut place = Place {
        cols,
        row: 0,
        col: 0,
        wrapped: false,
    };
    let mut parts = text.split('\x1b');
    place.add_text(parts.next().unwrap_or_default());
    for part in parts {
        // Only `[…m` is left of all sequences.
        place.add_text(part.split_once('m').map_or("", |(_, rest)| rest));
    }
    place
}

/// The cells a character takes. A tab is drawn as spaces, a line end as two
/// characters: neither goes with the character before it.
fn width(c: char) -> usize {
    match c {
        '\n' | '\t' => 1,
        c => c.width().unwrap_or(0),
    }
}

/// The byte where UTF-16 unit `at` begins.
fn byte_at(line: &str, at: usize) -> Option<usize> {
    let mut units = 0;
    for (byte, c) in line.char_indices() {
        if units == at {
            return Some(byte);
        }
        units += c.len_utf16();
    }
    (units == at).then_some(line.len())
}

fn is_exit(command: &str) -> bool {
    let mut words = command.split_whitespace();
    words.next().is_some_and(|w| w.eq_ignore_ascii_case("exit"))
        && words.next().is_none_or(|w| w.parse::<i64>().is_ok())
        && words.next().is_none()
}

/// A label's letter (the whole label when it has none) and its text.
fn letter(label: &str) -> (String, String) {
    let text = label.replacen('&', "", 1);
    let marked = label
        .split_once('&')
        .and_then(|(_, rest)| rest.chars().next());
    let letter = marked.map_or_else(|| text.clone(), |c| c.to_uppercase().collect());
    (letter, text)
}

/// `[Y] Yes  [N] No  (default is "Y"): `
fn choices(labels: &[String], default: Option<usize>) -> String {
    let mut line = String::new();
    for label in labels {
        let (letter, text) = letter(label);
        line.push_str(&format!("[{letter}] {text}  "));
    }
    if let Some(label) = default.and_then(|n| labels.get(n)) {
        line.push_str(&format!("(default is \"{}\")", letter(label).0));
    }
    clean(&(line.trim_end().to_owned() + ": "))
}

fn choose(labels: &[String], default: Option<usize>, typed: &str) -> Option<usize> {
    if typed.is_empty() {
        return default.filter(|n| *n < labels.len());
    }
    let typed = typed.to_lowercase();
    let names: Vec<_> = labels.iter().map(|l| letter(l)).collect();
    let by_letter = names.iter().position(|(l, _)| l.to_lowercase() == typed);
    by_letter.or_else(|| names.iter().position(|(_, t)| t.to_lowercase() == typed))
}

/// Host text with only its letters, line ends and colours. Tabs become
/// spaces, a lone carriage return a line end.
pub(crate) fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut col = 0;
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' | '\n' => {
                out.push('\n');
                col = 0;
            }
            '\t' => {
                let spaces = 8 - col % 8;
                out.extend(std::iter::repeat_n(' ', spaces));
                col += spaces;
            }
            '\x1b' => match chars.next() {
                Some('[') => csi(&mut chars, &mut out),
                Some(']' | 'P' | 'X' | '^' | '_') => skip_string(&mut chars),
                // `ESC ( B` and the like have one more character.
                Some(' '..='/') => {
                    chars.next();
                }
                _ => {}
            },
            '\u{9b}' => csi(&mut chars, &mut out),
            '\u{9d}' | '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => skip_string(&mut chars),
            c if c.is_control() => {}
            c => {
                out.push(c);
                col += width(c);
            }
        }
    }
    out
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// Reads a control sequence and keeps it only if it is a colour.
fn csi(chars: &mut Chars<'_>, out: &mut String) {
    let mut parameters = String::new();
    while let Some(&c) = chars.peek() {
        match c {
            ' '..='?' => parameters.push(c),
            '@'..='~' => {
                chars.next();
                let plain = |c: char| c.is_ascii_digit() || matches!(c, ';' | ':');
                if c == 'm' && parameters.chars().all(plain) {
                    out.push_str(&format!("\x1b[{parameters}m"));
                }
                return;
            }
            // Not a sequence after all.
            _ => return,
        }
        chars.next();
    }
}

/// Skips a title, a clipboard text or the like, to its end.
fn skip_string(chars: &mut Chars<'_>) {
    while let Some(c) = chars.next() {
        match c {
            '\x07' | '\u{9c}' => return,
            '\x1b' => {
                if chars.peek() == Some(&'\\') {
                    chars.next();
                }
                return;
            }
            _ => {}
        }
    }
}
