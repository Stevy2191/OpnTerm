// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard input encoding (xterm conventions).

use crate::model::TermMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    pub key: Key,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
}

/// Encode a key press as bytes for the pty. Returns `None` when `cmd` is held
/// (reserved for app shortcuts) or the key has no encoding.
pub fn encode_key(k: &KeyInput, mode: TermMode, option_as_meta: bool) -> Option<Vec<u8>> {
    if k.cmd {
        return None;
    }
    let app = mode.contains(TermMode::APP_CURSOR);
    // xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
    let modp = 1 + u8::from(k.shift) + 2 * u8::from(k.alt) + 4 * u8::from(k.ctrl);
    let csi_final = |c: char| -> Vec<u8> {
        if modp > 1 {
            format!("\x1b[1;{modp}{c}").into_bytes()
        } else if app {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if modp > 1 {
            format!("\x1b[{n};{modp}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let meta = |mut v: Vec<u8>| -> Vec<u8> {
        if k.alt && option_as_meta {
            v.insert(0, 0x1b);
        }
        v
    };
    Some(match k.key {
        Key::Up => csi_final('A'),
        Key::Down => csi_final('B'),
        Key::Right => csi_final('C'),
        Key::Left => csi_final('D'),
        Key::Home => csi_final('H'),
        Key::End => csi_final('F'),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::Delete => tilde(3),
        Key::Insert => tilde(2),
        Key::Enter => meta(vec![b'\r']),
        Key::Escape => meta(vec![0x1b]),
        Key::Backspace => meta(vec![0x7f]),
        Key::Tab if k.shift => b"\x1b[Z".to_vec(),
        Key::Tab => meta(vec![b'\t']),
        Key::F(n) => match n {
            1..=4 => {
                let c = (b'P' + n - 1) as char;
                if modp > 1 {
                    format!("\x1b[1;{modp}{c}").into_bytes()
                } else {
                    format!("\x1bO{c}").into_bytes()
                }
            }
            5 => tilde(15),
            6 => tilde(17),
            7 => tilde(18),
            8 => tilde(19),
            9 => tilde(20),
            10 => tilde(21),
            11 => tilde(23),
            12 => tilde(24),
            _ => return None,
        },
        Key::Char(c) => {
            if k.ctrl {
                let b = match c {
                    'a'..='z' => c as u8 - b'a' + 1,
                    'A'..='Z' => c as u8 - b'A' + 1,
                    '@' | ' ' | '2' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '7' | '/' => 0x1f,
                    '8' | '?' => 0x7f,
                    _ => return Some(meta(c.to_string().into_bytes())),
                };
                meta(vec![b])
            } else {
                meta(c.to_string().into_bytes())
            }
        }
    })
}
