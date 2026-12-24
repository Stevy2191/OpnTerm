// SPDX-License-Identifier: AGPL-3.0-or-later
//! The screen of a terminal running on the server: a terminal emulator fed
//! with everything the host sends, so a device that attaches later gets
//! the screen, its scrollback and the terminal's modes as they are now.
//!
//! [`Screen::snapshot`] writes that state as plain escape sequences, which
//! any terminal (xterm.js in the browser, the apps' emulator) draws. The
//! viewer's size is applied first, so the snapshot fits its window.
//!
//! Known gap: while a full-screen program uses the alternate screen, only
//! that screen is sent (the emulator keeps the normal screen's lines, but
//! does not expose them); they come back when the program redraws.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use opnterm_proto::server_sessions::Size;

/// Longest title kept.
const MAX_TITLE: usize = 200;
/// The most output kept as it came for a session's first viewer.
const MAX_START: usize = 64 * 1024;
/// How long after its start a session's first viewer gets it. Later, the
/// host no longer waits for answers to what it asked.
const START_FOR: Duration = Duration::from_secs(30);

#[derive(Clone, Default)]
struct Listener {
    title: Arc<Mutex<Option<String>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let mut t = self.title.lock().unwrap_or_else(|p| p.into_inner());
        match event {
            Event::Title(s) => *t = Some(clean_title(&s)),
            Event::ResetTitle => *t = None,
            // Answers to the host's queries (cursor position and the like)
            // come from the viewers' terminals, not from here: two answers
            // would confuse the program that asked.
            _ => {}
        }
    }
}

/// The title without control characters, at most [`MAX_TITLE`] characters.
fn clean_title(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE)
        .collect()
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

pub struct Screen {
    term: Term<Listener>,
    parser: Processor,
    title: Arc<Mutex<Option<String>>>,
    /// The output so far as it came, until the first viewer has it.
    start: Option<Vec<u8>>,
    started: Instant,
}

impl Screen {
    pub fn new(size: Size, scrollback: usize) -> Screen {
        let size = size.clamped();
        let listener = Listener::default();
        let title = listener.title.clone();
        let config = Config {
            scrolling_history: scrollback,
            ..Config::default()
        };
        let dims = Dims {
            cols: usize::from(size.cols),
            rows: usize::from(size.rows),
        };
        Screen {
            term: Term::new(config, &dims, listener),
            parser: Processor::new(),
            title,
            start: Some(Vec::new()),
            started: Instant::now(),
        }
    }

    /// What the next viewer to attach is sent. The first one of a session
    /// that just started gets its output as it came, as from a connection
    /// of its own: what its tab showed before stays, and its terminal
    /// answers what the host asked. Anyone else gets a [`Self::snapshot`].
    pub fn first_view(&mut self) -> Vec<u8> {
        match self.start.take() {
            Some(start) if self.started.elapsed() < START_FOR => start,
            _ => self.snapshot(),
        }
    }

