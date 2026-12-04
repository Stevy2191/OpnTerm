// SPDX-License-Identifier: GPL-3.0-or-later
//! The skin (phase W6): the apps' built-in skins, picked in Settings and
//! kept in this browser (like the apps' skin, it does not sync). It sets
//! the page's colours (CSS variables, through the CSSOM, which the page's
//! CSP allows) and the terminals' theme and highlight colours.

use std::cell::RefCell;

use leptos::prelude::*;
use opnterm_web_core::look::{self, Palette, SYSTEM};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

const KEY: &str = "opnterm.skin";
const UI_SIZE: &str = "opnterm.ui-size";
const TERM_SIZE: &str = "opnterm.terminal-size";
const LOCK: &str = "opnterm.lock-minutes";

/// The page's and the terminals' own text size, in px.
pub const UI_DEFAULT: u32 = 13;
pub const TERM_DEFAULT: u32 = 13;
/// The sizes to pick from, as in the app.
pub const SIZES: [u32; 9] = [10, 11, 12, 13, 14, 15, 16, 18, 20];
/// The lock choices in minutes, as in the app but without Never: a browser
/// is more often shared.
pub const LOCK_MINUTES: [u32; 8] = [1, 5, 10, 15, 30, 60, 120, 240];
pub const LOCK_DEFAULT: u32 = 15;

thread_local! {
    static CURRENT: RefCell<Option<Palette>> = const { RefCell::new(None) };
    static TERM_PX: std::cell::Cell<u32> = const { std::cell::Cell::new(TERM_DEFAULT) };
}

/// "15 minutes", "1 hour".
pub fn minutes_label(m: u32) -> String {
    match m {
        1 => "1 minute".into(),
        m if m % 60 == 0 => match m / 60 {
            1 => "1 hour".into(),
            h => format!("{h} hours"),
        },
        m => format!("{m} minutes"),
    }
}

/// A size setting kept in this browser: None is the default.
fn stored_size(key: &str) -> Option<u32> {
    storage()
        .and_then(|s| s.get_item(key).ok().flatten())
        .and_then(|v| v.parse().ok())
        .filter(|v| SIZES.contains(v))
}

fn keep(key: &str, value: Option<String>) {
    if let Some(s) = storage() {
        let _ = match value {
            Some(v) => s.set_item(key, &v),
            None => s.remove_item(key),
        };
    }
}

/// Minutes without activity before the page locks, kept in this browser.
pub fn lock_minutes() -> u32 {
    storage()
        .and_then(|s| s.get_item(LOCK).ok().flatten())
        .and_then(|v| v.parse().ok())
        .filter(|v| LOCK_MINUTES.contains(v))
        .unwrap_or(LOCK_DEFAULT)
}

pub fn set_lock_minutes(m: u32) {
    keep(LOCK, Some(m.to_string()));
}

/// The skin in use.
pub fn palette() -> Palette {
    CURRENT
        .with(|c| c.borrow().clone())
        .unwrap_or_else(|| look::palette(look::resolve(SYSTEM, prefers_dark())))
}

/// The terminal theme for `term.js`.
pub fn term_theme(p: &Palette) -> JsValue {
    let o = js_sys::Object::new();
    let set = |k: &str, v: &str| {
        let _ = js_sys::Reflect::set(&o, &k.into(), &v.into());
    };
    set("background", &p.term.background);
    set("foreground", &p.term.foreground);
    set("cursor", &p.term.cursor);
    set("selection", &p.term.selection);
    let ansi = js_sys::Array::new();
    for c in &p.term.ansi {
        ansi.push(&c.into());
    }
    let _ = js_sys::Reflect::set(&o, &"ansi".into(), &ansi);
    let px = TERM_PX.with(|t| t.get());
    let _ = js_sys::Reflect::set(&o, &"fontSize".into(), &px.into());
    o.into()
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn prefers_dark() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(prefers-color-scheme: dark)").ok().flatten())
        .is_some_and(|m| m.matches())
}

/// The skin setting and a counter that moves when the colours change.
#[derive(Clone, Copy)]
pub struct Look {
    pub key: RwSignal<String>,
    pub changed: RwSignal<u32>,
    /// Interface and terminal text size; None is the default.
    pub ui_size: RwSignal<Option<u32>>,
    pub term_size: RwSignal<Option<u32>>,
}

impl Look {
    /// Reads the setting, applies it, and follows the system's light or
    /// dark mode while "Match system" is chosen.
    pub fn new() -> Look {
        let key = storage()
            .and_then(|s| s.get_item(KEY).ok().flatten())
            .unwrap_or_else(|| SYSTEM.to_string());
        let me = Look {
            key: RwSignal::new(key),
            changed: RwSignal::new(0),
            ui_size: RwSignal::new(stored_size(UI_SIZE)),
            term_size: RwSignal::new(stored_size(TERM_SIZE)),
        };
        me.apply();
        if let Some(m) = web_sys::window()
            .and_then(|w| w.match_media("(prefers-color-scheme: dark)").ok().flatten())
        {
            let on_change = Closure::<dyn FnMut()>::new(move || {
                if me.key.get_untracked() == SYSTEM {
                    me.apply();
                }
            });
            m.set_onchange(Some(on_change.as_ref().unchecked_ref()));
            // For as long as the page is open.
            on_change.forget();
        }
        me
    }

    pub fn set(&self, key: String) {
        if let Some(s) = storage() {
            let _ = s.set_item(KEY, &key);
        }
        self.key.set(key);
        self.apply();
    }

    pub fn set_ui_size(&self, size: Option<u32>) {
        keep(UI_SIZE, size.map(|s| s.to_string()));
        self.ui_size.set(size);
        self.apply();
    }

    pub fn set_term_size(&self, size: Option<u32>) {
        keep(TERM_SIZE, size.map(|s| s.to_string()));
        self.term_size.set(size);
        self.apply();
    }

    fn apply(&self) {
        let ui = self.ui_size.get_untracked().unwrap_or(UI_DEFAULT);
        TERM_PX.with(|t| t.set(self.term_size.get_untracked().unwrap_or(TERM_DEFAULT)));
        let p = look::palette(look::resolve(&self.key.get_untracked(), prefers_dark()));
        let doc = web_sys::window().and_then(|w| w.document());
        // The browser's and the installed app's title bar.
        if let Some(meta) = doc
            .as_ref()
            .and_then(|d| d.query_selector("meta[name=theme-color]").ok().flatten())
            && let Some((_, bg)) = p.css.iter().find(|(k, _)| *k == "--bg")
        {
            let _ = meta.set_attribute("content", bg);
        }
        if let Some(root) = doc
            .and_then(|d| d.document_element())
            .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let style = root.style();
            for (name, value) in &p.css {
                let _ = style.set_property(name, value);
            }
            // Every text size in the page's CSS is scaled by this.
            let _ = style.set_property("--z", &format!("{}", ui as f64 / UI_DEFAULT as f64));
        }
        CURRENT.with(|c| *c.borrow_mut() = Some(p));
        self.changed.update(|n| *n += 1);
    }
}
