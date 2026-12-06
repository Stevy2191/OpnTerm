// SPDX-License-Identifier: GPL-3.0-or-later
//! What a terminal is fed before a new session's output after a
//! reconnect (#62): the old session's modes undone, so a connection lost
//! inside `vim` or `htop` comes back to a normal shell, and a dim line in
//! the scrollback where the old session ended and the new one began.

/// Undoes the modes a full-screen program may have left on: no scroll
/// region (inside a cursor save and restore, as removing it moves the
/// cursor home), back to the main screen, mouse reporting, bracketed paste
/// and application cursor and keypad keys off, the cursor shown and
/// colours reset. The scrollback is left alone.
pub const RESET_MODES: &[u8] = b"\x1b7\x1b[r\x1b8\x1b[?1049l\
\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\
\x1b[?2004l\x1b[?1l\x1b>\x1b[?7h\x1b[?25h\x1b[0m";

/// `──── Connection lost 18:20:31 · Reconnected 18:22:39 ────`, filled
/// with rules to `cols`; never wider than `cols`, so it never wraps
/// (shorter rules first, then the text cut).
pub fn separator(why: &str, ended_at: &str, now: &str, cols: u16) -> String {
    rule(&format!("{why} {ended_at} \u{b7} Reconnected {now}"), cols)
}

/// `text` centred in a line of rules `cols` wide; never wider, so it never
/// wraps (the text is cut instead).
pub fn rule(text: &str, cols: u16) -> String {
    let cols = usize::from(cols.max(1));
    let middle = format!(" {text} ");
    let len = middle.chars().count();
    if len + 2 > cols {
        let cut: String = middle.trim().chars().take(cols.saturating_sub(1)).collect();
        return if cut.chars().count() < middle.trim().chars().count() {
            format!("{cut}\u{2026}")
        } else {
            cut
        };
    }
    let room = cols - len;
    let left = room / 2;
    format!(
        "{}{middle}{}",
        "\u{2500}".repeat(left),
        "\u{2500}".repeat(room - left)
    )
}

/// The bytes to feed before the new session: the modes reset, a fresh
/// line, and `separator` (dim) on a line of its own when given.
pub fn reconnect_bytes(separator: Option<&str>) -> Vec<u8> {
    let mut out = RESET_MODES.to_vec();
    out.extend_from_slice(b"\r\n");
    if let Some(s) = separator {
        out.extend_from_slice(b"\x1b[2m");
        out.extend_from_slice(s.as_bytes());
        out.extend_from_slice(b"\x1b[0m\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_separator_fills_the_width() {
        let s = separator("Connection lost", "18:20:31", "18:22:39", 80);
        assert_eq!(s.chars().count(), 80);
        assert!(s.contains(" Connection lost 18:20:31 \u{b7} Reconnected 18:22:39 "));
        assert!(s.starts_with("\u{2500}\u{2500}\u{2500}\u{2500}"));
        assert!(s.ends_with("\u{2500}\u{2500}\u{2500}\u{2500}"));
        // Narrower than the text: cut, never wrapped.
        let s = separator("Connection lost", "18:20:31", "18:22:39", 20);
        assert_eq!(s.chars().count(), 20);
        assert!(s.starts_with("Connection lost") && s.ends_with('\u{2026}'));
    }

    #[test]
    fn modes_are_reset_before_the_line() {
        let b = reconnect_bytes(Some("-- x --"));
        assert!(b.starts_with(RESET_MODES));
        let rest = &b[RESET_MODES.len()..];
        assert_eq!(rest, b"\r\n\x1b[2m-- x --\x1b[0m\r\n");
        assert_eq!(&reconnect_bytes(None)[RESET_MODES.len()..], b"\r\n");
    }
}
