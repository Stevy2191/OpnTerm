// SPDX-License-Identifier: GPL-3.0-or-later
//! Turns a row snapshot into paint batches: text runs that share a style,
//! background runs, and selection/search highlight runs. The GPUI element
//! maps colours to the skin and paints these at `col × cell_width`.

use std::ops::Range;

use opnterm_highlight::{ColorRef, Highlighter};

use crate::model::{CellSnapshot, DEFAULT_BG, DEFAULT_FG, Rgb, RowSnapshot, TermMode};
use crate::search::Match;
use crate::selection::SelRange;

/// Output highlighting styles for a range of cells in one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSpan {
    pub cols: Range<u16>,
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// Highlighting is off on the alternate screen (vim, htop, less).
pub fn highlights_enabled(mode: TermMode) -> bool {
    !mode.contains(TermMode::ALT_SCREEN)
}

/// The row's text (wide spacers skipped, combining marks kept) and, for each
/// byte of it, the column of the cell it came from.
pub fn row_text_map(row: &RowSnapshot) -> (String, Vec<u16>) {
    let mut text = String::new();
    let mut cols = Vec::new();
    for (x, c) in row.cells.iter().enumerate() {
        if c.spacer {
            continue;
        }
        text.push(c.ch);
        text.extend(c.zerowidth.iter());
        cols.resize(text.len(), x as u16);
    }
    (text, cols)
}

/// Matches a row against a profile and maps the byte spans to cell columns.
/// `resolve` turns skin slots into colours.
pub fn style_spans(
    row: &RowSnapshot,
    hl: &Highlighter,
    resolve: &dyn Fn(&ColorRef) -> Rgb,
) -> Vec<StyleSpan> {
    let (text, cols) = row_text_map(row);
    hl.spans(&text)
        .into_iter()
        .filter(|s| !s.range.is_empty())
        .map(|s| {
            let last = cols[s.range.end - 1];
            let width = if row.cells.get(usize::from(last)).is_some_and(|c| c.wide) {
                2
            } else {
                1
            };
            StyleSpan {
                cols: cols[s.range.start]..last + width,
                fg: s.fg.as_ref().map(resolve),
                bg: s.bg.as_ref().map(resolve),
                bold: s.bold,
                italic: s.italic,
                underline: s.underline,
            }
        })
        .collect()
}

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
    styles: &[StyleSpan],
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
        let (mut fg, mut bg) = cell_colors(cell);
        let (mut bold, mut italic, mut underline) = (cell.bold, cell.italic, cell.underline);
        // Highlighting only restyles cells the program left in the default
        // colours, so `ls --color` and coloured prompts are never changed.
        if fg == TermColor::DefaultFg
            && let Some(st) = styles.iter().find(|s| s.cols.contains(&col))
        {
            if let Some(c) = st.fg {
                fg = TermColor::Rgb(c);
            }
            if let Some(c) = st.bg
                && bg == TermColor::DefaultBg
            {
                bg = TermColor::Rgb(c);
            }
            bold |= st.bold;
            italic |= st.italic;
            underline |= st.underline;
        }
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
                && r.bold == bold
                && r.italic == italic
                && r.underline == underline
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
        if cell.ch == ' ' && single && !underline {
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
            bold,
            italic,
            underline,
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
