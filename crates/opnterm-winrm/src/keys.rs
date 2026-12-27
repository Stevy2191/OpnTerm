// SPDX-License-Identifier: GPL-3.0-or-later
//! The bytes a terminal sends, as keys.

use zeroize::Zeroizing;

pub(crate) enum Key {
    Char(char),
    Paste(Zeroizing<String>),
    Enter,
    Tab,
    BackTab,
    Esc,
    /// The last `Esc` was the start of the next key, not a key.
    NotEsc,
    Backspace,
    Delete,
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    Up,
    Down,
    KillLeft,
    KillRight,
    KillWord,
    CtrlC,
    CtrlD,
    CtrlL,
}

enum Step {
    /// A key of this many bytes.
    Key(Key, usize),
    PasteStart(usize),
    Skip(usize),
    /// The rest is still to come.
    More,
}

const PASTE_END: &[u8] = b"\x1b[201~";

/// Puts keys together, however their bytes arrive.
#[derive(Default)]
pub(crate) struct Keys {
    held: Zeroizing<Vec<u8>>,
    paste: bool,
    lone_esc: bool,
    after_cr: bool,
}

impl Keys {
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<Key> {
        let mut keys = Vec::new();
        let mut data = std::mem::take(&mut self.held);
        // An escape character that came alone was taken for the Esc key. A
        // lone `[` after it was typed; a whole sequence was not.
        if std::mem::take(&mut self.lone_esc) && bytes.len() > 1 {
            let whole = Zeroizing::new([b"\x1b", bytes].concat());
            if matches!(bytes[0], b'[' | b'O')
                && matches!(escape(&whole), Step::Key(..) | Step::PasteStart(_))
            {
                keys.push(Key::NotEsc);
                data.push(0x1b);
            }
        }
        data.extend_from_slice(bytes);

        let mut at = 0;
        while at < data.len() {
            let rest = &data[at..];
            if self.paste {
                let Some(end) = rest.windows(PASTE_END.len()).position(|w| w == PASTE_END) else {
                    break;
                };
                let text = String::from_utf8_lossy(&rest[..end]).into_owned();
                keys.push(Key::Paste(Zeroizing::new(text)));
                self.paste = false;
                at += end + PASTE_END.len();
                continue;
            }
            let after_cr = std::mem::take(&mut self.after_cr);
            match step(rest, after_cr) {
                Step::Key(key, len) => {
                    self.after_cr = rest[0] == b'\r';
                    self.lone_esc = matches!(key, Key::Esc) && len == rest.len();
                    keys.push(key);
                    at += len;
                }
                Step::PasteStart(len) => {
                    self.paste = true;
                    at += len;
                }
                Step::Skip(len) => at += len,
                Step::More => break,
            }
        }
        self.held = Zeroizing::new(data[at..].to_vec());
        keys
    }
}

fn step(data: &[u8], after_cr: bool) -> Step {
    let key = match data[0] {
        b'\n' if after_cr => return Step::Skip(1),
        b'\r' | b'\n' => Key::Enter,
        b'\t' => Key::Tab,
        0x01 => Key::Home,
        0x03 => Key::CtrlC,
        0x04 => Key::CtrlD,
        0x05 => Key::End,
        0x08 | 0x7f => Key::Backspace,
        0x0b => Key::KillRight,
        0x0c => Key::CtrlL,
        0x15 => Key::KillLeft,
        0x17 => Key::KillWord,
        0x1b => return escape(data),
        0x00..0x20 => return Step::Skip(1),
        _ => return character(data),
    };
    Step::Key(key, 1)
}

fn character(data: &[u8]) -> Step {
    let len = match data[0] {
        0x00..0x80 => 1,
        0xc2..0xe0 => 2,
        0xe0..0xf0 => 3,
        0xf0..0xf5 => 4,
        _ => return Step::Skip(1),
    };
    let have = &data[..len.min(data.len())];
    match std::str::from_utf8(have) {
        Ok(text) => match text.chars().next() {
            Some(c) if !c.is_control() => Step::Key(Key::Char(c), len),
            _ => Step::Skip(len),
        },
        // Cut short, or wrong?
        Err(e) if e.error_len().is_none() => Step::More,
        Err(_) => Step::Skip(1),
    }
}

fn escape(data: &[u8]) -> Step {
    let Some(&second) = data.get(1) else {
        return Step::Key(Key::Esc, 1);
    };
    match second {
        b'[' => {
            let Some(end) = data[2..].iter().position(|b| !(0x20..0x40).contains(b)) else {
                return Step::More;
            };
            let (parameters, last, len) = (&data[2..2 + end], data[2 + end], end + 3);
            let word = matches!(parameters, b"1;5" | b"1;3");
            let key = match (last, parameters) {
                (b'~', b"200") => return Step::PasteStart(len),
                (b'~', b"1" | b"7") => Key::Home,
                (b'~', b"4" | b"8") => Key::End,
                (b'~', b"3") => Key::Delete,
                (b'A', _) => Key::Up,
                (b'B', _) => Key::Down,
                (b'C', _) if word => Key::WordRight,
                (b'D', _) if word => Key::WordLeft,
                (b'C', _) => Key::Right,
                (b'D', _) => Key::Left,
                (b'F', _) => Key::End,
                (b'H', _) => Key::Home,
                (b'Z', _) => Key::BackTab,
                // Broken off by a control character: that one still counts.
                (0x00..0x20, _) => return Step::Skip(len - 1),
                _ => return Step::Skip(len),
            };
            Step::Key(key, len)
        }
        b'O' => {
            let key = match data.get(2) {
                None => return Step::More,
                Some(b'A') => Key::Up,
                Some(b'B') => Key::Down,
                Some(b'C') => Key::Right,
                Some(b'D') => Key::Left,
                Some(b'F') => Key::End,
                Some(b'H') => Key::Home,
                Some(_) => return Step::Skip(3),
            };
            Step::Key(key, 3)
        }
        // Alt with a key.
        b'b' => Step::Key(Key::WordLeft, 2),
        b'f' => Step::Key(Key::WordRight, 2),
        0x08 | 0x7f => Step::Key(Key::KillWord, 2),
        0x1b => Step::Key(Key::Esc, 1),
        0x20..0x7f => Step::Skip(2),
        _ => Step::Skip(1),
    }
}
