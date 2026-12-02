// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_state::LineEdit;

fn at(text: &str, cursor: usize) -> LineEdit {
    let mut e = LineEdit::new(text);
    e.move_to(cursor, false);
    e
}

#[test]
fn select_all_then_type_replaces() {
    let mut e = LineEdit::new("10.1.20.30");
    e.select_all();
    assert_eq!(e.selected_text(), "10.1.20.30");
    e.insert("10.1.20.31");
    assert_eq!(e.text(), "10.1.20.31");
    assert_eq!(e.selection(), None);
}

#[test]
fn shift_arrows_select_and_backspace_deletes_selection() {
    let mut e = at("core-sw-01", 4);
    e.move_right(true, false);
    e.move_right(true, false);
    e.move_right(true, false);
    assert_eq!(e.selected_text(), "-sw");
    e.backspace();
    assert_eq!(e.text(), "core-01");
    assert_eq!(e.cursor(), 4);
    // Selecting leftwards works too, and Delete removes it.
    let mut e = at("abcdef", 4);
    e.move_left(true, false);
    e.move_left(true, false);
    assert_eq!(e.selection(), Some((2, 4)));
    e.delete();
    assert_eq!(e.text(), "abef");
}

#[test]
fn arrows_collapse_a_selection() {
    let mut e = at("abcdef", 1);
    e.move_to(4, true);
    e.move_left(false, false);
    assert_eq!((e.cursor(), e.selection()), (1, None));
    e.move_to(4, true);
    e.move_right(false, false);
    assert_eq!((e.cursor(), e.selection()), (4, None));
}

#[test]
fn word_moves_and_deletes() {
    let mut e = at("ssh admin@core-sw-01", 20);
    e.move_left(false, true);
    assert_eq!(e.cursor(), 18); // before "01"
    e.move_left(false, true);
    assert_eq!(e.cursor(), 15); // before "sw"
    e.move_right(false, true);
    assert_eq!(e.cursor(), 17); // after "sw"
    let mut e = at("10.1.20.30", 10);
    e.delete_word_back();
    assert_eq!(e.text(), "10.1.20.");
    e.delete_word_back();
    assert_eq!(e.text(), "10.1.");
    let mut e = at("hello world", 8);
    e.delete_to_start();
    assert_eq!((e.text(), e.cursor()), ("rld", 0));
}

#[test]
fn double_click_selects_a_word() {
    let mut e = LineEdit::new("Media Server 2");
    e.select_word_at(8);
    assert_eq!(e.selected_text(), "Server");
    e.select_word_at(5);
    assert_eq!(e.selected_text(), " ");
    // Just past the end picks the last word.
    e.select_word_at(14);
    assert_eq!(e.selected_text(), "2");
    let mut empty = LineEdit::new("");
    empty.select_word_at(0);
    assert_eq!(empty.selection(), None);
}

#[test]
fn shift_click_extends_from_the_cursor() {
    let mut e = at("abcdefgh", 2);
    e.move_to(6, true);
    assert_eq!(e.selected_text(), "cdef");
    // A second shift-click keeps the same anchor.
    e.move_to(1, true);
    assert_eq!(e.selected_text(), "b");
    // A plain click clears it.
    e.move_to(3, false);
    assert_eq!(e.selection(), None);
    assert_eq!(e.cursor(), 3);
}

#[test]
fn byte_offsets_map_to_chars() {
    // Masked fields show one bullet (3 bytes) per char.
    let shown = "\u{2022}".repeat(4);
    assert_eq!(LineEdit::char_index(&shown, 6), 2);
    assert_eq!(LineEdit::char_index("héllo", 3), 2);
    assert_eq!(LineEdit::char_index("abc", 99), 3);
    let mut e = LineEdit::new("héllo");
    e.move_to(1, false);
    e.move_to(3, true);
    assert_eq!(e.selection_bytes(), Some((1, 4)));
    assert_eq!(e.selected_text(), "él");
}

#[test]
fn multiline_home_end_stay_on_the_line() {
    let mut e = LineEdit::multiline("line one\nline two");
    e.move_to(13, false);
    e.move_home(true);
    assert_eq!(e.selected_text(), "line");
    e.move_end(false);
    assert_eq!(e.cursor(), 17);
    e.move_to(3, false);
    e.move_end(false);
    assert_eq!(e.cursor(), 8);
    e.set("new");
    assert_eq!((e.cursor(), e.selection()), (3, None));
}

fn ml(text: &str, cursor: usize) -> LineEdit {
    let mut e = LineEdit::multiline(text);
    e.move_to(cursor, false);
    e
}

#[test]
fn up_and_down_keep_the_column() {
    // "abcdef\nxy\nlmnopq": cursor after "abcd" (column 4).
    let mut e = ml("abcdef\nxy\nlmnopq", 4);
    e.move_down(false);
    // "xy" is shorter: end of that line.
    assert_eq!(e.cursor(), 9);
    e.move_down(false);
    // Back to column 4 on the third line ("lmno|pq").
    assert_eq!(e.cursor(), 14);
    e.move_up(false);
    e.move_up(false);
    assert_eq!(e.cursor(), 4);
}

#[test]
fn up_on_first_line_goes_to_start_down_on_last_to_end() {
    let mut e = ml("abc\ndef", 2);
    e.move_up(false);
    assert_eq!(e.cursor(), 0);
    let mut e = ml("abc\ndef", 5);
    e.move_down(false);
    assert_eq!(e.cursor(), 7);
}

#[test]
fn down_onto_empty_last_line() {
    // After Enter the last line is empty.
    let mut e = ml("curl x\n", 3);
    e.move_down(false);
    assert_eq!(e.cursor(), 7);
}

#[test]
fn shift_up_down_extends_the_selection() {
    let mut e = ml("abc\ndef", 1);
    e.move_down(true);
    assert_eq!(e.selection(), Some((1, 5)));
    e.move_up(true);
    assert_eq!(e.selection(), None);
    assert_eq!(e.cursor(), 1);
}
