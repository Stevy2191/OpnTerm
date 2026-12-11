// SPDX-License-Identifier: GPL-3.0-or-later
//! Terminal emulation model wrapping `alacritty_terminal`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Config, cell::Flags};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use opnterm_core::session::TermSize;

pub use alacritty_terminal::term::TermMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

pub const DEFAULT_FG: Rgb = Rgb::new(0xe6, 0xe8, 0xeb);
pub const DEFAULT_BG: Rgb = Rgb::new(0x16, 0x18, 0x1d);

#[derive(Debug, Clone, PartialEq)]
pub struct CellSnapshot {
    pub ch: char,
    pub zerowidth: Vec<char>,
    pub wide: bool,
    /// Placeholder cell following a wide char (or leading a wrapped one).
    pub spacer: bool,
    pub fg: Rgb,
    pub bg: Rgb,
    /// Palette index (0..=255) when the colour came from a named/indexed colour,
    /// so a skin palette can override it. `None` for true colour and defaults.
    pub fg_index: Option<u8>,
    pub bg_index: Option<u8>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowSnapshot {
    pub cells: Vec<CellSnapshot>,
}

impl RowSnapshot {
    /// Plain text of the row (wide spacers skipped, trailing spaces trimmed).
    pub fn text(&self) -> String {
        let mut s = String::new();
        for c in self.cells.iter().filter(|c| !c.spacer) {
            s.push(c.ch);
            s.extend(c.zerowidth.iter());
        }
        s.trim_end().to_string()
    }
}

#[derive(Default)]
struct Shared {
    title: Option<String>,
    bell: bool,
    pty_write: Vec<u8>,
    /// Text a program copied with OSC 52.
    clipboard: Option<String>,
}

#[derive(Clone)]
struct Listener(Arc<Mutex<Shared>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let Ok(mut s) = self.0.lock() else { return };
        match event {
            Event::Title(t) => s.title = Some(t),
            Event::ResetTitle => s.title = None,
            Event::Bell => s.bell = true,
            Event::ClipboardStore(_, text) => s.clipboard = Some(text),
            Event::PtyWrite(t) => s.pty_write.extend_from_slice(t.as_bytes()),
            _ => {}
        }
    }
}

struct Dims {
    cols: usize,
    rows: usize,
}

impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

fn dims(size: TermSize) -> Dims {
    Dims {
        cols: usize::from(size.cols.max(1)),
        rows: usize::from(size.rows.max(1)),
    }
}

/// Incremental scanner for `ESC ] 7 ; <uri> (BEL | ESC \)`, tolerant of
/// sequences split across `feed` calls. alacritty does not surface OSC 7.
#[derive(Default)]
enum OscState {
    #[default]
    Idle,
    Esc,
    Body(Vec<u8>),
    BodyEsc(Vec<u8>),
}

const OSC_MAX: usize = 4096;

#[derive(Default)]
struct Osc7Scanner {
    state: OscState,
}

impl Osc7Scanner {
    fn scan(&mut self, bytes: &[u8], cwd: &mut Option<PathBuf>) {
        for &b in bytes {
            let state = std::mem::take(&mut self.state);
            self.state = match state {
                OscState::Idle => {
                    if b == 0x1b {
                        OscState::Esc
                    } else {
                        OscState::Idle
                    }
                }
                OscState::Esc => match b {
                    b']' => OscState::Body(Vec::new()),
                    0x1b => OscState::Esc,
                    _ => OscState::Idle,
                },
                OscState::Body(mut v) => match b {
                    0x07 => {
                        finish(&v, cwd);
                        OscState::Idle
                    }
                    0x1b => OscState::BodyEsc(v),
                    _ if v.len() >= OSC_MAX => OscState::Idle,
                    _ => {
                        v.push(b);
                        OscState::Body(v)
                    }
                },
                OscState::BodyEsc(v) => match b {
                    b'\\' => {
                        finish(&v, cwd);
                        OscState::Idle
                    }
                    b']' => OscState::Body(Vec::new()),
                    0x1b => OscState::Esc,
                    _ => OscState::Idle,
                },
            };
        }
    }
}

