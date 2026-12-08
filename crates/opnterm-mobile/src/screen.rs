// SPDX-License-Identifier: GPL-3.0-or-later
//! The terminal screen as Kotlin draws it: rows of styled runs placed on a
//! cell grid, plus the cursor.

use opnterm_term::layout::{TermColor, cell_colors};
use opnterm_term::{CellSnapshot, Rgb, RowSnapshot, TermMode, TerminalModel};

use crate::look::TermColors;

/// A stretch of cells with the same style. Kotlin draws `text` starting at
/// column `col`, `cells` columns wide (a wide character is its own run with
/// `cells == 2`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Run {
    pub col: u16,
    pub cells: u16,
    pub text: String,
    /// 0xRRGGBB, with reverse video already applied.
    pub fg: u32,
    pub bg: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScreenRow {
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Screen {
    pub cols: u16,
    pub rows: u16,
    pub lines: Vec<ScreenRow>,
    /// Viewport row of the cursor; `None` while scrolled back past it or
    /// when the program hid it.
    pub cursor_row: Option<u16>,
    pub cursor_col: u16,
    /// Lines scrolled back from the bottom (0 = live).
    pub scrolled_back: u32,
    /// The window title the program set, if any.
    pub title: Option<String>,
    /// The terminal's background and cursor, 0xRRGGBB (#112).
    pub bg: u32,
    pub cursor: u32,
}

fn rgb(c: Rgb) -> u32 {
    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

/// Same style, so the two cells can share a run.
fn same_style(a: &CellSnapshot, b: &CellSnapshot) -> bool {
    a.fg == b.fg
        && a.bg == b.bg
        && a.bold == b.bold
        && a.italic == b.italic
        && a.underline == b.underline
        && a.inverse == b.inverse
}

/// A cell's colours: the theme's for the default and the 16 ANSI colours,
/// else the program's own.
fn colours(c: &CellSnapshot, theme: Option<&TermColors>) -> (u32, u32) {
    let Some(t) = theme else {
        return if c.inverse {
            (rgb(c.bg), rgb(c.fg))
        } else {
            (rgb(c.fg), rgb(c.bg))
        };
    };
    let pick = |tc: TermColor| match tc {
        TermColor::DefaultFg => t.fg & 0xff_ffff,
        TermColor::DefaultBg => t.bg & 0xff_ffff,
        TermColor::Palette(i) => t.ansi.get(usize::from(i)).copied().unwrap_or(0) & 0xff_ffff,
        TermColor::Rgb(c) => rgb(c),
    };
    let (fg, bg) = cell_colors(c);
    (pick(fg), pick(bg))
}

pub(crate) fn row_runs(row: &RowSnapshot, theme: Option<&TermColors>) -> ScreenRow {
    let mut runs: Vec<Run> = Vec::new();
    let mut last: Option<&CellSnapshot> = None;
    for (x, cell) in row.cells.iter().enumerate() {
        if cell.spacer {
            continue;
        }
        let col = u16::try_from(x).unwrap_or(u16::MAX);
        let mut text = String::new();
        text.push(cell.ch);
        text.extend(cell.zerowidth.iter());
        let extend = !cell.wide
            && last.is_some_and(|l| !l.wide && same_style(l, cell))
            && runs.last().is_some_and(|r| r.col + r.cells == col);
        if extend && let Some(r) = runs.last_mut() {
            r.text.push_str(&text);
            r.cells += 1;
        } else {
            let (fg, bg) = colours(cell, theme);
            runs.push(Run {
                col,
                cells: if cell.wide { 2 } else { 1 },
                text,
                fg,
                bg,
                bold: cell.bold,
                italic: cell.italic,
                underline: cell.underline,
            });
        }
        last = Some(cell);
    }
    ScreenRow { runs }
}

pub(crate) fn snapshot(model: &TerminalModel, theme: Option<&TermColors>) -> Screen {
    let rows = model.rows();
    let offset = model.display_offset();
    let (cursor_row, cursor_col) = model.cursor();
    let visible = model.mode().contains(TermMode::SHOW_CURSOR);
    // The cursor is on the live screen; scrolled back, it moves down.
    let row = usize::from(cursor_row) + offset;
    Screen {
        cols: u16::try_from(model.columns()).unwrap_or(u16::MAX),
        rows: u16::try_from(model.screen_lines()).unwrap_or(u16::MAX),
        lines: rows.iter().map(|r| row_runs(r, theme)).collect(),
        cursor_row: (visible && row < rows.len()).then(|| u16::try_from(row).unwrap_or(0)),
        cursor_col,
        scrolled_back: u32::try_from(offset).unwrap_or(u32::MAX),
        title: model.title(),
        bg: theme.map_or(0x15171c, |t| t.bg & 0xff_ffff),
        cursor: theme.map_or(0xd0d4dc, |t| t.cursor & 0xff_ffff),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::session::TermSize;

    fn model(cols: u16, rows: u16) -> TerminalModel {
        TerminalModel::new(
            TermSize {
                cols,
                rows,
                px_width: 0,
                px_height: 0,
            },
            100,
        )
    }

    #[test]
    fn plain_text_is_one_run_per_style() {
        let mut m = model(20, 3);
        m.feed(b"ab\x1b[31mcd\x1b[0me");
        let s = snapshot(&m, None);
        let runs = &s.lines[0].runs;
        assert_eq!(runs[0].text, "ab");
        assert_eq!((runs[0].col, runs[0].cells), (0, 2));
        assert_eq!(runs[1].text, "cd");
        assert_eq!(runs[1].col, 2);
        assert_ne!(runs[1].fg, runs[0].fg);
        assert!(runs[2].text.starts_with('e'));
        assert_eq!(s.cursor_row, Some(0));
        assert_eq!(s.cursor_col, 5);
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut m = model(10, 2);
        m.feed("a\u{4e16}b".as_bytes());
        let runs = &snapshot(&m, None).lines[0].runs;
        assert_eq!(runs[0].text, "a");
        assert_eq!(
            (runs[1].text.as_str(), runs[1].col, runs[1].cells),
            ("\u{4e16}", 1, 2)
        );
        assert_eq!(runs[2].col, 3);
        assert!(runs[2].text.starts_with('b'));
    }

    #[test]
    fn a_theme_colours_the_default_and_ansi_colours() {
        let mut m = model(10, 2);
        // Red text, then default text.
        m.feed(b"\x1b[31mR\x1b[0mD");
        let theme = TermColors {
            bg: 0xff282a36,
            fg: 0xfff8f8f2,
            cursor: 0xfff8f8f2,
            selection: 0xff44475a,
            ansi: (0..16).map(|i| 0xff00_0000 | (i * 0x10)).collect(),
        };
        let s = snapshot(&m, Some(&theme));
        let runs = &s.lines[0].runs;
        assert_eq!((runs[0].fg, runs[0].bg), (0x10, 0x282a36));
        assert_eq!(runs[1].fg, 0xf8f8f2);
        assert_eq!((s.bg, s.cursor), (0x282a36, 0xf8f8f2));
        assert_eq!(snapshot(&m, None).bg, 0x15171c);
    }

    #[test]
    fn reverse_video_swaps_colours() {
        let mut m = model(10, 2);
        m.feed(b"a\x1b[7mb");
        let runs = &snapshot(&m, None).lines[0].runs;
        assert_eq!(runs[1].fg, runs[0].bg);
        assert_eq!(runs[1].bg, runs[0].fg);
    }

    #[test]
    fn hidden_cursor_is_none() {
        let mut m = model(10, 2);
        m.feed(b"\x1b[?25l");
        assert_eq!(snapshot(&m, None).cursor_row, None);
    }
}
