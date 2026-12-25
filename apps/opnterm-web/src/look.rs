// SPDX-License-Identifier: GPL-3.0-or-later
//! The skin (phase W6): the apps' built-in skins and colour themes, the
//! account's imported skins, an accent colour and a terminal theme (#112),
//! picked in Settings. They follow the account (as on every device signed
//! in to it) unless "Keep this look in this browser" is on; this browser
//! keeps a copy, so the page starts in its look before signing in. It sets
//! the page's colours (CSS variables, through the CSSOM, which the page's
//! CSP allows) and the terminals' theme and highlight colours. The skin's
//! variants (tab shape, buttons, section headers...) are `data-*`
//! attributes on the page's root for the CSS, its fonts and size are CSS
//! variables, and its wording is [`Look::word`].

use opnterm_web_core::sync::server_tabs::CloseServerTab;
use std::cell::RefCell;

use leptos::prelude::*;
use opnterm_web_core::look::{self, Palette, SYSTEM};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

const KEY: &str = "opnterm.skin";
const UI_SIZE: &str = "opnterm.ui-size";
const TERM_SIZE: &str = "opnterm.terminal-size";
const LOCK: &str = "opnterm.lock-minutes";
const PLAIN: &str = "opnterm.plain-wording";
const TERM_FONT: &str = "opnterm.terminal-font";
const SCROLLBACK: &str = "opnterm.terminal-scrollback";
const CURSOR: &str = "opnterm.terminal-cursor";
const BLINK: &str = "opnterm.terminal-cursor-blink";
const PASTE_IMAGES: &str = "opnterm.paste-images";
const HOST_STATS: &str = "opnterm.host-stats";
const KEEP_HISTORY: &str = "opnterm.keep-history";
const PASTE_FOLDER: &str = "opnterm.paste-folder";
const CLOSE_SERVER_TAB: &str = "opnterm.close-server-tab";
const SYSTEM_LIGHT: &str = "opnterm.system-light";
const SYSTEM_DARK: &str = "opnterm.system-dark";
const ACCENT: &str = "opnterm.accent";
const TERMINAL_THEME: &str = "opnterm.terminal-theme";
const OWN_LOOK: &str = "opnterm.own-look";

/// The size the page's CSS is written at, in px (`--z` scales from it);
/// a skin's own size is the default in Settings.
pub const UI_DEFAULT: u32 = 13;
pub const TERM_DEFAULT: u32 = 13;
/// The sizes to pick from, as in the app.
pub const SIZES: [u32; 9] = [10, 11, 12, 13, 14, 15, 16, 18, 20];
/// The lock choices in minutes, as in the app but without Never: a browser
/// is more often shared.
pub const LOCK_MINUTES: [u32; 8] = [1, 5, 10, 15, 30, 60, 120, 240];
pub const LOCK_DEFAULT: u32 = 15;
/// The terminal fonts to pick from: (stored value, label). None in
/// Settings is the skin's own font; `system` is the browser's monospace.
pub const TERM_FONTS: [(&str, &str); 2] = [
    ("JetBrains Mono", "JetBrains Mono"),
    ("system", "This computer\u{2019}s monospace"),
];
/// Lines each terminal keeps.
pub const SCROLLBACKS: [u32; 4] = [1_000, 5_000, 10_000, 50_000];
pub const SCROLLBACK_DEFAULT: u32 = 5_000;
/// Cursor shapes, as xterm.js names them, with their labels.
pub const CURSORS: [(&str, &str); 3] = [
    ("block", "Block"),
    ("bar", "Bar"),
    ("underline", "Underline"),
];
pub const CURSOR_DEFAULT: &str = "block";

/// The terminal settings kept in this browser, besides the size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermPrefs {
    /// None: the skin's font.
    pub font: Option<String>,
    pub scrollback: u32,
    pub cursor: &'static str,
    pub blink: bool,
    /// Pasting or dropping an image copies it to the host and types its
    /// path (#94).
    pub paste_images: bool,
    /// The status bar shows the host's CPU, memory and `/` (#115).
    pub host_stats: bool,
    /// Terminals record the commands typed, per host (#105).
    pub history: bool,
    /// Where on the host; blank: the default folder.
    pub paste_folder: String,
    /// "When I close a server tab" (#116).
    pub close_server_tab: CloseServerTab,
}

