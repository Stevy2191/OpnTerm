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

    /// The label the key row shows for the page.
    pub fn title(self) -> &'static str {
        match self {
            Self::Main => "MAIN",
            Self::Nav => "NAV",
            Self::Symbols => "SYMBOLS",
            Self::Ctrl => "CTRL",
            Self::Tmux => "TMUX",
        }
    }

    fn from_core(p: core::KeyPage) -> Self {
        match p {
            core::KeyPage::Main => Self::Main,
            core::KeyPage::Nav => Self::Nav,
            core::KeyPage::Symbols => Self::Symbols,
            core::KeyPage::Ctrl => Self::Ctrl,
            core::KeyPage::Tmux => Self::Tmux,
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

/// The pages, in the order the row cycles through them.
#[uniffi::export]
pub fn key_pages() -> Vec<KeyPage> {
    core::KeyPage::ALL
        .into_iter()
        .map(KeyPage::from_core)
        .collect()
}

/// The page after `page`; the last wraps back to the first.
#[uniffi::export]
pub fn key_page_next(page: KeyPage) -> KeyPage {
    KeyPage::from_core(page.core().next())
}

/// The label the key row shows for `page` ("MAIN").
#[uniffi::export]
pub fn key_page_title(page: KeyPage) -> String {
    page.title().to_string()
}

/// The keys of `page` for a device's `key_rows` setting (JSON; `None`: the
/// defaults), without Fill sudo (see [`crate::Session::key_page`]).
#[uniffi::export]
pub fn key_page_keys(page: KeyPage, rows: Option<String>) -> Vec<KeyDef> {
    page.keys(false, rows.as_deref())
}

/// Every key that can be placed on a page (Settings, Keyboard), each once.
#[uniffi::export]
pub fn key_catalog() -> Vec<KeyDef> {
    let mut seen = std::collections::HashSet::new();
    core::KeyPage::ALL
        .iter()
        .flat_map(|p| core::default_keys(*p, false))
        .filter(|k| seen.insert(k.label.clone()))
        .map(KeyDef::from)
        .collect()
}

/// One page's chosen keys, by label.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeyRowsPage {
    pub page: KeyPage,
    pub labels: Vec<String>,
}

/// The `key_rows` setting for these pages (the others keep their defaults).
#[uniffi::export]
pub fn key_rows_json(pages: Vec<KeyRowsPage>) -> String {
    let pages: Vec<(core::KeyPage, Vec<String>)> = pages
        .into_iter()
        .map(|p| (p.page.core(), p.labels))
        .collect();
    core::rows_to_json(&pages)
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

    #[test]
    fn the_row_cycles_through_every_page_and_wraps() {
        let mut p = KeyPage::Main;
        let mut seen = vec![p];
        for _ in 0..4 {
            p = key_page_next(p);
            seen.push(p);
        }
        assert_eq!(seen, key_pages());
        assert_eq!(key_page_next(KeyPage::Tmux), KeyPage::Main);
        assert_eq!(key_page_title(KeyPage::Ctrl), "CTRL");
    }

    #[test]
    fn a_chosen_row_is_stored_and_read_back() {
        let rows = key_rows_json(vec![KeyRowsPage {
            page: KeyPage::Main,
            labels: vec!["Tab".into(), "Esc".into(), "nope".into()],
        }]);
        let labels = |p| -> Vec<String> {
            key_page_keys(p, Some(rows.clone()))
                .into_iter()
                .map(|k| k.label)
                .collect()
        };
        // An unknown label is dropped; a page not stored keeps its defaults.
        assert_eq!(labels(KeyPage::Main), vec!["Tab", "Esc"]);
        assert_eq!(
            labels(KeyPage::Nav).first().map(String::as_str),
            Some("Home")
        );
    }

    #[test]
    fn the_catalog_lists_each_key_once() {
        let c = key_catalog();
        let mut labels: Vec<_> = c.iter().map(|k| k.label.clone()).collect();
        let n = labels.len();
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), n);
        assert!(c.iter().any(|k| k.label == "Esc"));
        assert!(!c.iter().any(|k| k.action == KeyAction::FillSudo));
    }
}
