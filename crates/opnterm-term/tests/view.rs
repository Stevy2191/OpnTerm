// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure logic behind the terminal view: geometry, selection, row layout,
//! output coalescing, keystroke encoding, search state.

use bytes::Bytes;
use opnterm_core::session::{CloseReason, SessionEvent, TermSize};
use opnterm_term::grid::{
    CellMetrics, MAX_FONT_SIZE, MIN_FONT_SIZE, ScrollAccumulator, WheelAction, cell_at, grid_size,
    line_to_viewport, viewport_to_line, wheel_action, zoom,
};
use opnterm_term::layout::{HighlightKind, TermColor, layout_row};
use opnterm_term::pump::{close_reason_text, drain_batch};
use opnterm_term::{
    Match, Modifiers, SearchState, SelRange, Selection, SelectionKind, TermMode, TerminalModel,
    encode_keystroke, paste_bytes, paste_line_count,
};
use tokio::sync::mpsc;

fn size(cols: u16, rows: u16) -> TermSize {
    TermSize {
        cols,
        rows,
        px_width: 0,
        px_height: 0,
    }
}

const M: CellMetrics = CellMetrics {
    cell_width: 8.0,
    cell_height: 20.0,
};

#[test]
fn grid_size_fits_and_never_zero() {
    let s = grid_size(805.0, 419.0, M);
    assert_eq!((s.cols, s.rows), (100, 20));
    assert_eq!((s.px_width, s.px_height), (800, 400));
    let tiny = grid_size(0.0, -5.0, M);
    assert_eq!((tiny.cols, tiny.rows), (1, 1));
    let nan = grid_size(f32::NAN, 100.0, M);
    assert_eq!(nan.cols, 1);
}

#[test]
fn cell_at_maps_and_clamps() {
    let s = size(80, 24);
    assert_eq!(cell_at(0.0, 0.0, M, s), (0, 0));
    assert_eq!(cell_at(15.9, 39.9, M, s), (1, 1));
    assert_eq!(cell_at(16.0, 40.0, M, s), (2, 2));
    assert_eq!(cell_at(-10.0, -10.0, M, s), (0, 0));
    assert_eq!(cell_at(10_000.0, 10_000.0, M, s), (23, 79));
}

#[test]
fn viewport_line_conversion() {
    assert_eq!(viewport_to_line(0, 0), 0);
    assert_eq!(viewport_to_line(0, 5), -5);
    assert_eq!(line_to_viewport(-5, 5, 24), Some(0));
    assert_eq!(line_to_viewport(-6, 5, 24), None);
    assert_eq!(line_to_viewport(19, 5, 24), None);
    assert_eq!(line_to_viewport(18, 5, 24), Some(23));
}

#[test]
fn scroll_accumulates_fractions() {
    let mut a = ScrollAccumulator::default();
    assert_eq!(a.lines(0.4), 0);
    assert_eq!(a.lines(0.4), 0);
    assert_eq!(a.lines(0.4), 1);
    assert_eq!(a.lines(-2.5), -2);
    assert_eq!(a.lines(f32::NAN), 0);
}

#[test]
fn wheel_on_alt_screen_sends_arrows() {
    assert_eq!(
        wheel_action(3, TermMode::empty()),
        WheelAction::Scrollback(3)
    );
    let alt = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
    assert_eq!(
        wheel_action(2, alt),
        WheelAction::Send(b"\x1b[A\x1b[A".to_vec())
    );
    assert_eq!(
        wheel_action(-1, alt | TermMode::APP_CURSOR),
        WheelAction::Send(b"\x1bOB".to_vec())
    );
    assert_eq!(wheel_action(1, TermMode::ALT_SCREEN), WheelAction::Nothing);
    assert_eq!(wheel_action(0, TermMode::empty()), WheelAction::Nothing);
}

#[test]
fn zoom_clamps() {
    assert_eq!(zoom(13.0, 1), 14.0);
    assert_eq!(zoom(13.0, -100), MIN_FONT_SIZE);
    assert_eq!(zoom(13.0, 100), MAX_FONT_SIZE);
}