impl Default for TermPrefs {
    fn default() -> Self {
        TermPrefs {
            font: None,
            scrollback: SCROLLBACK_DEFAULT,
            cursor: CURSOR_DEFAULT,
            blink: true,
            paste_images: true,
            host_stats: true,
            history: true,
            paste_folder: String::new(),
            close_server_tab: CloseServerTab::End,
        }
    }
}

impl TermPrefs {
    fn stored() -> TermPrefs {
        let get = |k: &str| storage().and_then(|s| s.get_item(k).ok().flatten());
        TermPrefs {
            font: get(TERM_FONT).filter(|f| TERM_FONTS.iter().any(|(v, _)| v == f)),
            scrollback: get(SCROLLBACK)
                .and_then(|v| v.parse().ok())
                .filter(|v| SCROLLBACKS.contains(v))
                .unwrap_or(SCROLLBACK_DEFAULT),
            cursor: get(CURSOR)
                .and_then(|c| CURSORS.iter().find(|(v, _)| *v == c).map(|(v, _)| *v))
                .unwrap_or(CURSOR_DEFAULT),
            blink: get(BLINK).is_none_or(|v| v != "0"),
            paste_images: get(PASTE_IMAGES).is_none_or(|v| v != "0"),
            host_stats: get(HOST_STATS).is_none_or(|v| v != "0"),
            history: get(KEEP_HISTORY).is_none_or(|v| v != "0"),
            paste_folder: get(PASTE_FOLDER).unwrap_or_default(),
            close_server_tab: get(CLOSE_SERVER_TAB)
                .map_or(CloseServerTab::End, |v| CloseServerTab::from_key(&v)),
        }
    }