    /// Feeds output from the host.
    pub fn advance(&mut self, bytes: &[u8]) {
        if let Some(start) = &mut self.start {
            if start.len() + bytes.len() <= MAX_START {
                start.extend_from_slice(bytes);
            } else {
                self.start = None;
            }
        }
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn size(&self) -> Size {
        let g = self.term.grid();
        Size {
            cols: g.columns() as u16,
            rows: g.screen_lines() as u16,
        }
    }

    pub fn resize(&mut self, size: Size) {
        let size = size.clamped();
        if size == self.size() {
            return;
        }
        self.term.resize(Dims {
            cols: usize::from(size.cols),
            rows: usize::from(size.rows),
        });
    }

    pub fn title(&self) -> Option<String> {
        self.title.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Whether a full-screen program has the alternate screen.
    pub fn alternate(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// The screen, its scrollback, the cursor and the modes, as escape
    /// sequences that draw them on a terminal of the same size.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 * 1024);
        // A full reset first: the viewer may already show something.
        out.extend_from_slice(b"\x1bc");
        let grid = self.term.grid();
        let cols = grid.columns();
        let rows = grid.screen_lines();
        let mode = *self.term.mode();
        let mut pen = Pen::default();
        if mode.contains(TermMode::ALT_SCREEN) {
            out.extend_from_slice(b"\x1b[?1049h\x1b[H\x1b[2J");
            for r in 0..rows {
                out.extend_from_slice(format!("\x1b[{};1H", r + 1).as_bytes());
                write_row(&mut out, &grid[Line(r as i32)], cols, false, &mut pen);
            }
        } else {
            let top = -(grid.history_size() as i32);
            let bottom = rows as i32 - 1;
            for l in top..=bottom {
                let row = &grid[Line(l)];
                let wrapped = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
                write_row(&mut out, row, cols, wrapped, &mut pen);
                if l != bottom && !wrapped {
                    pen.reset(&mut out);
                    out.extend_from_slice(b"\r\n");
                }
            }
        }
        pen.reset(&mut out);
        let cursor = grid.cursor.point;
        if mode.contains(TermMode::ALT_SCREEN) {
            out.extend_from_slice(
                format!("\x1b[{};{}H", cursor.line.0 + 1, cursor.column.0 + 1).as_bytes(),
            );
        } else {
            // Up from the last line written, not to a row counted from the
            // top: a viewer whose rows changed since it asked (its font
            // arrived) shows the lines scrolled by the difference, and an
            // absolute row would put the cursor that many rows off (#81).
            let up = rows
                .saturating_sub(1)
                .saturating_sub(cursor.line.0.max(0) as usize);
            if up > 0 {
                out.extend_from_slice(format!("\x1b[{up}A").as_bytes());
            }
            out.extend_from_slice(format!("\r\x1b[{}G", cursor.column.0 + 1).as_bytes());
        }
        write_modes(&mut out, mode);
        if let Some(t) = self.title() {
            out.extend_from_slice(b"\x1b]2;");
            out.extend_from_slice(t.as_bytes());
            out.push(0x07);
        }
        out
    }
}

/// The modes a program set that change how the viewer's terminal behaves.
fn write_modes(out: &mut Vec<u8>, mode: TermMode) {
    let set = |out: &mut Vec<u8>, on: bool, n: u16| {
        if on {
            out.extend_from_slice(format!("\x1b[?{n}h").as_bytes());
        }
    };
    if !mode.contains(TermMode::SHOW_CURSOR) {
        out.extend_from_slice(b"\x1b[?25l");
    }
    if !mode.contains(TermMode::LINE_WRAP) {
        out.extend_from_slice(b"\x1b[?7l");
    }
    if mode.contains(TermMode::APP_KEYPAD) {
        out.extend_from_slice(b"\x1b=");
    }
    set(out, mode.contains(TermMode::APP_CURSOR), 1);
    set(out, mode.contains(TermMode::MOUSE_REPORT_CLICK), 1000);
    set(out, mode.contains(TermMode::MOUSE_DRAG), 1002);
    set(out, mode.contains(TermMode::MOUSE_MOTION), 1003);
    set(out, mode.contains(TermMode::FOCUS_IN_OUT), 1004);
    set(out, mode.contains(TermMode::UTF8_MOUSE), 1005);
    set(out, mode.contains(TermMode::SGR_MOUSE), 1006);
    set(out, mode.contains(TermMode::BRACKETED_PASTE), 2004);
}

/// The attributes the viewer's terminal draws with, to send only changes.
#[derive(Clone, PartialEq)]
struct Pen {
    fg: Color,
    bg: Color,
    flags: Flags,
}

/// The flags that show (not the wide-character and wrapping markers).
const STYLE: Flags = Flags::INVERSE
    .union(Flags::BOLD)
    .union(Flags::ITALIC)
    .union(Flags::DIM)
    .union(Flags::HIDDEN)
    .union(Flags::STRIKEOUT)
    .union(Flags::ALL_UNDERLINES);

impl Default for Pen {
    fn default() -> Pen {
        Pen {
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            flags: Flags::empty(),
        }
    }
}

impl Pen {
    fn of(cell: &Cell) -> Pen {
        Pen {
            fg: cell.fg,
            bg: cell.bg,
            flags: cell.flags & STYLE,
        }
    }

    fn reset(&mut self, out: &mut Vec<u8>) {
        if *self != Pen::default() {
            out.extend_from_slice(b"\x1b[0m");
            *self = Pen::default();
        }
    }

    fn take(&mut self, next: Pen, out: &mut Vec<u8>) {
        if *self == next {
            return;
        }
        out.extend_from_slice(b"\x1b[0");
        let f = next.flags;
        for (flag, code) in [
            (Flags::BOLD, "1"),
            (Flags::DIM, "2"),
            (Flags::ITALIC, "3"),
            (Flags::UNDERLINE, "4"),
            (Flags::DOUBLE_UNDERLINE, "21"),
            (Flags::UNDERCURL, "4:3"),
            (Flags::DOTTED_UNDERLINE, "4:4"),
            (Flags::DASHED_UNDERLINE, "4:5"),
            (Flags::INVERSE, "7"),
            (Flags::HIDDEN, "8"),
            (Flags::STRIKEOUT, "9"),
        ] {
            if f.contains(flag) {
                out.push(b';');
                out.extend_from_slice(code.as_bytes());
            }
        }
        color(out, next.fg, false);
        color(out, next.bg, true);
        out.push(b'm');
        *self = next;
    }
}

fn color(out: &mut Vec<u8>, c: Color, background: bool) {
    let code = match c {
        Color::Named(n) => {
            let n = n as usize;
            match n {
                0..=7 => format!("{}", if background { 40 } else { 30 } + n),
                8..=15 => format!("{}", if background { 100 } else { 90 } + n - 8),
                // The default colors (and the renderer's own named ones).
                _ => return,
            }
        }
        Color::Indexed(i) => format!("{};5;{i}", if background { 48 } else { 38 }),
        Color::Spec(rgb) => format!(
            "{};2;{};{};{}",
            if background { 48 } else { 38 },
            rgb.r,
            rgb.g,
            rgb.b
        ),
    };
    out.push(b';');
    out.extend_from_slice(code.as_bytes());
}

/// A cell that shows nothing (trailing ones are left out).
fn blank(cell: &Cell) -> bool {
    cell.c == ' '
        && cell.bg == Color::Named(NamedColor::Background)
        && !cell
            .flags
            .intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
        && cell.zerowidth().is_none()
}

/// One row's cells with their attributes. A `full` row (one that wraps
/// into the next) is written to the last column, so the viewer wraps it
/// too; otherwise trailing blanks are left out.
fn write_row(out: &mut Vec<u8>, row: &Row<Cell>, cols: usize, full: bool, pen: &mut Pen) {
    let end = if full {
        cols
    } else {
        (0..cols)
            .rev()
            .find(|&c| !blank(&row[Column(c)]))
            .map_or(0, |c| c + 1)
    };
    let mut buf = [0u8; 4];
    for c in 0..end {
        let cell = &row[Column(c)];
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        pen.take(Pen::of(cell), out);
        let ch = if cell.c == '\0' { ' ' } else { cell.c };
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        if let Some(extra) = cell.zerowidth() {
            for z in extra {
                out.extend_from_slice(z.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(cols: u16, rows: u16) -> Size {
        Size { cols, rows }
    }

    /// The text a snapshot draws, on a fresh screen of the same size.
    fn redraw(s: &Screen) -> Screen {
        let mut copy = Screen::new(s.size(), 1000);
        copy.advance(&s.snapshot());
        copy
    }

    fn text(s: &Screen) -> Vec<String> {
        let g = s.term.grid();
        let top = -(g.history_size() as i32);
        (top..g.screen_lines() as i32)
            .map(|l| {
                let row = &g[Line(l)];
                (0..g.columns())
                    .map(|c| row[Column(c)].c)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    /// A new session in a tab that already shows something (Enter
    /// reconnects) must not wipe it: its first viewer gets the output as
    /// it came, without the reset a snapshot begins with.
    #[test]
    fn the_first_viewer_gets_the_output_as_it_came() {
        let mut s = Screen::new(size(20, 4), 100);
        s.advance(b"Welcome\r\n");
        s.advance(b"$ ");
        assert_eq!(s.first_view(), b"Welcome\r\n$ ");
        // Everyone after gets the screen.
        s.advance(b"ls\r\n");
        assert_eq!(s.first_view(), s.snapshot());
        // Too much came before anyone looked: the screen.
        let mut s = Screen::new(size(20, 4), 100);
        for _ in 0..=MAX_START / 8 {
            s.advance(b"a line\r\n");
        }
        assert_eq!(s.first_view(), s.snapshot());
        // So is a session nobody looked at for a while.
        let mut s = Screen::new(size(20, 4), 100);
        s.advance(b"$ ");
        s.started -= START_FOR;
        assert_eq!(s.first_view(), s.snapshot());
    }

    #[test]
    fn a_snapshot_redraws_the_screen_scrollback_and_cursor() {
        let mut s = Screen::new(size(20, 4), 100);
        for i in 0..10 {
            s.advance(format!("line {i}\r\n").as_bytes());
        }
        s.advance(b"\x1b[1;31mred\x1b[0m $ ");
        let copy = redraw(&s);
        assert_eq!(text(&copy), text(&s));
        assert_eq!(copy.term.grid().cursor.point, s.term.grid().cursor.point);
        // Colors and attributes come along.
        let g = copy.term.grid();
        let cell = &g[Line(3)][Column(0)];
        assert_eq!(cell.c, 'r');
        assert_eq!(cell.fg, Color::Named(NamedColor::Red));
        assert!(cell.flags.contains(Flags::BOLD));
    }

    /// The cursor in a viewer of `rows` rows after the snapshot, and the
    /// text of that viewer's cursor line.
    fn drawn_on(s: &Screen, rows: u16) -> (usize, String) {
        let mut viewer = Screen::new(size(s.size().cols, rows), 1000);
        viewer.advance(&s.snapshot());
        let g = viewer.term.grid();
        let p = g.cursor.point;
        let line = (0..g.columns())
            .map(|c| g[p.line][Column(c)].c)
            .collect::<String>()
            .trim_end()
            .to_string();
        (p.column.0, line)
    }

    #[test]
    fn the_cursor_stays_on_its_line_in_a_viewer_of_another_size() {
        // A viewer whose rows changed after it asked (its font arrived):
        // the cursor stays after the prompt, not rows below it (#81).
        let mut s = Screen::new(size(30, 25), 100);
        s.advance(b"Last login: today\r\nmotd 1\r\nmotd 2\r\nmotd 3\r\n[me@host ~]$ ");
        for rows in [21, 25, 30] {
            assert_eq!(
                drawn_on(&s, rows),
                (13, "[me@host ~]$".to_string()),
                "{rows} rows"
            );
        }
        // At the bottom of a screen with scrollback, too.
        for i in 0..40 {
            s.advance(format!("out {i}\r\n").as_bytes());
        }
        s.advance(b"[me@host ~]$ ls");
        for rows in [21, 25, 30] {
            assert_eq!(
                drawn_on(&s, rows),
                (15, "[me@host ~]$ ls".to_string()),
                "{rows} rows"
            );
        }
    }

    #[test]
    fn wrapped_lines_stay_one_line() {
        let mut s = Screen::new(size(10, 3), 100);
        s.advance(b"abcdefghijklmnop\r\nnext");
        let copy = redraw(&s);
        assert_eq!(text(&copy), text(&s));
        let g = copy.term.grid();
        assert!(g[Line(0)][Column(9)].flags.contains(Flags::WRAPLINE));
    }

    #[test]
    fn wide_characters_and_modes_come_along() {
        let mut s = Screen::new(size(10, 3), 100);
        s.advance("漢字 ok".as_bytes());
        s.advance(b"\x1b[?1h\x1b[?2004h\x1b[?25l\x1b]2;build\x07");
        let copy = redraw(&s);
        assert_eq!(text(&copy), text(&s));
        let m = *copy.term.mode();
        assert!(m.contains(TermMode::APP_CURSOR));
        assert!(m.contains(TermMode::BRACKETED_PASTE));
        assert!(!m.contains(TermMode::SHOW_CURSOR));
        assert_eq!(copy.title().as_deref(), Some("build"));
    }

    #[test]
    fn a_full_screen_program_is_redrawn_on_the_alternate_screen() {
        let mut s = Screen::new(size(12, 4), 100);
        s.advance(b"prompt $ vi\r\n\x1b[?1049h\x1b[H\x1b[2J~\r\n~\r\n\x1b[4;1H:wq");
        assert!(s.alternate());
        let copy = redraw(&s);
        assert!(copy.alternate());
        assert_eq!(text(&copy), text(&s));
        assert_eq!(copy.term.grid().cursor.point, s.term.grid().cursor.point);
    }

    #[test]
    fn resizing_keeps_the_text_and_titles_are_cleaned() {
        let mut s = Screen::new(size(20, 5), 100);
        s.advance(b"hello\r\nworld");
        s.resize(size(30, 8));
        assert_eq!(s.size(), size(30, 8));
        assert!(text(&s).iter().any(|l| l == "hello"));
        // Out of range sizes are clamped.
        s.resize(size(0, 0));
        assert_eq!(s.size(), size(2, 1));
        assert_eq!(clean_title("a\x07b\x1bc"), "abc");
        assert_eq!(clean_title(&"x".repeat(500)).len(), MAX_TITLE);
    }
}
