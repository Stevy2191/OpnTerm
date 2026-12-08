// SPDX-License-Identifier: GPL-3.0-or-later
//! The snippets panel beside the sessions (phase W6), as in the apps: a
//! "Send to" switch (this tab, the tabs picked with Ctrl-click or
//! Cmd-click, all tabs) and a card per snippet of the tab's workspace.
//! Sending asks for `{variables}` first and before reaching more than one
//! tab; each line is typed followed by Enter. The + makes a snippet and
//! each card's menu edits or deletes it, in the snippet dialog.

use std::collections::BTreeMap;

use leptos::prelude::*;
use opnterm_web_core::core::model::Snippet;
use opnterm_web_core::core::snippets::{
    SendTarget, placeholders, plan_send, preview_lines, render, send_summary, to_wire,
};

use crate::app::Ctx;
use crate::frame::{Menu, Target};
use crate::modal::{Ask, Dialog};
use crate::terminal::Terms;

/// How long a "Sent to ..." note stays.
const TOAST_MS: u64 = 4000;

#[component]
pub fn SnippetsPanel() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<crate::look::Look>();
    let terms = expect_context::<Terms>();
    let target = RwSignal::new(SendTarget::ThisTab);
    let show_all = RwSignal::new(false);
    let asking: RwSignal<Option<(Snippet, Vec<String>)>> = RwSignal::new(None);
    let values: RwSignal<BTreeMap<String, String>> = RwSignal::new(BTreeMap::new());
    let toast: RwSignal<Option<(u32, String)>> = RwSignal::new(None);
    let toasts = StoredValue::new(0u32);

    // The shown tab's workspace, highlighting profile and host; with the
    // page shown, the sidebar's workspace (every snippet in it).
    let context = move || {
        let Some(id) = terms.active.get() else {
            return ctx.workspace_id().map(|ws| (ws, None, None));
        };
        let (ws, host) = terms
            .tabs
            .with(|t| t.iter().find(|t| t.id == id).map(|t| (t.workspace, t.host)))?;
        let profile = terms
            .styling
            .with(|s| s.get(&id).and_then(|s| s.profile.clone()));
        Some((ws, profile, Some(host)))
    };
    // For this tab's device type and host (#103).
    let fits = move |s: &Snippet, profile: &Option<String>, host| {
        (s.profile.is_none() || s.profile == *profile) && s.fits_host(host)
    };
    let on_page = move || terms.active.get().is_none();
    let all_snippets = move || {
        let Some((ws, _, _)) = context() else {
            return Vec::new();
        };
        ctx.rev.track();
        ctx.with_workspace(ws, |w| w.snippets.clone())
            .unwrap_or_default()
    };
    let shown = move || {
        let (profile, host) = context().map(|c| (c.1, c.2)).unwrap_or_default();
        let everything = show_all.get() || on_page();
        all_snippets()
            .into_iter()
            .filter(|s| everything || fits(s, &profile, host))
            .collect::<Vec<_>>()
    };
    // Snippets kept for other device types.
    let hidden = move || {
        if on_page() {
            return 0;
        }
        let (profile, host) = context().map(|c| (c.1, c.2)).unwrap_or_default();
        all_snippets()
            .iter()
            .filter(|s| !fits(s, &profile, host))
            .count()
    };
    let picked = move || terms.bench.with(|b| b.selected().len());
    // The shown terminal's device type, beside the title (as the app's).
    let profile_label = move || {
        let id = terms.active.get()?;
        terms
            .styling
            .with(|s| s.get(&id).and_then(|s| s.label.clone()))
    };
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
        let bytes = to_wire(&text);
        let count = plan.send_to.len();
        let needs_confirm = plan.needs_confirm;
        let go = move || {
            let sent = plan
                .send_to
                .iter()
                .filter(|t| terms.send_to(t.0 as u32, &bytes))
                .count();
            say(send_summary(sent, plan.skipped_disconnected));
        };
        if needs_confirm {
            let q = Ask::new(
                &format!("Send \u{201c}{name}\u{201d} to {count} tabs?"),
                "Each tab receives the commands as if you typed them.",
                "Send",
                false,
            );
            crate::modal::ask_then(q, go);
        } else {
            go();
        }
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
                class="segment"
                class:current=move || target.get() == t
                role="radio"
                aria-checked=move || (target.get() == t).to_string()
                disabled=move || t == SendTarget::Selected && picked() == 0
                on:click=move |_| target.set(t)
            >
                {text}
            </button>
        }
    };

    view! {
        <aside class="snippets" aria-label=move || look.word("snippets")>
            <div class="snippets-head">
                <span class="section-head">{move || look.word("snippets")}</span>
                <span class="snippets-profile">{profile_label}</span>
                <span class="spacer"></span>
                <button
                    type="button"
                    class="icon-btn new-snippet"
                    title="New snippet"
                    aria-label="New snippet"
                    on:click=move |_| {
                        if let Some((ws, _, _)) = context() {
                            ctx.workspace.set(Some(ws));
                        }
                        ctx.open(Dialog::Snippet(None));
                    }
                >
                    "+"
                </button>
            </div>
            <span class="caption">"Send to"</span>
            <div
                class="segments send-to"
                role="radiogroup"
                aria-label="Send to"
                title="Ctrl-click (Cmd-click) tabs to select them"
            >
                {segment(SendTarget::ThisTab, "This tab")}
                {segment(SendTarget::Selected, "Selected")}
                {segment(SendTarget::All, "All")}
            </div>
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
                                    <button type="submit">{move || look.word("send")}</button>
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
                        // Three lines, as the app's card; "…" when there are more.
                        let mut lines = preview_lines(&s.body, 3);
                        if s.body.lines().count() > 3
                            && let Some(last) = lines.last_mut()
                        {
                            last.push_str(" \u{2026}");
                        }
                        let vars = placeholders(&s.body);
                        let asks = (!vars.is_empty()).then(|| {
                            format!(
                                "Asks for {}",
                                vars.iter().map(|v| format!("{{{v}}}")).collect::<Vec<_>>().join(", ")
                            )
                        });
                        let one = s.clone();
                        let target = Target::Snippet(s.workspace, s.id);
                        let menu_at = move |x: f64, y: f64| {
                            ctx.workspace.set(Some(s.workspace));
                            ctx.menu.set(Some(Menu { target, x, y, up: false }));
                        };
                        view! {
                            <li
                                class="snippet"
                                on:contextmenu=move |ev: web_sys::MouseEvent| {
                                    ev.prevent_default();
                                    menu_at(f64::from(ev.client_x()), f64::from(ev.client_y()));
                                }
                            >
                                <div class="snippet-head">
                                    <span class="name">{s.name.clone()}</span>
                                    <button
                                        type="button"
                                        class="icon-btn snippet-menu"
                                        title="Edit or delete"
                                        aria-label="Snippet menu"
                                        aria-haspopup="menu"
                                        on:click=move |ev: web_sys::MouseEvent| {
                                            ev.stop_propagation();
                                            menu_at(f64::from(ev.client_x()), f64::from(ev.client_y()));
                                        }
                                    >
                                        "\u{22ef}"
                                    </button>
                                    <button class="secondary snippet-send" on:click=move |_| send(one.clone())>
                                        {move || look.word("send")}
                                    </button>
                                </div>
                                <div class="snippet-body">
                                    {lines.into_iter().map(|l| view! { <div>{l}</div> }).collect_view()}
                                </div>
                                {asks.map(|a| view! { <div class="snippet-asks">{a}</div> })}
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
                            "No snippets yet. Click + to save a command you send often."
                        }
                    }}
                </p>
            </Show>
            <Show when=move || { hidden() > 0 || show_all.get() }>
                <button type="button" class="link show-all" on:click=move |_| show_all.update(|a| *a = !*a)>
                    {move || {
                        if show_all.get() {
                            "Show only this device\u{2019}s".to_string()
                        } else {
                            format!("Show all ({} for other devices or hosts)", hidden())
                        }
                    }}
                </button>
            </Show>
            <Show when=move || toast.get().is_some()>
                <p class="note snippets-toast" role="status">{move || toast.get().map(|t| t.1)}</p>
            </Show>
        </aside>
    }
}
