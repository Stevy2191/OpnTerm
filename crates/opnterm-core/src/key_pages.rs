// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone's extra-key rows, in pages: the keys a soft keyboard lacks.
//!
//! The defaults live here so every client shows the same keys. A device can
//! keep its own choice of keys per page in the `key_rows` setting, as JSON
//! `{"pages":{"main":[label, ...], ...}}`; that setting is per-device and
//! never syncs. A stored label that names no known key is dropped, and a
//! page that was not stored shows its defaults.

use serde_json::{Value, json};

/// One page of keys; the row cycles through them in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPage {
    Main,
    Nav,
    Symbols,
    Ctrl,
    Tmux,
}

impl KeyPage {
    pub const ALL: [KeyPage; 5] = [Self::Main, Self::Nav, Self::Symbols, Self::Ctrl, Self::Tmux];

    /// The page after this one; the last wraps back to the first.
    pub fn next(self) -> KeyPage {
        match self {
            Self::Main => Self::Nav,
            Self::Nav => Self::Symbols,
            Self::Symbols => Self::Ctrl,
            Self::Ctrl => Self::Tmux,
            Self::Tmux => Self::Main,
        }
    }

    /// The page's name in the stored JSON.
    pub fn key(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Nav => "nav",
            Self::Symbols => "symbols",
            Self::Ctrl => "ctrl",
            Self::Tmux => "tmux",
        }
    }
}

/// What pressing a key does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Types this text (a control code is text too).
    Text(String),
    /// A named key: `Esc`, `Tab`, `Left`, `Up`, `Down`, `Right`, `Home`,
    /// `End`, `PgUp`, `PgDn`, `Ins`, `Del`, `F1` to `F12`.
    Key(String),
    /// A sticky modifier (`Ctrl`, `Alt`) the keyboard applies to the next
    /// key; the screen holds its state.
    Modifier(String),
    /// Types the host's sudo password into the prompt.
    FillSudo,
    /// Pastes the clipboard (the screen reads it).
    Paste,
    /// Opens find in the scrollback (the screen draws it).
    Find,
    /// The tmux prefix (Ctrl-B), then this text.
    TmuxPrefix(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyDef {
    pub label: String,
    pub action: KeyAction,
}

fn text(label: &str, t: &str) -> KeyDef {
    KeyDef {
        label: label.into(),
        action: KeyAction::Text(t.into()),
    }
}

fn key(label: &str, name: &str) -> KeyDef {
    KeyDef {
        label: label.into(),
        action: KeyAction::Key(name.into()),
    }
}

fn prefix(label: &str, then: &str) -> KeyDef {
    KeyDef {
        label: label.into(),
        action: KeyAction::TmuxPrefix(then.into()),
    }
}

fn plain(label: &str, action: KeyAction) -> KeyDef {
    KeyDef {
        label: label.into(),
        action,
    }
}

const SYMBOLS: [&str; 24] = [
    "(", ")", "[", "]", "<", ">", ";", ":", "'", "\"", "`", "=", "+", "*", "&", "!", "?", "#", "%",
    "@", "\\", "^", "_", ",",
];

const CTRL: [(&str, char); 10] = [
    ("^C", 'c'),
    ("^D", 'd'),
    ("^Z", 'z'),
    ("^L", 'l'),
    ("^R", 'r'),
    ("^A", 'a'),
    ("^E", 'e'),
    ("^W", 'w'),
    ("^U", 'u'),
    ("^K", 'k'),
];

/// The page's keys as shipped. `Fill sudo` leads the main page only while
/// `sudo_offer` (a sudo prompt is showing and a password can fill it).
pub fn default_keys(page: KeyPage, sudo_offer: bool) -> Vec<KeyDef> {
    match page {
        KeyPage::Main => {
            let mut v = Vec::new();
            if sudo_offer {
                v.push(plain("Fill sudo", KeyAction::FillSudo));
            }
            v.extend([
                key("Esc", "Esc"),
                key("Tab", "Tab"),
                plain("Ctrl", KeyAction::Modifier("Ctrl".into())),
                plain("Alt", KeyAction::Modifier("Alt".into())),
                key("←", "Left"),
                key("↑", "Up"),
                key("↓", "Down"),
                key("→", "Right"),
                text("|", "|"),
                text("~", "~"),
                text("/", "/"),
                text("-", "-"),
                text("$", "$"),
                plain("Paste", KeyAction::Paste),
                plain("Find", KeyAction::Find),
                text("{", "{"),
                text("}", "}"),
            ]);
            v
        }
        KeyPage::Nav => {
            let mut v = vec![
                key("Home", "Home"),
                key("End", "End"),
                key("PgUp", "PgUp"),
                key("PgDn", "PgDn"),
                key("Ins", "Ins"),
                key("Del", "Del"),
            ];
            v.extend((1..=12).map(|n| key(&format!("F{n}"), &format!("F{n}"))));
            v
        }
        KeyPage::Symbols => SYMBOLS.iter().map(|s| text(s, s)).collect(),
        KeyPage::Ctrl => CTRL
            .iter()
            .map(|(label, c)| {
                let code = (*c as u8 - b'a' + 1) as char;
                text(label, &code.to_string())
            })
            .collect(),
        KeyPage::Tmux => vec![
            text("Prefix", "\u{2}"),
            prefix("New window", "c"),
            prefix("Next window", "n"),
            prefix("Prev window", "p"),
            prefix("Split ⎯", "\""),
            prefix("Split |", "%"),
            prefix("Pane ←", "\u{1b}[D"),
            prefix("Pane ↑", "\u{1b}[A"),
            prefix("Pane ↓", "\u{1b}[B"),
            prefix("Pane →", "\u{1b}[C"),
            prefix("Zoom", "z"),
            prefix("Kill pane", "x"),
            prefix("Copy mode", "["),
            prefix("Paste buffer", "]"),
            prefix("Detach", "d"),
        ],
    }
}

/// The keys to show on `page`: the device's stored choice (`rows`, the
/// `key_rows` setting) when it has one for the page, else the defaults.
/// `Fill sudo` is never stored; it leads the main page while offered.
pub fn keys_for(page: KeyPage, sudo_offer: bool, rows: Option<&str>) -> Vec<KeyDef> {
    let Some(labels) = rows.and_then(|r| stored_labels(r, page)) else {
        return default_keys(page, sudo_offer);
    };
    // Any key can be placed on any page, so a label resolves against all.
    let catalog: Vec<KeyDef> = KeyPage::ALL
        .iter()
        .flat_map(|p| default_keys(*p, false))
        .collect();
    let mut out = Vec::new();
    if sudo_offer && page == KeyPage::Main {
        out.push(plain("Fill sudo", KeyAction::FillSudo));
    }
    out.extend(
        labels
            .iter()
            .filter_map(|l| catalog.iter().find(|k| k.label == *l).cloned()),
    );
    out
}

fn stored_labels(rows: &str, page: KeyPage) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(rows).ok()?;
    let list = v.get("pages")?.get(page.key())?.as_array()?;
    Some(
        list.iter()
            .filter_map(|l| l.as_str().map(str::to_string))
            .collect(),
    )
}

/// The `key_rows` setting for these pages (the others keep their defaults).
pub fn rows_to_json(pages: &[(KeyPage, Vec<String>)]) -> String {
    let map: serde_json::Map<String, Value> = pages
        .iter()
        .map(|(p, labels)| (p.key().to_string(), json!(labels)))
        .collect();
    json!({ "pages": map }).to_string()
}
