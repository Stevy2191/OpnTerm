// SPDX-License-Identifier: GPL-3.0-or-later
//! When the Commands panel shows (#123), as in the app: where the user left
//! it, but closed in a split until it is opened there by hand. Lying over
//! the terminals, it closes on a click beside it and on Escape. What it
//! keeps in this browser: open or closed, over or beside, and the pins.

use leptos::prelude::*;
use opnterm_web_core::core::commands_panel::{PanelTab, toggle_pin};
use opnterm_web_core::core::ids::SnippetId;
use opnterm_web_core::core::tabs::Workbench;
use uuid::Uuid;
use wasm_bindgen::prelude::*;

use crate::app::{Ctx, Screen};
use crate::terminal::Terms;

const OPEN_KEY: &str = "opnterm.commands-open";
const OVER_KEY: &str = "opnterm.commands-over";
const PINS_KEY: &str = "opnterm.pinned-snippets";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn read(key: &str) -> Option<String> {
    storage()?.get_item(key).ok().flatten()
}

fn write(key: &str, value: &str) {
    if let Some(s) = storage() {
        let _ = s.set_item(key, value);
    }
}

/// The ids kept under `key`, in their order.
pub(crate) fn read_ids(key: &str) -> Vec<Uuid> {
    let text = read(key).unwrap_or_default();
    text.split_whitespace()
        .filter_map(|t| t.parse().ok())
        .collect()
}

pub(crate) fn write_ids(key: &str, ids: impl Iterator<Item = Uuid>) {
    write(
        key,
        &ids.map(|i| i.to_string()).collect::<Vec<_>>().join(" "),
    );
}

#[derive(Clone, Copy)]
pub struct Commands {
    /// Where the user left it.
    open: RwSignal<bool>,
    /// Opened by hand in the split now on the screen.
    in_split: RwSignal<bool>,
    /// Over the terminals, not beside them.
    pub over: RwSignal<bool>,
    pub tab: RwSignal<PanelTab>,
    pub query: RwSignal<String>,
    /// The snippets on top, in the order they were pinned.
    pub pins: RwSignal<Vec<SnippetId>>,
}

impl Commands {
    pub fn new() -> Self {
        let pins = read_ids(PINS_KEY).into_iter().map(SnippetId).collect();
        Commands {
            open: RwSignal::new(read(OPEN_KEY).as_deref() == Some("1")),
            in_split: RwSignal::new(false),
            over: RwSignal::new(read(OVER_KEY).as_deref() == Some("1")),
            tab: RwSignal::new(PanelTab::default()),
            query: RwSignal::new(String::new()),
            pins: RwSignal::new(pins),
        }
    }

    pub fn pin(&self, id: SnippetId) {
        self.pins.update(|p| toggle_pin(p, id));
        write_ids(PINS_KEY, self.pins.get_untracked().into_iter().map(|p| p.0));
    }

    pub fn toggle_over(&self) {
        self.over.update(|o| *o = !*o);
        write(OVER_KEY, if self.over.get_untracked() { "1" } else { "0" });
    }
}

impl Terms {
    fn in_split(&self) -> bool {
        !self.phone.get()
            && self.active.get().is_some()
            && self.bench.with(Workbench::pane_count) > 1
    }

    pub fn commands_shown(&self) -> bool {
        if self.in_split() {
            self.commands.in_split.get()
        } else {
            self.commands.open.get()
        }
    }

    pub fn show_commands(&self, open: bool) {
        if untrack(|| self.in_split()) {
            self.commands.in_split.set(open);
        } else {
            self.commands.open.set(open);
            // On a phone it is a sheet over everything: not kept.
            if !self.phone.get_untracked() {
                write(OPEN_KEY, if open { "1" } else { "0" });
            }
        }
        if !open {
            self.focus_active();
        }
    }

    pub fn toggle_commands(&self) {
        self.show_commands(!untrack(|| self.commands_shown()));
    }
}

fn target(ev: &web_sys::Event) -> Option<web_sys::Element> {
    ev.target()?.dyn_into().ok()
}

/// For as long as the page is open: the next split starts without the
/// panel, and a click beside it or Escape closes it.
pub(crate) fn watch(ctx: Ctx) {
    let terms = ctx.terms;
    Effect::new(move || {
        if terms.bench.with(Workbench::pane_count) < 2 {
            terms.commands.in_split.set(false);
        }
    });
    let lies_over = move || {
        ctx.screen.get_untracked() == Screen::Vault
            && !terms.phone.get_untracked()
            && terms.commands.over.get_untracked()
            && untrack(|| terms.commands_shown())
            && ctx.dialogs.with_untracked(Vec::is_empty)
            && ctx.menu.with_untracked(Option::is_none)
    };
    let pressed = Closure::<dyn Fn(web_sys::Event)>::new(move |ev: web_sys::Event| {
        // The tabs, panes and status bar; its own button toggles it.
        let beside = target(&ev).is_some_and(|e| {
            let within = |sel: &str| e.closest(sel).ok().flatten().is_some();
            within(".work, .tabrow, .statusbar") && !within("aside.snippets, .snippets-toggle")
        });
        if beside && lies_over() {
            terms.show_commands(false);
        }
    });
    let escape =
        Closure::<dyn Fn(web_sys::KeyboardEvent)>::new(move |ev: web_sys::KeyboardEvent| {
            let bare = !(ev.ctrl_key() || ev.alt_key() || ev.meta_key() || ev.shift_key());
            if ev.key() != "Escape"
                || !bare
                || ctx.screen.get_untracked() != Screen::Vault
                || !ctx.dialogs.with_untracked(Vec::is_empty)
                || ctx.menu.with_untracked(Option::is_some)
                || !untrack(|| terms.commands_shown())
            {
                return;
            }
            let over = lies_over();
            let inside =
                target(&ev).is_some_and(|e| e.closest("aside.snippets").ok().flatten().is_some());
            if !over && !inside {
                return;
            }
            // The search first, then the panel when it lies over the
            // terminals; beside them the keyboard goes back to them.
            if terms.commands.query.with_untracked(|q| !q.is_empty()) {
                terms.commands.query.set(String::new());
            } else if over {
                terms.show_commands(false);
            } else {
                terms.focus_active();
            }
            ev.prevent_default();
            ev.stop_propagation();
        });
    if let Some(w) = web_sys::window() {
        // Before the terminal, which would send Escape to the host.
        let _ = w.add_event_listener_with_callback_and_bool(
            "pointerdown",
            pressed.as_ref().unchecked_ref(),
            true,
        );
        let _ = w.add_event_listener_with_callback_and_bool(
            "keydown",
            escape.as_ref().unchecked_ref(),
            true,
        );
    }
    pressed.forget();
    escape.forget();
}
