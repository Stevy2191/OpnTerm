// SPDX-License-Identifier: GPL-3.0-or-later
//! Text still being composed in a text field (accents, Chinese, Japanese).

use opnterm_state::LineEdit;

#[test]
fn composed_text_is_replaced_until_it_is_done() {
    let mut e = LineEdit::new("caf");
    e.compose("\u{b4}");
    assert_eq!((e.text(), e.composing()), ("caf\u{b4}", Some((3, 4))));
    e.finish_composing("\u{e9}");
    assert_eq!(
        (e.text(), e.composing(), e.cursor()),
        ("caf\u{e9}", None, 4)
    );
}

#[test]
fn composing_goes_where_the_cursor_is_and_over_a_selection() {
    let mut e = LineEdit::new("abcd");
    e.move_to(1, false);
    e.move_to(3, true);
    e.compose("ni");
    assert_eq!(e.text(), "anid");
    e.compose("nih");
    assert_eq!(e.text(), "anihd");
    e.finish_composing("\u{4f60}");
    assert_eq!(e.text(), "a\u{4f60}d");
}

#[test]
fn composing_given_up_leaves_the_text_as_it_was() {
    let mut e = LineEdit::new("ab");
    e.compose("x");
    e.compose("");
    assert_eq!((e.text(), e.composing()), ("ab", None));
    // Kept as typed, when the field is left halfway.
    e.compose("x");
    e.keep_composed();
    assert_eq!((e.text(), e.composing()), ("abx", None));
}

#[test]
fn setting_the_text_ends_composing() {
    let mut e = LineEdit::new("ab");
    e.compose("x");
    e.set("new");
    e.finish_composing("y");
    assert_eq!(e.text(), "newy");
}

#[test]
fn positions_are_told_in_utf16_and_back() {
    // An emoji counts as two there.
    let e = LineEdit::new("a\u{1f600}b");
    assert_eq!(e.utf16_of(1, 2), 1..3);
    assert_eq!(e.chars_of(&(1..3)), (1, 2));
    assert_eq!(e.chars_of(&(3..99)), (2, 3));
}
