// SPDX-License-Identifier: GPL-3.0-or-later
//! Output highlighting in the row layout.

use opnterm_core::session::TermSize;
use opnterm_highlight::{ColorRef, Highlighter, builtin_profiles};
use opnterm_term::layout::{TermColor, highlights_enabled, layout_row, row_text_map, style_spans};
use opnterm_term::{HighlightCache, Rgb, Selection, SelectionKind, TermMode, TerminalModel};

fn model(text: &str) -> TerminalModel {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 60,
            rows: 2,
            px_width: 0,
            px_height: 0,
        },
        10,
    );
    m.feed(text.as_bytes());
    m
}

const DOWN: Rgb = Rgb::new(0xf0, 0xa3, 0x5e);
const OTHER: Rgb = Rgb::new(1, 2, 3);

fn resolve(c: &ColorRef) -> Rgb {
    match c {
        ColorRef::Slot(opnterm_highlight::Slot::Down) => DOWN,
        _ => OTHER,
    }
}

fn cisco() -> Highlighter {
    Highlighter::new(&builtin_profiles()[0]).unwrap()
}

#[test]
fn default_colored_cells_get_rule_color() {
    let m = model("Gi1/0/2 down");
    let row = &m.rows()[0];
    let styles = style_spans(row, &cisco(), &resolve);
    let l = layout_row(row, 0, None, &[], None, &styles);
    let down = l.text.iter().find(|r| r.text == "down").unwrap();
    assert_eq!(down.fg, TermColor::Rgb(DOWN));
    assert!(down.bold);
    assert_eq!(down.col, 8);
    let gi = l.text.iter().find(|r| r.text == "Gi1/0/2").unwrap();
    assert_eq!(gi.fg, TermColor::Rgb(OTHER));
}

#[test]
fn program_colored_cells_untouched() {
    let m = model("\x1b[31mdown\x1b[0m down");
    let row = &m.rows()[0];
    let styles = style_spans(row, &cisco(), &resolve);
    let l = layout_row(row, 0, None, &[], None, &styles);
    let runs: Vec<_> = l
        .text
        .iter()
        .map(|r| (r.text.as_str(), r.fg, r.bold))
        .collect();
    assert_eq!(
        runs,
        [
            ("down", TermColor::Palette(1), false),
            ("down", TermColor::Rgb(DOWN), true)
        ]
    );
}

#[test]
fn wide_chars_map_to_columns() {
    let m = model("日本 Gi1/0/1 up");
    let row = &m.rows()[0];
    let (text, cols) = row_text_map(row);
    assert!(text.starts_with("日本 Gi1/0/1 up"));
    assert_eq!(cols[0], 0);
    assert_eq!(cols[3], 2); // second wide char starts at column 2
    let styles = style_spans(row, &cisco(), &resolve);
    assert_eq!(styles[0].cols, 5..12);
    assert_eq!(styles[1].cols, 13..15);
}

#[test]
fn alt_screen_disables() {
    assert!(highlights_enabled(TermMode::empty()));
    assert!(!highlights_enabled(TermMode::ALT_SCREEN));
    let m = model("\x1b[?1049h");
    assert!(!highlights_enabled(m.mode()));
}

#[test]
fn cache_hits_and_invalidates() {
    let mut c = HighlightCache::new(2);
    let mut calls = 0;
    for _ in 0..3 {
        c.get_or_compute("a", || {
            calls += 1;
            Vec::new()
        });
    }
    assert_eq!((calls, c.hits()), (1, 2));
    c.get_or_compute("b", Vec::new);
    c.get_or_compute("c", Vec::new); // evicts "a", the oldest
    assert_eq!(c.len(), 2);
    let mut again = false;
    c.get_or_compute("a", || {
        again = true;
        Vec::new()
    });
    assert!(again);
    c.invalidate();
    assert!(c.is_empty());
}

#[test]
fn selection_text_unchanged_by_styles() {
    let m = model("Gi1/0/2 down 10.0.0.1");
    let mut sel = Selection::new(SelectionKind::Simple, (0, 0));
    sel.extend((0, 20));
    let before = m.selected_text(&sel);
    // Styles are only a drawing concern: the model never sees them.
    let row = &m.rows()[0];
    let styles = style_spans(row, &cisco(), &resolve);
    assert!(!styles.is_empty());
    let _ = layout_row(row, 0, None, &[], None, &styles);
    assert_eq!(m.selected_text(&sel), before);
    assert_eq!(before.as_deref(), Some("Gi1/0/2 down 10.0.0.1"));
}
