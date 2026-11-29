// SPDX-License-Identifier: GPL-3.0-or-later
//! Paste helpers.

use crate::model::TermMode;

/// True when the text contains a newline other than one trailing newline
/// (i.e. pasting could execute more than one command).
pub fn paste_needs_warning(text: &str) -> bool {
    let t = text.strip_suffix('\n').unwrap_or(text);
    let t = t.strip_suffix('\r').unwrap_or(t);
    t.contains('\n') || t.contains('\r')
}

/// Bytes to send for a paste, wrapped in bracketed-paste markers when the
/// application enabled that mode. Every ESC byte is stripped so the
/// pasted text cannot break out of the bracket.
pub fn bracket_paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let clean = text.replace('\x1b', "");
        let mut out = Vec::with_capacity(clean.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(clean.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.as_bytes().to_vec()
    }
}

/// Number of lines a paste would enter (a single trailing newline does not
/// start a new line). Used for the "Paste N lines?" prompt.
pub fn paste_line_count(text: &str) -> usize {
    let t = text.strip_suffix('\n').unwrap_or(text);
    let t = t.strip_suffix('\r').unwrap_or(t);
    let t = t.replace("\r\n", "\n");
    t.split(['\n', '\r']).count()
}

/// Bytes to send for a paste: line breaks become `\r` (what Enter sends,
/// as other terminals do), then [`bracket_paste`] applies.
pub fn paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    bracket_paste(&text, mode)
}