#[test]
fn selection_kinds_and_ranges() {
    assert_eq!(SelectionKind::from_clicks(1), SelectionKind::Simple);
    assert_eq!(SelectionKind::from_clicks(2), SelectionKind::Word);
    assert_eq!(SelectionKind::from_clicks(5), SelectionKind::Line);

    let mut m = TerminalModel::new(size(30, 4), 10);
    m.feed(b"echo /usr/local/bin \"quoted\"\r\nsecond line");

    // A click without a drag selects nothing.
    let click = Selection::new(SelectionKind::Simple, (0, 3));
    assert!(click.is_empty());
    assert_eq!(m.selection_range(&click), None);

    // Backwards drag is normalised.
    let mut drag = Selection::new(SelectionKind::Simple, (1, 2));
    drag.extend((0, 5));
    let r = m.selection_range(&drag).unwrap();
    assert_eq!((r.start, r.end), ((0, 5), (1, 2)));
    assert!(r.contains(0, 29) && r.contains(1, 0) && !r.contains(1, 3));
    assert_eq!(
        m.selected_text(&drag).unwrap(),
        "/usr/local/bin \"quoted\"\nsec"
    );

    // Double click: a path is one word; quotes are not part of words.
    let word = Selection::new(SelectionKind::Word, (0, 9));
    assert_eq!(m.selected_text(&word).unwrap(), "/usr/local/bin");
    let quoted = Selection::new(SelectionKind::Word, (0, 22));
    assert_eq!(m.selected_text(&quoted).unwrap(), "quoted");
    // Word drag extends to whole words at both ends.
    let mut wd = Selection::new(SelectionKind::Word, (1, 8));
    wd.extend((0, 1));
    assert_eq!(
        m.selected_text(&wd).unwrap(),
        "echo /usr/local/bin \"quoted\"\nsecond line"
    );

    // Triple click: whole line.
    let line = Selection::new(SelectionKind::Line, (1, 3));
    let r = m.selection_range(&line).unwrap();
    assert_eq!((r.start, r.end), ((1, 0), (1, 29)));
    assert_eq!(m.selected_text(&line).unwrap(), "second line");
}

#[test]
fn word_at_wide_chars() {
    let mut m = TerminalModel::new(size(20, 2), 10);
    m.feed("ab 日本語 c".as_bytes());
    // Clicking the spacer half of 本 selects the whole run of wide chars.
    assert_eq!(m.word_at((0, 6)), (3, 8));
}

#[test]
fn selection_shifts_with_output() {
    let mut s = Selection::new(SelectionKind::Simple, (3, 0));
    s.extend((4, 2));
    s.shift_up(2);
    assert_eq!((s.anchor, s.head), ((1, 0), (2, 2)));
}

#[test]
fn layout_batches_styles_and_wide_chars() {
    let mut m = TerminalModel::new(size(20, 2), 10);
    m.feed("ab\x1b[31mcd\x1b[0m 日x\x1b[44m  \x1b[0m".as_bytes());
    let rows = m.rows();
    let l = layout_row(&rows[0], 0, None, &[], None, &[]);
    let texts: Vec<(&str, u16, u16, bool)> = l
        .text
        .iter()
        .map(|r| (r.text.as_str(), r.col, r.cells, r.grid))
        .collect();
    assert_eq!(
        texts,
        vec![
            ("ab", 0, 2, true),
            ("cd", 2, 2, true),
            ("日", 5, 2, false),
            ("x", 7, 1, true),
        ]
    );
    assert_eq!(l.text[0].fg, TermColor::DefaultFg);
    assert_eq!(l.text[1].fg, TermColor::Palette(1));
    // Blue background on cells 8..10 only.
    assert_eq!(l.bg.len(), 1);
    assert_eq!((l.bg[0].col, l.bg[0].cells), (8, 2));
    assert_eq!(l.bg[0].color, TermColor::Palette(4));
}

#[test]
fn layout_inverse_and_truecolor() {
    let mut m = TerminalModel::new(size(10, 1), 0);
    m.feed(b"\x1b[7mA\x1b[0m\x1b[38;2;1;2;3mB");
    let l = layout_row(&m.rows()[0], 0, None, &[], None, &[]);
    assert_eq!(l.text[0].fg, TermColor::DefaultBg);
    assert_eq!(l.bg[0].color, TermColor::DefaultFg);
    assert!(matches!(l.text[1].fg, TermColor::Rgb(_)));
}

