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

/// Modifier state of a keystroke as the UI reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// ⌘ on macOS (Super elsewhere): never sent to the terminal.
    pub cmd: bool,
}

fn named_key(key: &str) -> Option<Key> {
    Some(match key {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        _ => {
            let n: u8 = key.strip_prefix('f')?.parse().ok()?;
            if !(1..=12).contains(&n) {
                return None;
            }
            Key::F(n)
        }
    })
}

fn single_char(s: &str) -> Option<char> {
    let mut it = s.chars();
    let c = it.next()?;
    it.next().is_none().then_some(c)
}

/// What a key press typed (see [`typed`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    /// What the key says.
    Key,
    /// This text, whatever key it came with.
    Text(String),
    /// This named key, sent as text by a program.
    Named(&'static str),
    /// Nothing yet: a dead key waits for its letter.
    Composing,
}

/// What a key press really typed on a Mac (#146). `key_char` is worked out
/// from the key's number and the keyboard layout; `event_text` is what the
/// event itself carries. Programs that type for you (text expanders,
/// password managers, remote control) send their text with key number 0, the
/// A key, so `key_char` alone turns all of it into "a". Elsewhere there is
/// no `event_text`, and the key is taken as it is.
pub fn typed(key_char: Option<&str>, event_text: Option<&str>) -> Typed {
    let (Some(ch), Some(text)) = (key_char, event_text) else {
        return Typed::Key;
    };
    // Arrows, function keys and the like, as AppKit numbers them.
    let special = |c: char| ('\u{f700}'..='\u{f8ff}').contains(&c);
    match text {
        "" => Typed::Composing,
        t if t == ch => Typed::Key,
        "\r" | "\n" | "\r\n" if !ch.contains(['\r', '\n']) => Typed::Named("enter"),
        "\t" => Typed::Named("tab"),
        t if single_char(t).is_some_and(|c| c.is_control() || special(c)) => Typed::Key,
        t => Typed::Text(t.to_string()),
    }
}

/// Encodes a UI keystroke for the pty. `key` is the key name (`"a"`,
/// `"enter"`, `"space"`, `"f5"`, …) and `key_char` the text it would type
/// (`"A"` for shift-a, `"ß"` for option-s on macOS).
///
/// With Ctrl, or with Alt while `option_as_meta` is on, the key's base
/// character is used (option-b sends `ESC b`, not `∫`). Without them the
/// typed text is sent as is. Returns `None` for ⌘ shortcuts, bare modifier
/// keys and keys without an encoding, so the UI can let them propagate.
pub fn encode_keystroke(
    key: &str,
    key_char: Option<&str>,
    mods: Modifiers,
    mode: TermMode,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    if mods.cmd {
        return None;
    }
    let input = |key: Key, alt: bool| KeyInput {
        key,
        ctrl: mods.ctrl,
        alt,
        shift: mods.shift,
        cmd: false,
    };
    if let Some(k) = named_key(key) {
        return encode_key(&input(k, mods.alt), mode, option_as_meta);
    }
    let base = if key == "space" {
        Some(' ')
    } else {
        single_char(key)
    };
    if mods.ctrl || (mods.alt && option_as_meta) {
        let c = base.or_else(|| key_char.and_then(single_char))?;
        let c = if mods.shift && !mods.ctrl {
            key_char
                .filter(|_| !mods.alt)
                .and_then(single_char)
                .unwrap_or_else(|| c.to_ascii_uppercase())
        } else {
            c
        };
        return encode_key(&input(Key::Char(c), mods.alt), mode, option_as_meta);
    }
    let text = match key_char {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => base?.to_string(),
    };
    Some(text.into_bytes())
}
