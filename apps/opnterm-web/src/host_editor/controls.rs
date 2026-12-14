// SPDX-License-Identifier: GPL-3.0-or-later
//! Controls of the host editor, the folder editor and the workspace's Host
//! defaults: every inheritable setting shows what it resolves to with
//! "from X" beside it, and "Use inherited" puts it back. Nothing writes an
//! override until a value is picked.
//!
//! A setting is a `RwSignal<String>` holding "inherit" or the choice made;
//! a [`Choice`] says how to read what it resolves to above.

use super::Kind;
use crate::app::Ctx;
use leptos::prelude::*;
use opnterm_web_core::core::inherit::{EffectiveSettings, Source};
use opnterm_web_core::core::model::Folder;
use opnterm_web_core::editing::{Layer, effective_above};
use opnterm_web_core::host_editor::from_text;

/// What a layer resolves to with nothing set on it, and the folders (for
/// "from X").
pub(crate) type Above = Option<(EffectiveSettings, Vec<Folder>)>;

/// The word an own value is called here.
fn own_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Host { .. } => "set on this host",
        Kind::Folder { .. } => "set on this folder",
        Kind::Workspace => "set in Host defaults",
    }
}

/// Where a form's inheritance comes from: the layer and what it resolves to.
#[derive(Clone, Copy)]
pub(crate) struct Env {
    pub ctx: Ctx,
    pub kind: Kind,
    pub above: Memo<Above>,
}

impl Env {
    pub fn new(ctx: Ctx, kind: Kind, layer: Signal<Layer>) -> Self {
        let above = Memo::new(move |_| {
            let at = layer.get();
            ctx.with_ws_tracked(|w| (effective_above(w, at), w.folders.clone()))
        });
        Env { ctx, kind, above }
    }

    /// What the setting resolves to above this layer.
    pub fn eff<R>(&self, f: impl FnOnce(&EffectiveSettings) -> R) -> Option<R> {
        self.above.with(|a| a.as_ref().map(|(e, _)| f(e)))
    }

    /// "from Lab", "from Host defaults" or "from app default".
    pub fn from(&self, source: Source) -> String {
        self.above.with(|a| match a {
            Some((_, folders)) => from_text(&source, folders),
            None => String::new(),
        })
    }

    pub fn own(&self) -> &'static str {
        own_label(self.kind)
    }
}

/// A setting that can inherit: its signal and how to read what it resolves
/// to above (its value as the signal's text, and where it comes from).
#[derive(Clone, Copy)]
pub(crate) struct Choice {
    pub sig: RwSignal<String>,
    pub pick: fn(&EffectiveSettings) -> (String, Source),
}

impl Choice {
    pub fn new(sig: RwSignal<String>, pick: fn(&EffectiveSettings) -> (String, Source)) -> Self {
        Choice { sig, pick }
    }

    pub fn is_own(&self) -> bool {
        self.sig.get() != "inherit"
    }

    /// The value in force: the choice, or what it inherits.
    pub fn value(&self, env: Env) -> String {
        let v = self.sig.get();
        if v == "inherit" {
            env.eff(|e| (self.pick)(e).0).unwrap_or_default()
        } else {
            v
        }
    }

    /// What it inherits, without tracking.
    pub fn inherited(&self, env: Env) -> String {
        env.above
            .with_untracked(|a| a.as_ref().map(|(e, _)| (self.pick)(e).0))
            .unwrap_or_default()
    }

    /// The value in force, without tracking.
    pub fn value_untracked(&self, env: Env) -> String {
        let v = self.sig.get_untracked();
        if v == "inherit" {
            env.above
                .with_untracked(|a| a.as_ref().map(|(e, _)| (self.pick)(e).0))
                .unwrap_or_default()
        } else {
            v
        }
    }
}

/// "on" or "off".
pub(crate) fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.to_string()
}

/// "from X", or "set on this host" with "Use inherited".
pub(crate) fn note(env: Env, c: Choice, reset: Callback<()>) -> impl IntoView {
    let own = env.own();
    view! {
        {move || {
            if c.is_own() {
                view! {
                    <span class="caption he-note">
                        {own}
                        " "
                        <button
                            type="button"
                            class="link use-inherited"
                            on:click=move |_| reset.run(())
                        >
                            "Use inherited"
                        </button>
                    </span>
                }
                    .into_any()
            } else {
                let text = env.eff(|e| env.from((c.pick)(e).1)).unwrap_or_default();
                view! { <span class="caption he-note">{text}</span> }.into_any()
            }
        }}
    }
}

fn reset_to_inherit(c: Choice) -> Callback<()> {
    Callback::new(move |()| c.sig.set("inherit".into()))
}

