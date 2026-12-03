// SPDX-License-Identifier: GPL-3.0-or-later
//! The skin (phase W6): the apps' built-in skins, picked in the header and
//! kept in this browser (like the apps' skin, it does not sync). It sets
//! the page's colours (CSS variables, through the CSSOM, which the page's
//! CSP allows) and the terminals' theme and highlight colours.

use std::cell::RefCell;

use leptos::prelude::*;
use opnterm_web_core::look::{self, Palette, SYSTEM};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

const KEY: &str = "opnterm.skin";

thread_local! {
    static CURRENT: RefCell<Option<Palette>> = const { RefCell::new(None) };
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

    fn apply(&self) {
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
        }
        CURRENT.with(|c| *c.borrow_mut() = Some(p));
        self.changed.update(|n| *n += 1);
    }
}

/// The skin picker in the header.
#[component]
pub fn SkinPicker() -> impl IntoView {
    let look = expect_context::<Look>();
    view! {
        <select
            class="skin"
            aria-label="Skin"
            title="Skin"
            on:change=move |ev| look.set(event_target_value(&ev))
        >
            {look::choices()
                .into_iter()
                .map(|(key, name)| {
                    let k = key.clone();
                    view! {
                        <option value=key selected=move || look.key.get() == k>{name}</option>
                    }
                })
                .collect_view()}
        </select>
    }
}