    fn keep(&self) {
        keep(TERM_FONT, self.font.clone());
        keep(
            SCROLLBACK,
            (self.scrollback != SCROLLBACK_DEFAULT).then(|| self.scrollback.to_string()),
        );
        keep(
            CURSOR,
            (self.cursor != CURSOR_DEFAULT).then(|| self.cursor.to_string()),
        );
        keep(BLINK, (!self.blink).then(|| "0".to_string()));
        keep(PASTE_IMAGES, (!self.paste_images).then(|| "0".to_string()));
        keep(HOST_STATS, (!self.host_stats).then(|| "0".to_string()));
        keep(KEEP_HISTORY, (!self.history).then(|| "0".to_string()));
        keep(
            PASTE_FOLDER,
            (!self.paste_folder.trim().is_empty()).then(|| self.paste_folder.trim().to_string()),
        );
        keep(
            CLOSE_SERVER_TAB,
            (self.close_server_tab != CloseServerTab::End)
                .then(|| self.close_server_tab.key().to_string()),
        );
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Palette>> = const { RefCell::new(None) };
    static TERM_PX: std::cell::Cell<u32> = const { std::cell::Cell::new(TERM_DEFAULT) };
    static PLAIN_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TERM_PREFS: RefCell<TermPrefs> = RefCell::new(TermPrefs::default());
    /// Saves a look changed here to the account (set by the app).
    static PUBLISH: RefCell<Option<Publish>> = const { RefCell::new(None) };
}

/// Saves a look to the account.
type Publish = Box<dyn Fn(opnterm_web_core::core::look::Look)>;

/// What saves a look changed here to the account.
pub fn on_publish(f: impl Fn(opnterm_web_core::core::look::Look) + 'static) {
    PUBLISH.with(|p| *p.borrow_mut() = Some(Box::new(f)));
}

/// Settings > Terminal > "When I close a server tab", as set now.
pub fn close_server_tab() -> CloseServerTab {
    TERM_PREFS.with(|t| t.borrow().close_server_tab)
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

/// "Keep command history" in this browser (#105).
pub fn keep_history() -> bool {
    TermPrefs::stored().history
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

/// Files shows this computer's side too (side by side), as kept in this
/// browser; the server's side alone when a phone, or when chosen.
pub fn files_side_by_side() -> bool {
    storage()
        .and_then(|s| s.get_item("opnterm.files.layout").ok().flatten())
        .is_none_or(|v| v != "server")
}

pub fn set_files_side_by_side(on: bool) {
    keep(
        "opnterm.files.layout",
        Some(if on { "side" } else { "server" }.to_string()),
    );
}

/// The skin in use.
pub fn palette() -> Palette {
    CURRENT
        .with(|c| c.borrow().clone())
        .unwrap_or_else(|| look::palette(look::resolve(SYSTEM, prefers_dark())))
}

/// [`Look::word`] once, for a menu or a handler.
pub fn word_now(key: &'static str) -> &'static str {
    palette().word(key, PLAIN_ON.with(|p| p.get()))
}

/// The terminal's font and size (px), which the file editor (#157) uses too.
pub fn code_font() -> (String, u32) {
    let own = TERM_PREFS.with(|t| t.borrow().font.clone());
    let family = match own.as_deref() {
        Some("system") => "ui-monospace, Menlo, Consolas, monospace".to_string(),
        Some(f) => format!("\"{f}\", ui-monospace, Menlo, Consolas, monospace"),
        None => palette().mono_font.to_string(),
    };
    (family, TERM_PX.with(|t| t.get()))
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
    let prefs = TERM_PREFS.with(|t| t.borrow().clone());
    set("font", prefs.font.as_deref().unwrap_or(p.mono_font));
    let _ = js_sys::Reflect::set(&o, &"scrollback".into(), &prefs.scrollback.into());
    set("cursorStyle", prefs.cursor);
    let _ = js_sys::Reflect::set(&o, &"cursorBlink".into(), &prefs.blink.into());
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
    /// The terminal's font, scrollback and cursor.
    pub term: RwSignal<TermPrefs>,
    /// The apps' English labels instead of the skin's ("Plain wording").
    pub plain: RwSignal<bool>,
    /// What "Match system" uses in light and dark mode (#112).
    pub light: RwSignal<String>,
    pub dark: RwSignal<String>,
    /// `#rrggbb` on top of the skin or theme.
    pub accent: RwSignal<Option<String>>,
    /// The terminal's theme; None: the interface's colours.
    pub terminal: RwSignal<Option<String>>,
    /// This browser keeps its own look instead of the account's.
    pub own: RwSignal<bool>,
}

fn stored(key: &str) -> Option<String> {
    let s = storage()?;
    let value = s.get_item(key).ok().flatten()?;
    // A removed skin (Steampunk) reads as its replacement, and is saved so:
    // Default Light in the light slot of the pair, else Default Dark.
    let now = if key == SYSTEM_LIGHT {
        opnterm_web_core::look::migrate_light_key(&value)
    } else {
        opnterm_web_core::look::migrate_key(&value)
    };
    if now != value {
        let _ = s.set_item(key, now);
    }
    Some(now.to_string())
}

impl Look {
    /// Reads the setting, applies it, and follows the system's light or
    /// dark mode while "Match system" is chosen.
    pub fn new() -> Look {
        let key = stored(KEY).unwrap_or_else(|| SYSTEM.to_string());
        let me = Look {
            key: RwSignal::new(key),
            changed: RwSignal::new(0),
            ui_size: RwSignal::new(stored_size(UI_SIZE)),
            term_size: RwSignal::new(stored_size(TERM_SIZE)),
            term: RwSignal::new(TermPrefs::stored()),
            plain: RwSignal::new(
                storage()
                    .and_then(|s| s.get_item(PLAIN).ok().flatten())
                    .is_some_and(|v| v == "1"),
            ),
            light: RwSignal::new(stored(SYSTEM_LIGHT).unwrap_or_else(|| "default-light".into())),
            dark: RwSignal::new(stored(SYSTEM_DARK).unwrap_or_else(|| "default-dark".into())),
            accent: RwSignal::new(stored(ACCENT)),
            terminal: RwSignal::new(stored(TERMINAL_THEME)),
            own: RwSignal::new(stored(OWN_LOOK).is_some_and(|v| v == "1")),
        };
        PLAIN_ON.with(|p| p.set(me.plain.get_untracked()));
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
        self.publish();
    }

    /// The theme "Match system" uses in light (`dark` false) or dark mode.
    pub fn set_pair(&self, dark: bool, key: String) {
        let (signal, k) = if dark {
            (self.dark, SYSTEM_DARK)
        } else {
            (self.light, SYSTEM_LIGHT)
        };
        keep(k, Some(key.clone()));
        signal.set(key);
        self.apply();
        self.publish();
    }

    /// The accent colour (`None`: the theme's own).
    pub fn set_accent(&self, accent: Option<String>) {
        keep(ACCENT, accent.clone());
        self.accent.set(accent);
        self.apply();
        self.publish();
    }

    /// The terminal theme (`None`: the interface's colours).
    pub fn set_terminal(&self, key: Option<String>) {
        keep(TERMINAL_THEME, key.clone());
        self.terminal.set(key);
        self.apply();
        self.publish();
    }

    /// Keep this browser's own look, or follow the account's.
    pub fn set_own(&self, own: bool) {
        keep(OWN_LOOK, own.then(|| "1".to_string()));
        self.own.set(own);
        self.publish();
    }

    /// The look as the account keeps it.
    pub fn record(&self) -> opnterm_web_core::core::look::Look {
        opnterm_web_core::core::look::Look {
            theme: self.key.get_untracked(),
            light: self.light.get_untracked(),
            dark: self.dark.get_untracked(),
            accent: self.accent.get_untracked(),
            terminal: self.terminal.get_untracked(),
        }
    }

    /// Takes the account's look (unless this browser keeps its own).
    pub fn take(&self, l: &opnterm_web_core::core::look::Look) {
        if self.own.get_untracked() || self.record() == *l {
            return;
        }
        let accent = l
            .accent
            .as_deref()
            .and_then(opnterm_web_core::core::look::clean_accent);
        keep(KEY, Some(l.theme.clone()));
        keep(SYSTEM_LIGHT, Some(l.light.clone()));
        keep(SYSTEM_DARK, Some(l.dark.clone()));
        keep(ACCENT, accent.clone());
        keep(TERMINAL_THEME, l.terminal.clone());
        self.key.set(l.theme.clone());
        self.light.set(l.light.clone());
        self.dark.set(l.dark.clone());
        self.accent.set(accent);
        self.terminal.set(l.terminal.clone());
        self.apply();
    }

    /// The account's imported skins changed: they can be picked, and the
    /// one in use is redrawn.
    pub fn user_skins(&self, skins: &[opnterm_web_core::core::look::SyncedSkin]) {
        look::set_user_skins(skins);
        self.apply();
    }

    fn publish(&self) {
        if self.own.get_untracked() {
            return;
        }
        let l = self.record();
        PUBLISH.with(|p| {
            if let Some(f) = p.borrow().as_ref() {
                f(l)
            }
        });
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

    /// Changes the terminal's font, scrollback or cursor; open terminals
    /// follow.
    pub fn set_term(&self, change: impl FnOnce(&mut TermPrefs)) {
        let mut t = self.term.get_untracked();
        change(&mut t);
        t.keep();
        self.term.set(t);
        self.apply();
    }

    pub fn set_plain(&self, plain: bool) {
        keep(PLAIN, plain.then(|| "1".to_string()));
        PLAIN_ON.with(|p| p.set(plain));
        self.plain.set(plain);
    }

    /// The skin's words for `key` ("new_host", "snippets"), or the apps'
    /// English ones with Plain wording; follows the skin and the setting.
    pub fn word(&self, key: &'static str) -> &'static str {
        self.changed.track();
        self.plain.track();
        word_now(key)
    }

    /// The skin's own interface size, the default in Settings.
    pub fn skin_ui_size(&self) -> u32 {
        self.changed.track();
        palette().ui_size.round() as u32
    }

    fn apply(&self) {
        TERM_PX.with(|t| t.set(self.term_size.get_untracked().unwrap_or(TERM_DEFAULT)));
        TERM_PREFS.with(|t| *t.borrow_mut() = self.term.get_untracked());
        let dark = prefers_dark();
        let key = self.key.get_untracked();
        let current = match key.as_str() {
            SYSTEM if dark => self.dark.get_untracked(),
            SYSTEM => self.light.get_untracked(),
            _ => key,
        };
        let terminal = self.terminal.get_untracked().and_then(|k| look::find(&k));
        let accent = self
            .accent
            .get_untracked()
            .and_then(|a| look::parse_hex(&a));
        let p = look::palette_with(look::resolve(&current, dark), terminal, accent);
        let ui = self.ui_size.get_untracked().map_or(p.ui_size, |s| s as f32);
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
            let _ = style.set_property("--z", &format!("{}", ui / UI_DEFAULT as f32));
            // For the silkscreened title ("OPNTERM · COPPER CIRCUIT").
            let name = p.name.to_uppercase().replace(['"', '\\'], "");
            let _ = style.set_property("--skin-name", &format!("\"{name}\""));
            // The skin's variants, for the CSS: data-tab="arched".
            for (slot, value) in p.variants {
                let _ = root.set_attribute(&format!("data-{slot}"), value);
            }
        }
        CURRENT.with(|c| *c.borrow_mut() = Some(p));
        self.changed.update(|n| *n += 1);
    }
}
