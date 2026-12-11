// SPDX-License-Identifier: GPL-3.0-or-later
//! A host's About (#103): the editor's About tab (tags, colour and icon,
//! Listed under, Features, notes), its sudo password, the jump hosts after
//! the first and Connect from Automatic; and the marks in the host list.

use crate::app::Ctx;
use leptos::html;
use leptos::prelude::*;
use opnterm_web_core::core::about::{
    Colour, Feature, HostAbout, HostHas, Icon, Look, RowLook, can_list_under, clean_tags,
};
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::core::model::{Host, Protocol};
use opnterm_web_core::core::secret::Secret;

/// A colour of the fixed set as CSS.
pub(crate) fn css(c: Colour) -> String {
    format!("#{:06x}", c.rgb())
}

/// An icon drawn in `colour` (CSS; empty: the text colour).
pub(crate) fn icon_svg(icon: Icon, colour: String) -> impl IntoView {
    let colour = if colour.is_empty() {
        "currentColor".to_string()
    } else {
        colour
    };
    view! {
        <svg class="ico host-ico" viewBox="0 0 16 16" aria-hidden="true">
            <path
                d=icon.svg_path()
                fill="none"
                stroke=colour
                stroke-width="1.25"
                stroke-linejoin="round"
                stroke-linecap="round"
            />
        </svg>
    }
}

/// A row's mark before its name: its icon in its colour, or a dot of its
/// colour.
pub(crate) fn mark(look: &RowLook) -> Option<AnyView> {
    match (look.icon, look.colour) {
        (Some(i), c) => Some(icon_svg(i, c.map(css).unwrap_or_default()).into_any()),
        (None, Some(c)) => Some(
            view! { <span class="host-dot" style:background=css(c) aria-hidden="true"></span> }
                .into_any(),
        ),
        (None, None) => None,
    }
}

