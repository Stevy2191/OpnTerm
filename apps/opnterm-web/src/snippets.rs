// SPDX-License-Identifier: GPL-3.0-or-later
//! The snippets panel beside the sessions (phase W6), as in the apps: a
//! "Send to" switch (this tab, the tabs picked with Ctrl-click or
//! Cmd-click, all tabs) and a card per snippet of the tab's workspace.
//! Sending asks for `{variables}` first and before reaching more than one
//! tab; each line is typed followed by Enter. Snippets are edited in
//! Hosts > Snippets.

use std::collections::BTreeMap;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::model::Snippet;
use opnterm_web_core::core::snippets::{
    SendTarget, placeholders, plan_send, preview_lines, render, send_summary, to_wire,
};

use crate::app::Ctx;
use crate::terminal::Terms;

/// How long a "Sent to ..." note stays.
const TOAST_MS: u64 = 4000;

#[component]
pub fn SnippetsPanel() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let target = RwSignal::new(SendTarget::ThisTab);
    let show_all = RwSignal::new(false);
    let asking: RwSignal<Option<(Snippet, Vec<String>)>> = RwSignal::new(None);
    let values: RwSignal<BTreeMap<String, String>> = RwSignal::new(BTreeMap::new());
    let toast: RwSignal<Option<(u32, String)>> = RwSignal::new(None);
    let toasts = StoredValue::new(0u32);

    // The focused tab's workspace and highlighting profile.
    let context = move || {
        let id = terms.active.get()?;
        let ws = terms
            .tabs
            .with(|t| t.iter().find(|t| t.id == id).map(|t| t.workspace))?;
        let profile = terms
            .styling
            .with(|s| s.get(&id).and_then(|s| s.profile.clone()));
        Some((ws, profile))
    };
    let all_snippets = move || {
        let Some((ws, _)) = context() else {
            return Vec::new();
        };
        ctx.rev.track();
        ctx.with_workspace(ws, |w| w.snippets.clone())
            .unwrap_or_default()
    };
    let shown = move || {
        let profile = context().and_then(|c| c.1);
        let everything = show_all.get();
        all_snippets()
            .into_iter()
            .filter(|s| everything || s.profile.is_none() || s.profile == profile)
            .collect::<Vec<_>>()
    };
    // Snippets kept for other device types.
    let hidden = move || {
        let profile = context().and_then(|c| c.1);
        all_snippets()
            .iter()
            .filter(|s| s.profile.is_some() && s.profile != profile)
            .count()
    };
    let picked = move || terms.bench.with(|b| b.selected().len());
    // Nothing picked any more: back to this tab.
    Effect::new(move || {
        if picked() == 0 && target.get_untracked() == SendTarget::Selected {
            target.set(SendTarget::ThisTab);
        }
    });

    let say = move |text: String| {
        let n = toasts.get_value() + 1;
        toasts.set_value(n);
        toast.set(Some((n, text)));
        set_timeout(
            move || {
                if toast.get_untracked().is_some_and(|(m, _)| m == n) {
                    toast.set(None);
                }
            },
            std::time::Duration::from_millis(TOAST_MS),
        );
    };
    let deliver = move |name: String, text: String| {
        let plan = terms.bench.with_untracked(|b| {
            plan_send(b, target.get_untracked(), &|t| {
                terms.has_session(t.0 as u32)
            })
        });
        if plan.send_to.is_empty() {
            say(match target.get_untracked() {
                SendTarget::ThisTab => "This tab is not a connected terminal.".into(),
                _ => "No connected terminal to send to.".into(),
            });
            return;
        }
        if plan.needs_confirm
            && !browser::confirm(&format!(
                "Send \u{201c}{name}\u{201d} to {} tabs?\n\nEach tab receives the commands \
                 as if you typed them.",
                plan.send_to.len()
            ))
        {
            return;
        }
        let bytes = to_wire(&text);
        let sent = plan
            .send_to
            .iter()
            .filter(|t| terms.send_to(t.0 as u32, &bytes))
            .count();
        say(send_summary(sent, plan.skipped_disconnected));
    };
    let send = move |s: Snippet| {
        let vars = placeholders(&s.body);
        if vars.is_empty() {
            if let Ok(text) = render(&s.body, &BTreeMap::new()) {
                deliver(s.name, text);
            }
            return;
        }
        values.set(vars.iter().map(|v| (v.clone(), String::new())).collect());
        asking.set(Some((s, vars)));
    };
    let segment = move |t: SendTarget, label: &'static str| {
        let text = move || match t {
            SendTarget::Selected => format!("{label} ({})", picked()),
            _ => label.to_string(),
        };
        view! {
            <button
                type="button"
                class="seg"
                class:current=move || target.get() == t
                disabled=move || t == SendTarget::Selected && picked() == 0
                on:click=move |_| target.set(t)
            >
                {text}
            </button>
        }
    };

    view! {
        <aside class="snippets card" aria-label="Snippets">
            <h3>"Snippets"</h3>
            <div class="small muted">"Send to"</div>
            <div class="segs" role="group" aria-label="Send to">
                {segment(SendTarget::ThisTab, "This tab")}
                {segment(SendTarget::Selected, "Picked")}
                {segment(SendTarget::All, "All tabs")}
            </div>
            <p class="muted small hint">"Ctrl-click (Cmd-click) tabs to pick them."</p>
            {move || {
                asking
                    .get()
                    .map(|(s, vars)| {
                        let name = s.name.clone();
                        let body = s.body.clone();
                        view! {
                            <form
                                class="vars"
                                on:submit=move |ev| {
                                    ev.prevent_default();
                                    if let Ok(text) = render(&body, &values.get_untracked()) {
                                        asking.set(None);
                                        deliver(name.clone(), text);
                                    }
                                }
                            >
                                <strong>{s.name.clone()}</strong>
                                {vars
                                    .into_iter()
                                    .map(|v| {
                                        let (k1, k2) = (v.clone(), v.clone());
                                        view! {
                                            <label>
                                                {v}
                                                <input
                                                    prop:value=move || {
                                                        values.with(|m| m.get(&k1).cloned().unwrap_or_default())
                                                    }
                                                    on:input=move |ev| {
                                                        let val = event_target_value(&ev);
                                                        values.update(|m| {
                                                            m.insert(k2.clone(), val);
                                                        });
                                                    }
                                                />
                                            </label>
                                        }
                                    })
                                    .collect_view()}
                                <div class="actions">
                                    <button type="submit">"Send"</button>
                                    <button type="button" class="secondary" on:click=move |_| asking.set(None)>
                                        "Cancel"
                                    </button>
                                </div>
                            </form>
                        }
                    })
            }}
            <ul class="cards">
                <For
                    each=shown
                    key=|s| (s.id, s.name.clone(), s.body.clone())
                    children=move |s| {
                        let preview = preview_lines(&s.body, 2).join("\n");
                        let one = s.clone();
                        view! {
                            <li class="snippet">
                                <div class="snippet-head">
                                    <span class="name">{s.name.clone()}</span>
                                    <button class="secondary" on:click=move |_| send(one.clone())>
                                        "Send"
                                    </button>
                                </div>
                                <pre class="mono small">{preview}</pre>
                            </li>
                        }
                    }
                />
            </ul>
            <Show when=move || shown().is_empty()>
                <p class="muted small">
                    {move || {
                        if context().is_none() {
                            "Open a session to send snippets."
                        } else {
                            "No snippets here yet. Add them in Hosts > Snippets."
                        }
                    }}
                </p>
            </Show>
            <Show when=move || { hidden() > 0 }>
                <label class="check small">
                    <input
                        type="checkbox"
                        prop:checked=move || show_all.get()
                        on:change=move |ev| show_all.set(event_target_checked(&ev))
                    />
                    {move || format!("Show all ({} for other devices)", hidden())}
                </label>
            </Show>
            <Show when=move || toast.get().is_some()>
                <p class="note small" role="status">{move || toast.get().map(|t| t.1)}</p>
            </Show>
        </aside>
    }
}