/// An on/off switch for an inheritable flag. `pick` is called with the
/// new value ("on" or "off") instead of setting it, when given.
pub(crate) fn switch_ctl(
    env: Env,
    label: &'static str,
    c: Choice,
    enabled: Signal<bool>,
    pick: Option<Callback<String>>,
) -> impl IntoView {
    let on = move || c.value(env) == "on";
    view! {
        <div class="he-line">
            <input
                type="checkbox"
                role="switch"
                class="switch"
                aria-label=label
                prop:checked=on
                prop:disabled=move || !enabled.get()
                on:change=move |_| {
                    let next = on_off(!on());
                    match pick {
                        Some(p) => p.run(next),
                        None => c.sig.set(next),
                    }
                }
            />
            {note(env, c, reset_to_inherit(c))}
        </div>
    }
}

/// A compact dropdown for an inheritable choice. `options` are
/// `(value, label)` and include what the setting resolves to; the last item
/// is "Use inherited". `pick` is called with the new value (or "inherit").
pub(crate) fn select_ctl(
    env: Env,
    label: &'static str,
    c: Choice,
    options: impl Fn() -> Vec<(String, String)> + Send + Sync + 'static,
    pick: Option<Callback<String>>,
) -> impl IntoView {
    view! {
        <div class="he-line">
            <label class="bare">
                <span class="sr-only">{label}</span>
                <select
                    prop:value=move || c.value(env)
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        let v = if v == USE_INHERITED { "inherit".to_string() } else { v };
                        match pick {
                            Some(p) => p.run(v),
                            None => c.sig.set(v),
                        }
                    }
                >
                    {move || {
                        let current = c.value(env);
                        let mut v: Vec<_> = options()
                            .into_iter()
                            .map(|(val, text)| {
                                let selected = val == current;
                                view! { <option value=val selected=selected>{text}</option> }
                                    .into_any()
                            })
                            .collect();
                        v.push(
                            view! { <option value=USE_INHERITED>"Use inherited"</option> }
                                .into_any(),
                        );
                        v
                    }}
                </select>
            </label>
            {note(env, c, reset_to_inherit(c))}
        </div>
    }
}

/// The last item of a dropdown.
const USE_INHERITED: &str = "__inherit";

/// A segmented choice with two or three long options. `caption` is the
/// row's label (read by assistive technology and the tests).
pub(crate) fn seg_ctl(
    env: Env,
    caption: &'static str,
    c: Choice,
    options: &'static [(&'static str, &'static str)],
    enabled: Signal<bool>,
) -> impl IntoView {
    view! {
        <div class="field he-seg">
            <span class="caption sr-only">{caption}</span>
            <div class="segments" role="radiogroup" aria-label=caption>
                {options
                    .iter()
                    .map(|(v, label)| {
                        let v = *v;
                        view! {
                            <button
                                type="button"
                                class="segment"
                                class:current=move || c.value(env) == v
                                role="radio"
                                aria-checked=move || (c.value(env) == v).to_string()
                                disabled=move || !enabled.get()
                                on:click=move |_| c.sig.set(v.to_string())
                            >
                                {*label}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
            {note(env, c, reset_to_inherit(c))}
        </div>
    }
}

/// A text field for an inheritable number: empty inherits, and the
/// placeholder says what it inherits.
pub(crate) fn number_ctl(
    env: Env,
    label: &'static str,
    sig: RwSignal<String>,
    pick: fn(&EffectiveSettings) -> (String, Source),
    unit: &'static str,
) -> impl IntoView {
    let own = env.own();
    // Only the note reads `Choice`, which tracks the signal's text.
    let empty = move || sig.with(|t| t.trim().is_empty());
    view! {
        <div class="he-line">
            <label class="bare">
                <span class="sr-only">{label}</span>
                <input
                    type="text"
                    inputmode="decimal"
                    class="mono-input he-num"
                    autocomplete="off"
                    placeholder=move || env.eff(|e| pick(e).0).unwrap_or_default()
                    prop:value=move || sig.get()
                    on:input=move |ev| sig.set(event_target_value(&ev))
                />
            </label>
            {(!unit.is_empty()).then(|| view! { <span class="caption">{unit}</span> })}
            {move || {
                if empty() {
                    let text = env.eff(|e| env.from(pick(e).1)).unwrap_or_default();
                    view! { <span class="caption he-note">{text}</span> }.into_any()
                } else {
                    view! {
                        <span class="caption he-note">
                            {own}
                            " "
                            <button
                                type="button"
                                class="link use-inherited"
                                on:click=move |_| sig.set(String::new())
                            >
                                "Use inherited"
                            </button>
                        </span>
                    }
                        .into_any()
                }
            }}
        </div>
    }
}

/// A removable chip: `text` and a ×.
pub(crate) fn chip(
    text: String,
    mono: bool,
    label: String,
    remove: impl Fn() + 'static,
) -> impl IntoView {
    view! {
        <span class="chip" class:mono=mono>
            {text}
            <button type="button" class="chip-x" aria-label=label on:click=move |_| remove()>
                "\u{d7}"
            </button>
        </span>
    }
}
