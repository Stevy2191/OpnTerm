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
/// application enabled that mode. Any embedded end marker is stripped so the
/// pasted text cannot break out of the bracket.
pub fn bracket_paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let clean = text.replace("\x1b[201~", "").replace("\x1b[200~", "");
        let mut out = Vec::with_capacity(clean.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(clean.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.as_bytes().to_vec()
    }
}
