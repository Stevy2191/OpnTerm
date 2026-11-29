// SPDX-License-Identifier: GPL-3.0-or-later
//! Turns a row snapshot into paint batches: text runs that share a style,
//! background runs, and selection/search highlight runs. The GPUI element
//! maps colours to the skin and paints these at `col × cell_width`.

use crate::model::{CellSnapshot, DEFAULT_BG, DEFAULT_FG, Rgb, RowSnapshot};
use crate::search::Match;
use crate::selection::SelRange;

/// A cell colour before the skin is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermColor {
    /// The skin's text colour.
    DefaultFg,
    /// The skin's terminal background.
    DefaultBg,
    /// One of the 16 ANSI colours, taken from the skin palette.
    Palette(u8),
    /// A fixed colour (true colour or the 256-colour cube/greys).
    Rgb(Rgb),
}

fn color(rgb: Rgb, index: Option<u8>, default: Rgb, default_color: TermColor) -> TermColor {
    match index {
        Some(i) if i < 16 => TermColor::Palette(i),
        Some(_) => TermColor::Rgb(rgb),
        None if rgb == default => default_color,
        None => TermColor::Rgb(rgb),
    }
}

/// `(fg, bg)` of a cell, with reverse video applied.
pub fn cell_colors(c: &CellSnapshot) -> (TermColor, TermColor) {
    let fg = color(c.fg, c.fg_index, DEFAULT_FG, TermColor::DefaultFg);
    let bg = color(c.bg, c.bg_index, DEFAULT_BG, TermColor::DefaultBg);
    if c.inverse { (bg, fg) } else { (fg, bg) }
}

/// Text in one style starting at `col`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRun {
    pub col: u16,
    /// Cells covered.
    pub cells: u16,
    pub text: String,
    pub fg: TermColor,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Every char takes exactly one cell, so glyphs can be placed on the
    /// grid (`col + i`). False for a wide char or a char with combining
    /// marks, which are emitted as runs of their own.
    pub grid: bool,
}

/// A run of cells with a non-default background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgRun {
    pub col: u16,
    pub cells: u16,
    pub color: TermColor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightKind {
    Selection,
    Match,
    ActiveMatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightRun {
    pub col: u16,
    pub cells: u16,
    pub kind: HighlightKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowLayout {
    pub text: Vec<TextRun>,
    pub bg: Vec<BgRun>,
    pub highlights: Vec<HighlightRun>,
}

fn push_bg(out: &mut Vec<BgRun>, col: u16, color: TermColor) {
    if color == TermColor::DefaultBg {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.color == color
        && last.col + last.cells == col
    {
        last.cells += 1;
        return;
    }
    out.push(BgRun {
        col,
        cells: 1,
        color,
    });
}

fn push_highlight(out: &mut Vec<HighlightRun>, col: u16, kind: HighlightKind) {
    if let Some(last) = out.last_mut()
        && last.kind == kind
        && last.col + last.cells == col
    {
        last.cells += 1;
        return;
    }
    out.push(HighlightRun {
        col,
        cells: 1,
        kind,
    });
}

fn trim_run(mut r: TextRun) -> Option<TextRun> {
    if r.grid && !r.underline {
        let trimmed = r.text.trim_end_matches(' ').len();
        let removed = r.text.len() - trimmed;
        r.text.truncate(trimmed);
        r.cells -= removed as u16;
    }
    (!r.text.is_empty()).then_some(r)
}

/// Lays out one viewport row showing absolute `line`. `active` is the index
/// into `matches` of the current search hit.
pub fn layout_row(
    row: &RowSnapshot,
    line: i32,
    selection: Option<&SelRange>,
    matches: &[Match],
    active: Option<usize>,
) -> RowLayout {
    let mut out = RowLayout::default();
    let mut run: Option<TextRun> = None;
    let row_matches: Vec<(usize, &Match)> = matches
        .iter()
        .enumerate()
        .filter(|(_, m)| m.line == line)
        .collect();

    for (x, cell) in row.cells.iter().enumerate() {
        let col = x as u16;
        let (fg, bg) = cell_colors(cell);
        push_bg(&mut out.bg, col, bg);

        let hl = if selection.is_some_and(|s| s.contains(line, col)) {
            Some(HighlightKind::Selection)
        } else {
            row_matches
                .iter()
                .find(|(_, m)| m.cols.contains(&col))
                .map(|(i, _)| {
                    if Some(*i) == active {
                        HighlightKind::ActiveMatch
                    } else {
                        HighlightKind::Match
                    }
                })
        };
        if let Some(kind) = hl {
            push_highlight(&mut out.highlights, col, kind);
        }

        if cell.spacer {
            continue;
        }
        let single = !cell.wide && cell.zerowidth.is_empty();
        let same_style = |r: &TextRun| {
            r.grid
                && single
                && r.fg == fg
                && r.bold == cell.bold
                && r.italic == cell.italic
                && r.underline == cell.underline
                && r.col + r.cells == col
        };
        if let Some(r) = run.as_mut()
            && same_style(r)
        {
            r.text.push(cell.ch);
            r.cells += 1;
            continue;
        }
        if let Some(r) = run.take().and_then(trim_run) {
            out.text.push(r);
        }
        if cell.ch == ' ' && single && !cell.underline {
            continue;
        }
        let mut text = String::new();
        text.push(cell.ch);
        text.extend(cell.zerowidth.iter());
        let r = TextRun {
            col,
            cells: if cell.wide { 2 } else { 1 },
            text,
            fg,
            bold: cell.bold,
            italic: cell.italic,
            underline: cell.underline,
            grid: single,
        };
        if single {
            run = Some(r);
        } else {
            out.text.push(r);
        }
    }
    if let Some(r) = run.take().and_then(trim_run) {
        out.text.push(r);
    }
    out
}
