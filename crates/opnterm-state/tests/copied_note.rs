// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_state::copied_note::{CopySource, copied_note};

#[test]
fn one_line_counts_characters() {
    assert_eq!(
        copied_note("show ip int brief", CopySource::Selection).as_deref(),
        Some("Copied 17 characters")
    );
    assert_eq!(
        copied_note("x", CopySource::Selection).as_deref(),
        Some("Copied 1 character")
    );
}

#[test]
fn several_lines_show_lines_and_characters() {
    assert_eq!(
        copied_note("a\nbc\ndef", CopySource::Selection).as_deref(),
        Some("Copied 3 lines \u{b7} 8 characters")
    );
    // A trailing newline does not count as another line.
    assert_eq!(
        copied_note("a\nb\n", CopySource::Selection).as_deref(),
        Some("Copied 2 lines \u{b7} 4 characters")
    );
}

#[test]
fn counts_characters_not_bytes_and_groups_thousands() {
    assert_eq!(
        copied_note("héllo→", CopySource::Selection).as_deref(),
        Some("Copied 6 characters")
    );
    let big = "a".repeat(1204);
    assert_eq!(
        copied_note(&big, CopySource::Selection).as_deref(),
        Some("Copied 1,204 characters")
    );
}

#[test]
fn program_copies_say_so() {
    assert_eq!(
        copied_note("abc", CopySource::Program).as_deref(),
        Some("Copied by the program \u{b7} 3 characters")
    );
}

#[test]
fn nothing_copied_no_note() {
    assert_eq!(copied_note("", CopySource::Selection), None);
}