#[test]
fn layout_highlights_selection_and_matches() {
    let mut m = TerminalModel::new(size(20, 2), 10);
    m.feed(b"foo bar foo");
    let rows = m.rows();
    let matches = m.search("foo", true);
    assert_eq!(matches.len(), 2);
    let sel = SelRange {
        start: (0, 4),
        end: (0, 6),
    };
    let l = layout_row(&rows[0], 0, Some(&sel), &matches, Some(1), &[]);
    let h: Vec<(u16, u16, HighlightKind)> = l
        .highlights
        .iter()
        .map(|h| (h.col, h.cells, h.kind))
        .collect();
    assert_eq!(
        h,
        vec![
            (0, 3, HighlightKind::Match),
            (4, 3, HighlightKind::Selection),
            (8, 3, HighlightKind::ActiveMatch),
        ]
    );
    // Another line's matches do not leak into this row.
    let other = vec![Match {
        line: 1,
        cols: 0..3,
    }];
    assert!(
        layout_row(&rows[0], 0, None, &other, None, &[])
            .highlights
            .is_empty()
    );
}

#[tokio::test]
async fn drain_coalesces_queued_chunks() {
    let (tx, mut rx) = mpsc::channel(16);
    for s in ["b", "c", "d"] {
        tx.send(SessionEvent::Data(Bytes::from(s))).await.unwrap();
    }
    let b = drain_batch(SessionEvent::Data(Bytes::from("a")), &mut rx, 1024);
    assert_eq!(b.data, b"abcd");
    assert_eq!(b.closed, None);
    // Nothing left over.
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn drain_respects_budget_without_splitting() {
    let (tx, mut rx) = mpsc::channel(16);
    for s in ["bbb", "ccc"] {
        tx.send(SessionEvent::Data(Bytes::from(s))).await.unwrap();
    }
    let b = drain_batch(SessionEvent::Data(Bytes::from("aaa")), &mut rx, 5);
    assert_eq!(b.data, b"aaabbb");
    let next = rx.recv().await.unwrap();
    assert_eq!(drain_batch(next, &mut rx, 5).data, b"ccc");
}

#[tokio::test]
async fn drain_stops_at_close_and_keeps_data() {
    let (tx, mut rx) = mpsc::channel(16);
    tx.send(SessionEvent::Data(Bytes::from("bye")))
        .await
        .unwrap();
    tx.send(SessionEvent::Closed {
        reason: CloseReason::Exited(Some(0)),
    })
    .await
    .unwrap();
    tx.send(SessionEvent::Data(Bytes::from("late")))
        .await
        .unwrap();
    let b = drain_batch(SessionEvent::Data(Bytes::from("x")), &mut rx, 1024);
    assert_eq!(b.data, b"xbye");
    assert_eq!(b.closed, Some(CloseReason::Exited(Some(0))));
}

#[tokio::test]
async fn drain_reports_dropped_sender() {
    let (tx, mut rx) = mpsc::channel(16);
    tx.send(SessionEvent::Data(Bytes::from("b"))).await.unwrap();
    drop(tx);
    let b = drain_batch(SessionEvent::Data(Bytes::from("a")), &mut rx, 1024);
    assert_eq!(b.data, b"ab");
    assert!(b.closed.is_some());
}

#[test]
fn close_reason_texts() {
    assert_eq!(
        close_reason_text(&CloseReason::Exited(Some(0))),
        "Process exited"
    );
    assert_eq!(
        close_reason_text(&CloseReason::Exited(Some(2))),
        "Process exited with code 2"
    );
    assert_eq!(close_reason_text(&CloseReason::Error("x".into())), "x");
}

fn mods(ctrl: bool, alt: bool, shift: bool, cmd: bool) -> Modifiers {
    Modifiers {
        ctrl,
        alt,
        shift,
        cmd,
    }
}

fn ks(key: &str, ch: Option<&str>, m: Modifiers, meta: bool) -> Option<Vec<u8>> {
    encode_keystroke(key, ch, m, TermMode::empty(), meta)
}

#[test]
fn keystrokes_encode() {
    let none = Modifiers::default();
    assert_eq!(ks("a", Some("a"), none, true), Some(b"a".to_vec()));
    assert_eq!(
        ks("a", Some("A"), mods(false, false, true, false), true),
        Some(b"A".to_vec())
    );
    assert_eq!(ks("space", Some(" "), none, true), Some(b" ".to_vec()));
    assert_eq!(ks("enter", None, none, true), Some(b"\r".to_vec()));
    assert_eq!(ks("up", None, none, true), Some(b"\x1b[A".to_vec()));
    assert_eq!(ks("f5", None, none, true), Some(b"\x1b[15~".to_vec()));
    // Ctrl keys reach the terminal.
    let ctrl = mods(true, false, false, false);
    assert_eq!(ks("c", None, ctrl, true), Some(vec![3]));
    assert_eq!(ks("d", Some("d"), ctrl, true), Some(vec![4]));
    assert_eq!(ks("space", None, ctrl, true), Some(vec![0]));
    // Option as Meta: base key with ESC prefix, not the composed char.
    let alt = mods(false, true, false, false);
    assert_eq!(ks("b", Some("∫"), alt, true), Some(b"\x1bb".to_vec()));
    assert_eq!(
        ks("b", Some("∫"), mods(false, true, true, false), true),
        Some(b"\x1bB".to_vec())
    );
    // Option as Meta off: the composed char is typed.
    assert_eq!(
        ks("b", Some("∫"), alt, false),
        Some("∫".as_bytes().to_vec())
    );
    // ⌘ and bare modifiers propagate.
    assert_eq!(
        ks("c", Some("c"), mods(false, false, false, true), true),
        None
    );
    assert_eq!(ks("shift", None, none, true), None);
    assert_eq!(ks("f13", None, none, true), None);
    // Non-ASCII text (e.g. dead keys composed by the OS) goes through.
    assert_eq!(
        ks("e", Some("é"), none, true),
        Some("é".as_bytes().to_vec())
    );
}

#[test]
fn paste_line_counts() {
    assert_eq!(paste_line_count("ls"), 1);
    assert_eq!(paste_line_count("ls\n"), 1);
    assert_eq!(paste_line_count("a\nb\nc"), 3);
    assert_eq!(paste_line_count("a\r\nb\r\n"), 2);
}

#[test]
fn search_state_cycles_from_newest() {
    let mut s = SearchState::default();
    s.older();
    assert_eq!(s.active, None);
    assert_eq!(s.counter(), "0/0");
    s.set_matches(vec![
        Match {
            line: -5,
            cols: 0..1,
        },
        Match {
            line: 2,
            cols: 0..1,
        },
    ]);
    assert_eq!(s.active, Some(1));
    assert_eq!(s.counter(), "2/2");
    s.older();
    assert_eq!(s.active_match().unwrap().line, -5);
    s.older();
    assert_eq!(s.active, Some(1));
    s.newer();
    assert_eq!(s.active, Some(0));
    s.shift_up(3);
    assert_eq!(s.matches[0].line, -8);
}

#[test]
fn scroll_to_line_and_url_at() {
    let mut m = TerminalModel::new(size(40, 3), 100);
    for i in 0..20 {
        m.feed(format!("line {i}\r\n").as_bytes());
    }
    m.feed(b"see https://example.com/x. ok");
    assert_eq!(m.display_offset(), 0);
    m.scroll_to_line(-10);
    let off = m.display_offset();
    assert!(off > 0);
    assert!(line_to_viewport(-10, off, 3).is_some());
    // Already visible: no-op.
    m.scroll_to_line(-10);
    assert_eq!(m.display_offset(), off);
    m.scroll_to_bottom();
    assert_eq!(m.display_offset(), 0);

    assert_eq!(m.url_at(2, 8).as_deref(), Some("https://example.com/x"));
    assert_eq!(m.url_at(2, 25), None);
    assert_eq!(m.url_at(2, 1), None);
    assert_eq!(m.url_at(99, 0), None);
}

#[test]
fn paste_bytes_use_cr() {
    assert_eq!(paste_bytes("a\nb\r\nc", TermMode::empty()), b"a\rb\rc");
    assert_eq!(
        paste_bytes("a\nb", TermMode::BRACKETED_PASTE),
        b"\x1b[200~a\rb\x1b[201~"
    );
}

#[test]
fn scrolled_total_counts_lines_below_and_at_the_cap() {
    let mut m = TerminalModel::new(size(20, 3), 10);
    m.feed(b"a\r\nb\r\nc\r\nd\r\n"); // 4 newlines on a 3-row screen: 2 scroll out
    assert_eq!(m.scrolled_total(), 2);
    for i in 0..50 {
        m.feed(format!("x{i}\r\n").as_bytes());
    }
    assert_eq!(m.scrolled_total(), 52);
    // The cap still holds after counting.
    assert_eq!(m.history_size(), 10);
}

#[test]
fn selection_follows_text_when_scrollback_is_full() {
    let mut m = TerminalModel::new(size(20, 3), 10);
    for i in 0..30 {
        m.feed(format!("line {i}\r\n").as_bytes());
    }
    assert_eq!(m.history_size(), 10, "scrollback is at its cap");
    let hit = m.search("line 25", true);
    assert_eq!(hit.len(), 1);
    let line = hit[0].line;
    let mut sel = Selection::new(SelectionKind::Simple, (line, 0));
    sel.extend((line, 6));
    assert_eq!(m.selected_text(&sel).unwrap(), "line 25");

    let before = m.scrolled_total();
    // One feed with several lines, split across feed chunks too.
    let more: String = (30..33).map(|i| format!("line {i}\r\n")).collect();
    m.feed(more.as_bytes());
    m.feed(&vec![b'\n'; 5000]);
    let moved = (m.scrolled_total() - before) as i32;
    sel.shift_up(moved);
    assert_eq!(m.selected_text(&sel).unwrap_or_default(), "");
    // Lines that left scrollback select nothing; a line still in it keeps
    // its text.
    let mut m = TerminalModel::new(size(20, 3), 10);
    for i in 0..30 {
        m.feed(format!("line {i}\r\n").as_bytes());
    }
    let line = m.search("line 25", true)[0].line;
    let mut sel = Selection::new(SelectionKind::Simple, (line, 0));
    sel.extend((line, 6));
    let mut search = SearchState::default();
    search.set_matches(m.search("line 25", true));
    let before = m.scrolled_total();
    m.feed(b"line 30\r\nline 31\r\nline 32\r\n");
    let moved = (m.scrolled_total() - before) as i32;
    assert_eq!(moved, 3);
    sel.shift_up(moved);
    search.shift_up(moved);
    assert_eq!(m.selected_text(&sel).unwrap(), "line 25");
    assert_eq!(
        search.active_match().unwrap().line,
        m.search("line 25", true)[0].line
    );
}

#[test]
fn alt_screen_output_is_not_counted() {
    let mut m = TerminalModel::new(size(20, 3), 10);
    m.feed(b"\x1b[?1049h");
    m.feed(b"a\r\nb\r\nc\r\nd\r\ne\r\n");
    assert_eq!(m.scrolled_total(), 0);
    m.feed(b"\x1b[?1049l");
    assert_eq!(m.history_size(), 0);
}

#[test]
fn drag_autoscroll_speed() {
    use opnterm_term::grid::autoscroll_lines;
    // Grid from y=10 to y=330, 16 px lines.
    assert_eq!(autoscroll_lines(100.0, 10.0, 330.0, 16.0), 0);
    assert_eq!(autoscroll_lines(9.0, 10.0, 330.0, 16.0), 1);
    assert_eq!(autoscroll_lines(-30.0, 10.0, 330.0, 16.0), 3);
    assert_eq!(autoscroll_lines(331.0, 10.0, 330.0, 16.0), -1);
    assert_eq!(autoscroll_lines(400.0, 10.0, 330.0, 16.0), -5);
    // Capped, and safe with a bad cell height.
    assert_eq!(autoscroll_lines(-5000.0, 10.0, 330.0, 16.0), 10);
    assert_eq!(autoscroll_lines(-5.0, 10.0, 330.0, 0.0), 1);
}
