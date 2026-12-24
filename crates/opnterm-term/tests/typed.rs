// SPDX-License-Identifier: GPL-3.0-or-later
//! What a key press on a Mac really typed (#146): the text its event
//! carries, where that is not what the key number says.

use opnterm_term::{Typed, typed};

#[test]
fn an_ordinary_key_is_taken_as_it_is() {
    assert_eq!(typed(Some("e"), Some("e")), Typed::Key);
    assert_eq!(typed(Some("E"), Some("E")), Typed::Key);
    // Not a Mac, or no text to be had.
    assert_eq!(typed(Some("e"), None), Typed::Key);
}

#[test]
fn text_sent_by_a_program_is_not_the_a_key() {
    // Key number 0 is the A key; the text is what counts.
    assert_eq!(typed(Some("a"), Some("e")), Typed::Text("e".into()));
    assert_eq!(
        typed(Some("a"), Some("echo first")),
        Typed::Text("echo first".into())
    );
    assert_eq!(
        typed(Some("a"), Some("\u{1f600}")),
        Typed::Text("\u{1f600}".into())
    );
}

#[test]
fn a_line_break_or_tab_sent_as_text_is_that_key() {
    for enter in ["\r", "\n", "\r\n"] {
        assert_eq!(typed(Some("a"), Some(enter)), Typed::Named("enter"));
    }
    assert_eq!(typed(Some("a"), Some("\t")), Typed::Named("tab"));
}

#[test]
fn a_dead_key_types_nothing_yet() {
    // The accent waits for its letter.
    assert_eq!(typed(Some("\u{b4}"), Some("")), Typed::Composing);
}

#[test]
fn arrows_function_keys_and_shortcuts_stay_keys() {
    assert_eq!(typed(None, Some("\u{f700}")), Typed::Key);
    assert_eq!(typed(None, Some("\u{3}")), Typed::Key);
    assert_eq!(typed(Some("a"), Some("\u{f704}")), Typed::Key);
    assert_eq!(typed(Some("a"), Some("\u{1b}")), Typed::Key);
}