/// A colour and an icon to choose (none first in each), for a host or a
/// folder.
pub(crate) fn look_picker(look: Signal<Look>, set: Callback<Look>) -> impl IntoView {
    let colour = move || look.with(|l| l.colour());
    let icon = move || look.with(|l| l.icon());
    let swatches = std::iter::once(None)
        .chain(Colour::ALL.map(Some))
        .map(|c| {
            let title = c.map_or("No colour", Colour::title);
            view! {
                <button
                    type="button"
                    class="swatch"
                    class:none=c.is_none()
                    class:on=move || colour() == c
                    style:background=c.map(css)
                    title=title
                    aria-label=title
                    aria-pressed=move || (colour() == c).to_string()
                    on:click=move |_| set.run(Look::new(c, icon()))
                ></button>
            }
        })
        .collect_view();
    let icons = std::iter::once(None)
        .chain(Icon::ALL.map(Some))
        .map(|i| {
            let title = i.map_or("No icon", Icon::title);
            view! {
                <button
                    type="button"
                    class="icon-pick"
                    class:on=move || icon() == i
                    title=title
                    aria-label=title
                    aria-pressed=move || (icon() == i).to_string()
                    on:click=move |_| set.run(Look::new(colour(), i))
                >
                    {move || match i {
                        Some(i) => icon_svg(i, colour().map(css).unwrap_or_default()).into_any(),
                        None => view! { <span class="muted">"\u{2205}"</span> }.into_any(),
                    }}
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="field-group">
            <span class="field-label">"Colour"</span>
            <div class="swatches" role="group" aria-label="Colour">{swatches}</div>
            <span class="field-label">"Icon"</span>
            <div class="icon-picks" role="group" aria-label="Icon">{icons}</div>
        </div>
    }
}

/// The About fields being edited.
#[derive(Clone, Copy)]
pub(crate) struct AboutForm {
    pub about: RwSignal<HostAbout>,
    tag: RwSignal<String>,
    notes: RwSignal<String>,
    /// "Files open in" (#103).
    files_path: RwSignal<String>,
    sudo: NodeRef<html::Input>,
}

impl AboutForm {
    pub fn new(about: &HostAbout) -> Self {
        AboutForm {
            about: RwSignal::new(about.clone()),
            tag: RwSignal::new(String::new()),
            notes: RwSignal::new(about.notes.clone()),
            files_path: RwSignal::new(about.files_path.clone().unwrap_or_default()),
            sudo: NodeRef::new(),
        }
    }

    fn add_typed_tag(&self) {
        let typed = self.tag.get_untracked();
        if typed.trim().is_empty() {
            return;
        }
        self.about.update(|a| {
            a.tags = clean_tags(a.tags.iter().map(String::as_str).chain(typed.split(',')));
        });
        self.tag.set(String::new());
    }

    /// What to save: the edits, a tag still being typed, and a new sudo
    /// password when one was typed.
    pub fn build(&self) -> HostAbout {
        self.add_typed_tag();
        let mut a = self.about.get_untracked();
        a.notes = self.notes.get_untracked().trim_end().to_string();
        let path = self.files_path.get_untracked().trim().to_string();
        a.files_path = (!path.is_empty() && path != "~").then_some(path);
        if let Some(pw) = self
            .sudo
            .get_untracked()
            .map(|i| i.value())
            .filter(|v| !v.is_empty())
        {
            a.sudo_password = Some(Secret::from(pw));
        }
        a
    }

    /// Empties the sudo field once saved.
    pub fn clear_secrets(&self) {
        if let Some(i) = self.sudo.try_get_untracked().flatten() {
            i.set_value("");
        }
    }
}

/// The About tab.
pub(crate) fn about_tab(
    ctx: Ctx,
    f: AboutForm,
    me: HostId,
    protocol: Signal<Protocol>,
    has: Signal<HostHas>,
) -> impl IntoView {
    let tags = move || {
        f.about
            .with(|a| a.tags.clone())
            .into_iter()
            .map(|t| {
                let gone = t.clone();
                view! {
                    <span class="chip">
                        {t.clone()}
                        <button
                            type="button"
                            class="chip-x"
                            aria-label=format!("Remove tag {t}")
                            on:click=move |_| f.about.update(|a| a.tags.retain(|x| *x != gone))
                        >
                            "\u{d7}"
                        </button>
                    </span>
                }
            })
            .collect_view()
    };
    let parents = move || {
        let mut v: Vec<(String, String)> = ctx
            .with_ws(|w| {
                w.hosts
                    .iter()
                    .filter(|h| can_list_under(me, h, &w.hosts))
                    .map(|h: &Host| (h.id.0.to_string(), h.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|(_, n)| n.to_lowercase());
        v
    };
    let parent_now = move || {
        f.about
            .with(|a| a.parent.map(|p| p.0.to_string()))
            .unwrap_or_default()
    };
    let features = Feature::ALL
        .into_iter()
        .map(|ft| {
            let possible = move || ft.possible(protocol.get());
            let on = move || f.about.with(|a| a.features.shows(ft, has.get()));
            let set = move || f.about.with(|a| a.features.get(ft).is_some());
            view! {
                <div class="feature-row">
                    <label class="switch-row">
                        <input
                            type="checkbox"
                            role="switch"
                            prop:checked=on
                            prop:disabled=move || !possible()
                            on:change=move |_| {
                                let next = !on();
                                f.about.update(|a| a.features.set(ft, Some(next)));
                            }
                        />
                        {ft.title()}
                    </label>
                    <span class="caption">
                        {move || {
                            let state = if !possible() {
                                "not over Telnet"
                            } else if set() {
                                "set here"
                            } else {
                                "automatic"
                            };
                            match ft.note() {
                                Some(n) if possible() => format!("{state}, {n}"),
                                _ => state.to_string(),
                            }
                        }}
                    </span>
                    <Show when=set>
                        <button
                            type="button"
                            class="link"
                            on:click=move |_| f.about.update(|a| a.features.set(ft, None))
                        >
                            "Automatic"
                        </button>
                    </Show>
                </div>
            }
        })
        .collect_view();
    view! {
        <div class="field-group">
            <label>
                "Tags"
                <div class="chips">{tags}</div>
                <input
                    type="text"
                    autocomplete="off"
                    placeholder="Type a tag and press Enter"
                    prop:value=move || f.tag.get()
                    on:input=move |ev| f.tag.set(event_target_value(&ev))
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if ev.key() == "Enter" || ev.key() == "," {
                            ev.prevent_default();
                            f.add_typed_tag();
                        }
                    }
                />
            </label>
        </div>
        {look_picker(Signal::derive(move || f.about.with(|a| a.look.clone())), Callback::new(move |l| f.about.update(|a| a.look = l)))}
        <div class="field-group">
            <label>
                "Listed under"
                <select
                    prop:value=parent_now
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        let p = uuid::Uuid::parse_str(&v).ok().map(HostId);
                        f.about.update(|a| a.parent = p);
                    }
                >
                    <option value="" selected=move || parent_now().is_empty()>"Its folder"</option>
                    {move || {
                        let now = parent_now();
                        parents()
                            .into_iter()
                            .map(|(v, n)| {
                                let selected = v == now;
                                view! { <option value=v selected=selected>{n}</option> }
                            })
                            .collect_view()
                    }}
                </select>
            </label>
            <p class="caption">
                "Put it under a host instead of straight in its folder, e.g. virtual machines \
                 under their hypervisor."
            </p>
        </div>
        <div class="field-group">
            <span class="field-label">"Features"</span>
            <p class="caption">
                "What the host offers. Each shows as a pill on its row, with its action; off \
                 hides them."
            </p>
            {features}
        </div>
        <label>
            "Files open in"
            <input
                type="text"
                class="mono"
                autocomplete="off"
                spellcheck="false"
                placeholder="~ (the home folder)"
                prop:value=move || f.files_path.get()
                on:input=move |ev| f.files_path.set(event_target_value(&ev))
            />
        </label>
        <p class="caption">"The folder Files shows first on this host, e.g. /var/log."</p>
        <label>
            "Terminal theme"
            <select
                id="host-terminal-theme"
                on:change=move |ev| {
                    let v = event_target_value(&ev);
                    f.about.update(|a| a.terminal_theme = (!v.is_empty()).then_some(v));
                }
            >
                <option value="" selected=move || f.about.with(|a| a.terminal_theme.is_none())>
                    "The page\u{2019}s"
                </option>
                {opnterm_web_core::look::every_choice()
                    .into_iter()
                    .map(|(k, name)| {
                        let key = k.clone();
                        view! {
                            <option
                                value=k
                                selected=move || f.about.with(|a| a.terminal_theme.as_deref() == Some(key.as_str()))
                            >
                                {name}
                            </option>
                        }
                    })
                    .collect_view()}
            </select>
        </label>
        <p class="caption">
            "This host\u{2019}s terminals use these colours, e.g. red for production."
        </p>
        <label>
            "Notes"
            <textarea
                rows="5"
                placeholder="Anything worth knowing about this host"
                prop:value=move || f.notes.get()
                on:input=move |ev| f.notes.set(event_target_value(&ev))
            ></textarea>
        </label>
    }
}

/// The sudo password (General tab, SSH).
pub(crate) fn sudo_field(f: AboutForm, protocol: Signal<Protocol>) -> impl IntoView {
    let saved = move || f.about.with(|a| a.sudo_password.is_some());
    view! {
        <Show when=move || protocol.get() == Protocol::Ssh>
            <div class="field-group">
                <label>
                    "Sudo password"
                    <span class="inline-row">
                        <input
                            type="password"
                            autocomplete="new-password"
                            node_ref=f.sudo
                            placeholder=move || {
                                if saved() { "Leave empty to keep the saved one" } else { "Sudo password" }
                            }
                        />
                        <Show when=saved>
                            <button
                                type="button"
                                class="secondary"
                                on:click=move |_| f.about.update(|a| a.sudo_password = None)
                            >
                                "Remove"
                            </button>
                        </Show>
                    </span>
                </label>
                <p class="caption">
                    "Typed into sudo prompts when \u{201c}Fill the sudo password\u{201d} is on \
                     (Terminal tab), for a host that signs in with a key. Empty: the login \
                     password."
                </p>
            </div>
        </Show>
    }
}

/// The jump hosts after the first, and Connect from Automatic (Advanced
/// tab).
pub(crate) fn route_fields(
    ctx: Ctx,
    f: AboutForm,
    me: HostId,
    has_first: Signal<bool>,
    server_on: Signal<bool>,
) -> impl IntoView {
    let name_of = move |id: HostId| {
        ctx.with_ws(|w| w.host(id).map(|h| h.name.clone()))
            .flatten()
            .unwrap_or_else(|| "a deleted host".to_string())
    };
    let hops = move || {
        f.about
            .with(|a| a.then_through.clone())
            .into_iter()
            .map(|id| {
                view! {
                    <li>
                        <span>{name_of(id)}</span>
                        <button
                            type="button"
                            class="secondary small"
                            on:click=move |_| f.about.update(|a| a.then_through.retain(|x| *x != id))
                        >
                            "Remove"
                        </button>
                    </li>
                }
            })
            .collect_view()
    };
    let choices = move || {
        let now = f.about.with(|a| a.then_through.clone());
        let mut v: Vec<(String, String)> = ctx
            .with_ws(|w| {
                w.hosts
                    .iter()
                    .filter(|h| h.protocol == Protocol::Ssh && h.id != me && !now.contains(&h.id))
                    .map(|h| (h.id.0.to_string(), h.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|(_, n)| n.to_lowercase());
        v
    };
    let shown = move || has_first.get() || f.about.with(|a| !a.then_through.is_empty());
    view! {
        <Show when=shown>
            <div class="field-group">
                <span class="field-label">"Then through (in order, after the first)"</span>
                <ul class="hops">{hops}</ul>
                <select
                    aria-label="Add a jump host after it"
                    prop:disabled=move || !has_first.get()
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        if let Ok(u) = uuid::Uuid::parse_str(&v) {
                            f.about.update(|a| a.then_through.push(HostId(u)));
                        }
                    }
                    prop:value=""
                >
                    <option value="" selected=true>"Add a jump host after it\u{2026}"</option>
                    {move || {
                        choices()
                            .into_iter()
                            .map(|(v, n)| view! { <option value=v>{n}</option> })
                            .collect_view()
                    }}
                </select>
            </div>
        </Show>
        <Show when=move || server_on.get()>
            <div class="field-group">
                <label class="switch-row">
                    <input
                        type="checkbox"
                        role="switch"
                        prop:checked=move || f.about.with(|a| a.automatic)
                        on:change=move |_| f.about.update(|a| a.automatic = !a.automatic)
                    />
                    "Connect from: Automatic"
                </label>
                <p class="caption">
                    "In the apps: connect from the device itself when it reaches the host (or its \
                     first jump host) within 1.5 s; only otherwise run the session on the server. \
                     A browser can\u{2019}t check that, so here sessions run on this tab."
                </p>
            </div>
        </Show>
    }
}
