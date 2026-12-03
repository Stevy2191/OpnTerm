// SPDX-License-Identifier: GPL-3.0-or-later
//! The extra-keys row under a terminal on a phone, like the Android app's:
//! keys a soft keyboard does not have, and Ctrl and Alt for the next key
//! typed (or held, when tapped twice). This turns them into the bytes a
//! terminal sends, as xterm does.

/// A key of the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Esc,
    Tab,
    Left,
    Up,
    Down,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

/// What a button of the row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Key(Key),
    Ctrl,
    Alt,
    Text(&'static str),
}

/// The row, left to right, with its labels (the Android app's order).
pub const ROW: &[(&str, Button)] = &[
    ("Esc", Button::Key(Key::Esc)),
    ("Ctrl", Button::Ctrl),
    ("Alt", Button::Alt),
    ("Tab", Button::Key(Key::Tab)),
    ("\u{2190}", Button::Key(Key::Left)),
    ("\u{2191}", Button::Key(Key::Up)),
    ("\u{2193}", Button::Key(Key::Down)),
    ("\u{2192}", Button::Key(Key::Right)),
    ("|", Button::Text("|")),
    ("~", Button::Text("~")),
    ("/", Button::Text("/")),
    ("-", Button::Text("-")),
    (":", Button::Text(":")),
    ("Home", Button::Key(Key::Home)),
    ("End", Button::Key(Key::End)),
    ("PgUp", Button::Key(Key::PageUp)),
    ("PgDn", Button::Key(Key::PageDown)),
];

/// Ctrl and Alt from the row. Tapped once they apply to the next key;
/// tapped again while on, they stay on (`locked`) until tapped a third time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub locked: bool,
}

impl Mods {
    pub fn any(&self) -> bool {
        self.ctrl || self.alt
    }

    /// Ctrl tapped.
    pub fn tap_ctrl(self) -> Mods {
        self.tap(true)
    }

    /// Alt tapped.
    pub fn tap_alt(self) -> Mods {
        self.tap(false)
    }

    fn tap(self, ctrl: bool) -> Mods {
        let on = if ctrl { self.ctrl } else { self.alt };
        let (next, locked) = match (on, self.locked) {
            // Off: on, for one key unless the other one is held.
            (false, held) => (true, held),
            // On for one key: held.
            (true, false) => (true, true),
            // Held: off (the other one, if on, stays held).
            (true, true) => (false, true),
        };
        let mut m = Mods { locked, ..self };
        if ctrl {
            m.ctrl = next;
        } else {
            m.alt = next;
        }
        if !m.any() {
            m.locked = false;
        }
        m
    }

    /// After a key: one-key modifiers are used up.
    pub fn used(self) -> Mods {
        if self.locked { self } else { Mods::default() }
    }
}

/// xterm's modifier parameter: 1, plus 2 for Alt and 4 for Ctrl.
fn param(m: Mods) -> u8 {
    1 + if m.alt { 2 } else { 0 } + if m.ctrl { 4 } else { 0 }
}

