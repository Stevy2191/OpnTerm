// SPDX-License-Identifier: GPL-3.0-or-later
//! The extra-key rows above the phone's keyboard, in pages: the same keys
//! the core defines ([`opnterm_core::key_pages`]), in shapes UniFFI can
//! hand to Kotlin.

use opnterm_core::key_pages as core;

use crate::session::KeyCode;

/// One page of keys; the row cycles through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum KeyPage {
    Main,
    Nav,
    Symbols,
    Ctrl,
    Tmux,
}

impl KeyPage {
    fn core(self) -> core::KeyPage {
        match self {
            Self::Main => core::KeyPage::Main,
            Self::Nav => core::KeyPage::Nav,
            Self::Symbols => core::KeyPage::Symbols,
            Self::Ctrl => core::KeyPage::Ctrl,
            Self::Tmux => core::KeyPage::Tmux,
        }
    }

    pub(crate) fn keys(self, sudo_offer: bool, rows: Option<&str>) -> Vec<KeyDef> {
        core::keys_for(self.core(), sudo_offer, rows)
            .into_iter()
            .map(KeyDef::from)
            .collect()
    }
}

/// What pressing a key does. `Modifier`, `Paste` and `Find` belong to the
/// screen: [`crate::Session::press`] sends nothing for them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum KeyAction {
    /// Types the text (a control code is text too).
    Text {
        text: String,
    },
    /// A named key: Esc, Tab, Left, Up, Down, Right, Home, End, PgUp,
    /// PgDn, Ins, Del, F1 to F12.
    Key {
        name: String,
    },
    /// Ctrl or Alt, applied by the keyboard to the next key.
    Modifier {
        name: String,
    },
    FillSudo,
    Paste,
    Find,
    /// Ctrl-B, then the text.
    TmuxPrefix {
        then: String,
    },
}

impl From<core::KeyAction> for KeyAction {
    fn from(a: core::KeyAction) -> Self {
        match a {
            core::KeyAction::Text(text) => Self::Text { text },
            core::KeyAction::Key(name) => Self::Key { name },
            core::KeyAction::Modifier(name) => Self::Modifier { name },
            core::KeyAction::FillSudo => Self::FillSudo,
            core::KeyAction::Paste => Self::Paste,
            core::KeyAction::Find => Self::Find,
            core::KeyAction::TmuxPrefix(then) => Self::TmuxPrefix { then },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeyDef {
    pub label: String,
    pub action: KeyAction,
}

impl From<core::KeyDef> for KeyDef {
    fn from(k: core::KeyDef) -> Self {
        KeyDef {
            label: k.label,
            action: k.action.into(),
        }
    }
}

/// The key a [`KeyAction::Key`] name stands for.
pub(crate) fn key_code(name: &str) -> Option<KeyCode> {
    Some(match name {
        "Esc" => KeyCode::Escape,
        "Tab" => KeyCode::Tab,
        "Left" => KeyCode::Left,
        "Up" => KeyCode::Up,
        "Down" => KeyCode::Down,
        "Right" => KeyCode::Right,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PgUp" => KeyCode::PageUp,
        "PgDn" => KeyCode::PageDown,
        "Ins" => KeyCode::Insert,
        "Del" => KeyCode::Delete,
        f => {
            let n: u8 = f.strip_prefix('F')?.parse().ok()?;
            (1..=12).contains(&n).then_some(KeyCode::F { n })?
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_named_key_maps_to_a_key_code() {
        for page in core::KeyPage::ALL {
            for k in core::default_keys(page, true) {
                if let core::KeyAction::Key(name) = k.action {
                    assert!(key_code(&name).is_some(), "{name}");
                }
            }
        }
        assert_eq!(key_code("F13"), None);
    }
}
