// SPDX-License-Identifier: GPL-3.0-or-later
//! The short note a terminal shows after copying text ("Copied 42
//! characters"), so people know the copy worked.

/// Who put the text on the clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopySource {
    /// The user: copy on select, Cmd-C or the menu.
    Selection,
    /// The program in the terminal (OSC 52, e.g. a tmux selection).
    Program,
}

/// The note for `text`, or `None` when nothing was copied. Counts Unicode
/// characters (not bytes); adds the line count when there is more than one.
pub fn copied_note(text: &str, source: CopySource) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let chars = text.chars().count();
    let lines = text.lines().count();
    let chars_text = format!(
        "{} character{}",
        group(chars),
        if chars == 1 { "" } else { "s" }
    );
    let amount = if lines > 1 {
        format!("{} lines \u{b7} {chars_text}", group(lines))
    } else {
        chars_text
    };
    Some(match source {
        CopySource::Selection => format!("Copied {amount}"),
        CopySource::Program => format!("Copied by the program \u{b7} {amount}"),
    })
}

/// `1204` → `1,204`.
fn group(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