/// The bytes for a key of the row. `app_cursor` is the terminal's
/// application cursor mode (full-screen programs turn it on).
pub fn key_bytes(key: Key, app_cursor: bool, m: Mods) -> Vec<u8> {
    let cursor = |c: char| -> Vec<u8> {
        if m.any() {
            format!("\x1b[1;{}{c}", param(m)).into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if m.any() {
            format!("\x1b[{n};{}~", param(m)).into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let alt = |b: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(b.len() + 1);
        if m.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(b);
        out
    };
    match key {
        Key::Esc => alt(b"\x1b"),
        Key::Tab if m.ctrl => b"\x1b[27;5;9~".to_vec(),
        Key::Tab => alt(b"\t"),
        Key::Up => cursor('A'),
        Key::Down => cursor('B'),
        Key::Right => cursor('C'),
        Key::Left => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
    }
}

/// Typed text with the row's modifiers: Ctrl turns a letter (and
/// `@ [ \ ] ^ _ ? space`) into its control character, Alt puts Esc before
/// it. Only a single character is changed; longer input (a paste, a word
/// from the keyboard's suggestions) goes as it is.
pub fn with_mods(data: &[u8], m: Mods) -> Vec<u8> {
    if !m.any() {
        return data.to_vec();
    }
    let s = match std::str::from_utf8(data) {
        Ok(s) if s.chars().count() == 1 => s,
        _ => return data.to_vec(),
    };
    let mut out = Vec::new();
    if m.alt {
        out.push(0x1b);
    }
    let c = s.chars().next().unwrap_or_default();
    match (m.ctrl, c) {
        (true, 'a'..='z' | 'A'..='Z') => out.push((c.to_ascii_uppercase() as u8) & 0x1f),
        (true, '@' | '[' | '\\' | ']' | '^' | '_') => out.push((c as u8) & 0x1f),
        (true, ' ' | '2') => out.push(0),
        (true, '?') => out.push(0x7f),
        _ => out.extend_from_slice(data),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        locked: false,
    };
    const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        locked: false,
    };

    #[test]
    fn keys_as_xterm_sends_them() {
        let none = Mods::default();
        assert_eq!(key_bytes(Key::Esc, false, none), b"\x1b");
        assert_eq!(key_bytes(Key::Tab, false, none), b"\t");
        assert_eq!(key_bytes(Key::Up, false, none), b"\x1b[A");
        assert_eq!(key_bytes(Key::Up, true, none), b"\x1bOA");
        assert_eq!(key_bytes(Key::Left, true, none), b"\x1bOD");
        assert_eq!(key_bytes(Key::Home, false, none), b"\x1b[H");
        assert_eq!(key_bytes(Key::End, true, none), b"\x1bOF");
        assert_eq!(key_bytes(Key::PageUp, false, none), b"\x1b[5~");
        // With modifiers: CSI 1;m.
        assert_eq!(key_bytes(Key::Right, true, CTRL), b"\x1b[1;5C");
        assert_eq!(key_bytes(Key::Down, false, ALT), b"\x1b[1;3B");
        assert_eq!(key_bytes(Key::PageDown, false, CTRL), b"\x1b[6;5~");
        assert_eq!(key_bytes(Key::Esc, false, ALT), b"\x1b\x1b");
        assert_eq!(key_bytes(Key::Tab, false, ALT), b"\x1b\t");
    }

    #[test]
    fn ctrl_and_alt_change_one_character() {
        assert_eq!(with_mods(b"c", CTRL), [3]);
        assert_eq!(with_mods(b"C", CTRL), [3]);
        assert_eq!(with_mods(b"[", CTRL), [0x1b]);
        assert_eq!(with_mods(b" ", CTRL), [0]);
        assert_eq!(with_mods(b"?", CTRL), [0x7f]);
        assert_eq!(with_mods(b"b", ALT), b"\x1bb");
        let both = Mods {
            ctrl: true,
            alt: true,
            locked: false,
        };
        assert_eq!(with_mods(b"x", both), [0x1b, 0x18]);
        // Nothing to do, or more than one character: as typed.
        assert_eq!(with_mods(b"1", CTRL), b"1");
        assert_eq!(with_mods(b"ls", CTRL), b"ls");
        assert_eq!(with_mods("é".as_bytes(), ALT), "\x1bé".as_bytes());
        assert_eq!(with_mods(b"q", Mods::default()), b"q");
    }

    #[test]
    fn taps_go_once_held_off() {
        let m = Mods::default().tap_ctrl();
        assert_eq!(m, CTRL);
        assert_eq!(m.used(), Mods::default());
        let held = m.tap_ctrl();
        assert!(held.ctrl && held.locked);
        assert_eq!(held.used(), held);
        assert_eq!(held.tap_ctrl(), Mods::default());
        // Alt joins a one-key Ctrl; both go after the key.
        let both = m.tap_alt();
        assert!(both.ctrl && both.alt && !both.locked);
        assert_eq!(both.used(), Mods::default());
    }

    #[test]
    fn the_row_matches_the_android_app() {
        let labels: Vec<&str> = ROW.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            [
                "Esc", "Ctrl", "Alt", "Tab", "\u{2190}", "\u{2191}", "\u{2193}", "\u{2192}", "|",
                "~", "/", "-", ":", "Home", "End", "PgUp", "PgDn"
            ]
        );
    }
}
