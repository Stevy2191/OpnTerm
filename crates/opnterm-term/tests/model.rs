// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::session::TermSize;
use opnterm_term::{Rgb, TerminalModel};

fn size(cols: u16, rows: u16) -> TermSize {
    TermSize {
        cols,
        rows,
        px_width: 0,
        px_height: 0,
    }
}

#[test]
fn feed_plain_text() {
    let mut m = TerminalModel::new(size(20, 5), 100);
    m.feed(b"hello\r\n");
    assert_eq!(m.rows()[0].text(), "hello");
    assert_eq!(m.cursor(), (1, 0));
}

#[test]
fn sgr_colors() {
    let mut m = TerminalModel::new(size(20, 5), 100);
    m.feed(b"\x1b[31mX\x1b[0m\x1b[38;2;1;2;3mY");
    let row = &m.rows()[0];
    assert_eq!(
        row.cells[0].fg,
        Rgb {
            r: 0xcd,
            g: 0,
            b: 0
        }
    );
    assert_eq!(row.cells[0].fg_index, Some(1));
    assert_eq!(row.cells[1].fg, Rgb { r: 1, g: 2, b: 3 });
    assert_eq!(row.cells[1].fg_index, None);
}

#[test]
fn wide_and_combining() {
    let mut m = TerminalModel::new(size(20, 5), 100);
    m.feed("日本e\u{301}".as_bytes());
    let c = &m.rows()[0].cells;
    assert!(c[1].spacer && c[3].spacer && !c[0].spacer && !c[4].spacer);
    assert_eq!(m.rows()[0].text(), "日本e\u{301}");
    assert!(c[0].wide);
    assert!(c[2].wide);
    assert!(!c[4].wide);
    assert_eq!(c[4].ch, 'e');
    assert_eq!(c[4].zerowidth, vec!['\u{301}']);
}

#[test]
fn osc7_sets_cwd() {
    let mut m = TerminalModel::new(size(20, 5), 100);
    m.feed(b"\x1b]7;file://host/Users/a%20b/dir\x07");
    assert_eq!(m.cwd().unwrap(), std::path::Path::new("/Users/a b/dir"));
    // ST terminator, split across feeds
    m.feed(b"\x1b]7;file://h/tm");
    m.feed(b"p/x\x1b");
    m.feed(b"\\");
    assert_eq!(m.cwd().unwrap(), std::path::Path::new("/tmp/x"));
}

#[test]
fn title_is_captured() {
    let mut m = TerminalModel::new(size(20, 5), 100);
    m.feed(b"\x1b]0;my title\x07");
    assert_eq!(m.title().as_deref(), Some("my title"));
}

#[test]
fn scrollback_limit_respected() {
    let mut m = TerminalModel::new(size(20, 5), 20);
    for i in 0..50 {
        m.feed(format!("line{i}\r\n").as_bytes());
    }
    assert_eq!(m.history_size(), 20);
    m.scroll(3);
    assert_ne!(m.rows()[0].text(), "");
}

/// What a program in plain line mode (an installer prompt, `read`) echoes
/// for each Backspace: back, space, back.
fn erase(m: &mut TerminalModel, n: usize) {
    for _ in 0..n {
        m.feed(b"\x08 \x08");
    }
}

fn line_text(m: &TerminalModel, row: usize) -> String {
    m.rows()[row].text()
}

#[test]
fn backspace_erases_back_across_a_wrapped_line() {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 10,
            rows: 4,
            px_width: 0,
            px_height: 0,
        },
        100,
    );
    // "Name: " then typed text that wraps onto the next line.
    m.feed(b"Name: abcdefgh");
    assert_eq!(line_text(&m, 0), "Name: abcd");
    assert_eq!(line_text(&m, 1), "efgh");
    // Erase all 8 typed characters.
    erase(&mut m, 8);
    assert_eq!(line_text(&m, 0), "Name:");
    assert_eq!(line_text(&m, 1), "");
    assert_eq!(m.cursor(), (0, 6));
    // Typing again continues from the prompt.
    m.feed(b"xy");
    assert_eq!(line_text(&m, 0), "Name: xy");
}

#[test]
fn backspace_after_the_last_column_stays_on_it() {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 10,
            rows: 3,
            px_width: 0,
            px_height: 0,
        },
        100,
    );
    m.feed(b"0123456789");
    // A wrap is pending after the last column: one erase removes the '9'.
    erase(&mut m, 1);
    assert_eq!(line_text(&m, 0), "012345678");
    erase(&mut m, 2);
    assert_eq!(line_text(&m, 0), "0123456");
    assert_eq!(m.cursor(), (0, 7));
}

#[test]
fn backspace_at_column_zero_without_a_wrap_stays_put() {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 10,
            rows: 3,
            px_width: 0,
            px_height: 0,
        },
        100,
    );
    // A hard newline, not a wrap: Backspace must not climb back up.
    m.feed(b"first\r\nx\x08\x08");
    assert_eq!(m.cursor(), (1, 0));
}

#[test]
fn a_reconnect_undoes_a_full_screen_programs_modes() {
    use opnterm_term::TermMode;
    let mut m = TerminalModel::new(size(60, 6), 100);
    m.feed(b"$ htop\r\n");
    // htop: alternate screen, mouse, app cursor, bracketed paste, hidden cursor.
    m.feed(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?1h\x1b[?2004h\x1b[?25l\x1b[2;4r");
    let on = m.mode();
    assert!(on.contains(TermMode::ALT_SCREEN) && on.contains(TermMode::APP_CURSOR));
    let line = opnterm_term::reconnect::separator("Connection lost", "18:20:31", "18:22:39", 60);
    m.feed(&opnterm_term::reconnect::reconnect_bytes(Some(&line)));
    let off = m.mode();
    for mode in [
        TermMode::ALT_SCREEN,
        TermMode::MOUSE_REPORT_CLICK,
        TermMode::SGR_MOUSE,
        TermMode::APP_CURSOR,
        TermMode::BRACKETED_PASTE,
    ] {
        assert!(!off.contains(mode), "{mode:?} still on");
    }
    assert!(off.contains(TermMode::SHOW_CURSOR));
    // The old output and the line are on the main screen.
    let text: Vec<String> = m.rows().iter().map(|r| r.text()).collect();
    assert_eq!(text[0], "$ htop");
    assert!(text[2].contains("Reconnected 18:22:39"), "{text:?}");
    assert_eq!(m.cursor(), (3, 0), "the new session starts below the line");
}

#[test]
fn the_cursor_logical_line_joins_wrapped_rows() {
    let mut m = TerminalModel::new(size(10, 5), 100);
    m.feed(b"old\r\n$ echo 1234567890");
    let l = m.cursor_logical_line();
    assert_eq!(l.whole, "$ echo 1234567890");
    assert_eq!(l.before, "$ echo 1234567890");
    // The cursor moved back two cells: the rest is after it.
    m.feed(b"\x08\x08");
    let l = m.cursor_logical_line();
    assert_eq!(l.before, "$ echo 12345678");
    assert_eq!(l.whole, "$ echo 1234567890");
    // A fresh prompt line.
    m.feed(b"\r\n$ ");
    let l = m.cursor_logical_line();
    assert_eq!((l.before.as_str(), l.whole.as_str()), ("$ ", "$"));
}