fn finish(body: &[u8], cwd: &mut Option<PathBuf>) {
    let Some(uri) = body.strip_prefix(b"7;") else {
        return;
    };
    let Some(rest) = uri.strip_prefix(b"file://") else {
        return;
    };
    let Some(slash) = rest.iter().position(|&c| c == b'/') else {
        return;
    };
    let decoded = percent_decode(&rest[slash..]);
    if let Ok(s) = String::from_utf8(decoded) {
        *cwd = Some(PathBuf::from(s));
    }
}

fn percent_decode(input: &[u8]) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%'
            && i + 2 < input.len()
            && let (Some(h), Some(l)) = (hex(input[i + 1]), hex(input[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

const ANSI16: [(u8, u8, u8); 16] = [
    (0x00, 0x00, 0x00),
    (0xcd, 0x00, 0x00),
    (0x00, 0xcd, 0x00),
    (0xcd, 0xcd, 0x00),
    (0x00, 0x00, 0xee),
    (0xcd, 0x00, 0xcd),
    (0x00, 0xcd, 0xcd),
    (0xe5, 0xe5, 0xe5),
    (0x7f, 0x7f, 0x7f),
    (0xff, 0x00, 0x00),
    (0x00, 0xff, 0x00),
    (0xff, 0xff, 0x00),
    (0x5c, 0x5c, 0xff),
    (0xff, 0x00, 0xff),
    (0x00, 0xff, 0xff),
    (0xff, 0xff, 0xff),
];

/// Default xterm 256-colour palette.
fn palette(i: u8) -> Rgb {
    match i {
        0..=15 => {
            let (r, g, b) = ANSI16[usize::from(i)];
            Rgb::new(r, g, b)
        }
        16..=231 => {
            let n = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            Rgb::new(level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        232..=255 => {
            let v = 8 + 10 * (i - 232);
            Rgb::new(v, v, v)
        }
    }
}

fn resolve(color: Color, default: Rgb) -> (Rgb, Option<u8>) {
    match color {
        Color::Spec(c) => (Rgb::new(c.r, c.g, c.b), None),
        Color::Indexed(i) => (palette(i), Some(i)),
        Color::Named(n) => {
            let idx = n as usize;
            match idx {
                0..=15 => (palette(idx as u8), Some(idx as u8)),
                // Dim* variants follow Cursor at 259..: map to the base 0..=7 colour.
                259..=266 => {
                    let base = (idx - 259) as u8;
                    (palette(base), Some(base))
                }
                _ => match n {
                    NamedColor::DimForeground => (DEFAULT_FG, None),
                    NamedColor::BrightForeground => (DEFAULT_FG, None),
                    _ => (default, None),
                },
            }
        }
    }
}

const BACKSPACE: u8 = 0x08;

pub struct TerminalModel {
    term: Term<Listener>,
    parser: Processor,
    shared: Arc<Mutex<Shared>>,
    scanner: Osc7Scanner,
    cwd: Option<PathBuf>,
    /// Configured scrollback, in lines.
    history_cap: usize,
    /// Lines scrolled into history since creation, including lines that
    /// were evicted again because scrollback was full.
    scrolled_total: u64,
}

/// `feed` processes input in slices of this size. A slice scrolls at most
/// about one line per byte, which stays below alacritty's 1,000-row storage
/// cache, so raising and restoring the history limit per slice reuses rows
/// instead of reallocating them (measured: a 4 KiB slice made a flood at
/// full scrollback 20x slower; 512 bytes is as fast as feeding unsliced).
const FEED_CHUNK: usize = 512;

impl TerminalModel {
    pub fn new(size: TermSize, scrollback: u32) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let config = Config {
            scrolling_history: scrollback as usize,
            // Programs may copy to the clipboard (OSC 52; tmux uses it) but
            // never read it.
            osc52: alacritty_terminal::term::Osc52::OnlyCopy,
            ..Config::default()
        };
        let term = Term::new(config, &dims(size), Listener(shared.clone()));
        Self {
            term,
            parser: Processor::new(),
            shared,
            scanner: Osc7Scanner::default(),
            cwd: None,
            history_cap: scrollback as usize,
            scrolled_total: 0,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.scanner.scan(bytes, &mut self.cwd);
        for chunk in bytes.chunks(FEED_CHUNK) {
            self.feed_chunk(chunk);
        }
    }

    /// Feeds one slice and counts the lines it scrolls into history. Once
    /// scrollback is full, `history_size` no longer grows, so the history
    /// limit is raised for the duration of the slice (alacritty only
    /// allocates rows that are actually used), the growth is measured, and
    /// the limit is restored, which evicts the oldest lines as usual.
    fn feed_chunk(&mut self, chunk: &[u8]) {
        let alt_before = self.term.mode().contains(TermMode::ALT_SCREEN);
        let before = self.term.grid().history_size();
        if !alt_before {
            // At most `screen_lines` scroll per byte (CSI n S is clamped to
            // the scroll region), so this headroom is never exceeded.
            let headroom = chunk
                .len()
                .saturating_mul(self.term.grid().screen_lines().max(1));
            let limit = self.history_cap.saturating_add(headroom);
            self.term.grid_mut().update_history(limit);
        }
        self.advance(chunk);
        // The alternate screen has no history. A slice that switches screens
        // is not counted (rare; selections may then be off by its lines).
        if !self.term.mode().contains(TermMode::ALT_SCREEN) {
            if !alt_before {
                let after = self.term.grid().history_size();
                self.scrolled_total += after.saturating_sub(before) as u64;
            }
            let cap = self.history_cap;
            self.term.grid_mut().update_history(cap);
        }
    }

    /// Runs `bytes` through the parser, with Backspace fixed up across a
    /// soft wrap (see [`TerminalModel::backspace`]).
    fn advance(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some(i) = rest.iter().position(|&b| b == BACKSPACE) {
            self.parser.advance(&mut self.term, &rest[..i]);
            self.backspace();
            rest = &rest[i + 1..];
        }
        self.parser.advance(&mut self.term, rest);
    }

    /// Backspace, as kitty and VTE do it, so erasing typed text works across
    /// a wrapped line. A program in plain line mode (an installer's prompt,
    /// `read`) erases each character with "BS space BS" and does not know
    /// the line wrapped; alacritty alone stops at column 0, leaving erased
    /// text on screen, and after a character in the last column it steps
    /// back one cell too many.
    ///
    /// - At column 0, when the line above wrapped into this one, the cursor
    ///   moves to the last cell of the line above.
    /// - With a wrap pending (a character was just written in the last
    ///   column) the cursor stays on that last cell.
    fn backspace(&mut self) {
        // While a synchronized update is buffered, the parser has not
        // applied earlier bytes yet: let it handle this one in order.
        if self.parser.sync_bytes_count() > 0 {
            self.parser.advance(&mut self.term, &[BACKSPACE]);
            return;
        }
        let before = self.term.grid().cursor.point;
        let pending_wrap = self.term.grid().cursor.input_needs_wrap;
        self.parser.advance(&mut self.term, &[BACKSPACE]);
        let grid = self.term.grid_mut();
        let after = grid.cursor.point;
        let cols = grid.columns();
        if pending_wrap && after.line == before.line && after.column + 1 == before.column {
            grid.cursor.point = before;
            grid.cursor.input_needs_wrap = false;
        } else if after == before && before.column == Column(0) && before.line > Line(0) && cols > 0
        {
            let above = Line(before.line.0 - 1);
            let last = Point::new(above, Column(cols - 1));
            if grid[last].flags.contains(Flags::WRAPLINE) {
                grid.cursor.point = Point::new(above, Column(cols - 1));
                grid.cursor.input_needs_wrap = false;
            }
        }
    }

    /// Lines scrolled into history since creation, counting lines that
    /// scrollback evicted again. Selections and search hits shift up by
    /// the difference between two readings.
    pub fn scrolled_total(&self) -> u64 {
        self.scrolled_total
    }

    pub fn resize(&mut self, size: TermSize) {
        self.term.resize(dims(size));
    }

    /// Changes the scrollback limit; extra history is dropped now (or on
    /// the next output while the alternate screen is shown).
    pub fn set_scrollback(&mut self, lines: u32) {
        self.history_cap = lines as usize;
        if !self.term.mode().contains(TermMode::ALT_SCREEN) {
            let cap = self.history_cap;
            self.term.grid_mut().update_history(cap);
        }
    }

    /// Snapshot of the visible viewport (respecting scroll position).
    pub fn rows(&self) -> Vec<RowSnapshot> {
        let grid = self.term.grid();
        let offset = grid.display_offset() as i32;
        let cols = grid.columns();
        (0..grid.screen_lines() as i32)
            .map(|y| {
                let line = Line(y - offset);
                let cells = (0..cols)
                    .map(|x| {
                        let cell = &grid[Point::new(line, Column(x))];
                        let (fg, fg_index) = resolve(cell.fg, DEFAULT_FG);
                        let (bg, bg_index) = resolve(cell.bg, DEFAULT_BG);
                        let f = cell.flags;
                        let spacer =
                            f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
                        CellSnapshot {
                            ch: if spacer { ' ' } else { cell.c },
                            zerowidth: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
                            wide: f.contains(Flags::WIDE_CHAR),
                            spacer,
                            fg,
                            bg,
                            fg_index,
                            bg_index,
                            bold: f.intersects(Flags::BOLD),
                            italic: f.contains(Flags::ITALIC),
                            underline: f.intersects(Flags::UNDERLINE | Flags::DOUBLE_UNDERLINE),
                            inverse: f.contains(Flags::INVERSE),
                        }
                    })
                    .collect();
                RowSnapshot { cells }
            })
            .collect()
    }

    /// Cursor position as `(row, col)`, zero-based, within the live screen.
    pub fn cursor(&self) -> (u16, u16) {
        let p = self.term.grid().cursor.point;
        (p.line.0.max(0) as u16, p.column.0 as u16)
    }

    /// Text of the live cursor line, from the start up to the cursor
    /// (whatever the scroll position). Wide spacers are skipped.
    pub fn cursor_line(&self) -> String {
        let grid = self.term.grid();
        let p = grid.cursor.point;
        let end = p.column.0.min(grid.columns());
        let mut s = String::new();
        for x in 0..end {
            let cell = &grid[Point::new(p.line, Column(x))];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            s.push(cell.c);
        }
        s
    }

    /// The cursor's logical line (rows a long line wrapped onto joined), for
    /// command history (#105): the text before the cursor, and the whole
    /// line with trailing spaces dropped. Wide spacers are skipped.
    pub fn cursor_logical_line(&self) -> opnterm_core::cmd_history::CursorLine {
        let grid = self.term.grid();
        let cols = grid.columns();
        let p = grid.cursor.point;
        let wraps = |line: i32| {
            cols > 0
                && grid[Point::new(Line(line), Column(cols - 1))]
                    .flags
                    .contains(Flags::WRAPLINE)
        };
        let (top, bottom) = (self.first_line(), self.last_line());
        let mut start = p.line.0;
        while start > top && wraps(start - 1) {
            start -= 1;
        }
        let mut end = p.line.0;
        while end < bottom && wraps(end) {
            end += 1;
        }
        let mut before = String::new();
        let mut whole = String::new();
        for line in start..=end {
            self.for_each_cell(line, |x, ch| {
                if line < p.line.0 || (line == p.line.0 && usize::from(x) < p.column.0) {
                    before.push(ch);
                }
                whole.push(ch);
            });
        }
        let len = whole.trim_end().len();
        whole.truncate(len);
        opnterm_core::cmd_history::CursorLine { before, whole }
    }

    pub fn title(&self) -> Option<String> {
        self.shared.lock().ok().and_then(|s| s.title.clone())
    }

    pub fn cwd(&self) -> Option<PathBuf> {
        self.cwd.clone()
    }

    /// Positive scrolls up into history, negative back toward the live screen.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// Everything in scrollback and on screen as plain text, oldest first:
    /// wrapped lines are joined, trailing spaces and empty lines at the end
    /// dropped ("Save scrollback", "Copy all").
    pub fn all_text(&self) -> String {
        let cols = self.term.grid().columns();
        let mut out = String::new();
        let mut line_buf = String::new();
        for line in self.first_line()..=self.last_line() {
            self.for_each_cell(line, |_, ch| line_buf.push(ch));
            let wraps = cols > 0
                && self.term.grid()[Point::new(Line(line), Column(cols - 1))]
                    .flags
                    .contains(Flags::WRAPLINE);
            if !wraps {
                out.push_str(line_buf.trim_end());
                out.push('\n');
                line_buf.clear();
            }
        }
        out.push_str(line_buf.trim_end());
        let end = out.trim_end().len();
        out.truncate(end);
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    /// Forgets the scrollback history (the screen stays).
    pub fn clear_history(&mut self) {
        self.term.grid_mut().clear_history();
    }

    /// Number of lines currently held in scrollback history.
    pub fn history_size(&self) -> usize {
        self.term.grid().history_size()
    }

    /// Oldest line index (negative = scrollback); see `search` for the convention.
    pub(crate) fn first_line(&self) -> i32 {
        -(self.term.grid().history_size() as i32)
    }

    /// Bottom screen line index.
    pub(crate) fn last_line(&self) -> i32 {
        self.term.grid().screen_lines() as i32 - 1
    }

    fn grid_cell(&self, line: i32, col: u16) -> &alacritty_terminal::term::cell::Cell {
        &self.term.grid()[Point::new(Line(line), Column(usize::from(col)))]
    }

    /// Calls `f(column, char)` for each non-spacer cell of a line.
    pub(crate) fn for_each_cell(&self, line: i32, mut f: impl FnMut(u16, char)) {
        let row = &self.term.grid()[Line(line)];
        for (x, c) in row[..].iter().enumerate() {
            if !c
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                f(x as u16, c.c);
            }
        }
    }

    /// `(column, char)` for each non-spacer cell of a line.
    pub(crate) fn line_cells(&self, line: i32) -> Vec<(u16, char)> {
        (0..self.term.grid().columns())
            .filter_map(|x| {
                let c = self.grid_cell(line, x as u16);
                let spacer = c
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
                (!spacer).then_some((x as u16, c.c))
            })
            .collect()
    }

    pub(crate) fn cell_width(&self, line: i32, col: u16) -> u16 {
        if self.grid_cell(line, col).flags.contains(Flags::WIDE_CHAR) {
            2
        } else {
            1
        }
    }

    pub(crate) fn line_zerowidth(&self, line: i32, col: u16) -> Vec<char> {
        self.grid_cell(line, col)
            .zerowidth()
            .map(<[char]>::to_vec)
            .unwrap_or_default()
    }

    /// Whether the line soft-wraps into the next one.
    pub(crate) fn line_wrapped(&self, line: i32) -> bool {
        let last = self.term.grid().columns() as u16 - 1;
        self.grid_cell(line, last).flags.contains(Flags::WRAPLINE)
    }

    /// Text a program copied to the clipboard (OSC 52) since the last call.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.shared.lock().ok().and_then(|mut s| s.clipboard.take())
    }

    /// Returns whether a bell rang since the last call.
    pub fn take_bell(&mut self) -> bool {
        self.shared
            .lock()
            .map(|mut s| std::mem::take(&mut s.bell))
            .unwrap_or(false)
    }

    /// Bytes the emulator wants written back to the pty (e.g. device reports).
    pub fn take_pty_writes(&mut self) -> Vec<u8> {
        self.shared
            .lock()
            .map(|mut s| std::mem::take(&mut s.pty_write))
            .unwrap_or_default()
    }
}

impl TerminalModel {
    /// How many lines the viewport is scrolled up into history (0 = live).
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Number of visible rows.
    pub fn screen_lines(&self) -> usize {
        self.term.grid().screen_lines()
    }

    /// Number of columns.
    pub fn columns(&self) -> usize {
        self.term.grid().columns()
    }

    /// Back to the live screen.
    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Scrolls so `line` (alacritty convention) is visible, roughly centred.
    /// No-op when it already is.
    pub fn scroll_to_line(&mut self, line: i32) {
        let rows = self.screen_lines() as i32;
        let offset = self.display_offset() as i32;
        let top = -offset;
        if line >= top && line < top + rows {
            return;
        }
        let max = self.history_size() as i32;
        let target = (rows / 2 - line).clamp(0, max);
        self.term.scroll_display(Scroll::Delta(target - offset));
    }

    /// The URL (see [`crate::find_urls`]) covering cell `(line, col)`, if any.
    pub fn url_at(&self, line: i32, col: u16) -> Option<String> {
        if line < self.first_line() || line > self.last_line() {
            return None;
        }
        let mut text = String::new();
        // Column of each byte's char, so URL byte ranges map back to cells.
        let mut cols: Vec<u16> = Vec::new();
        for (c, ch) in self.line_cells(line) {
            let before = text.len();
            text.push(ch);
            cols.extend(std::iter::repeat_n(c, text.len() - before));
        }
        crate::find_urls(&text).into_iter().find_map(|r| {
            let first = cols[r.start];
            let last = cols[r.end - 1];
            (col >= first && col <= last).then(|| text[r].to_string())
        })
    }
}
