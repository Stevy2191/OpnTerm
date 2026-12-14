// SPDX-License-Identifier: GPL-3.0-or-later
//! The Terminal section: scrollback, font size, tmux, logging, history,
//! what a drop or an exit does, the startup snippet, sudo and su, and the
//! quick actions.

use super::controls::{Choice, chip, number_ctl, on_off, seg_ctl, select_ctl, switch_ctl};
use super::form::{on_drop_value, on_exit_value};
use super::{Props, adder};
use leptos::prelude::*;
use opnterm_web_core::core::inherit::Source;
use opnterm_web_core::core::model::QuickAction;
use opnterm_web_core::host_editor::RowId;

const ON_DROP: &[(&str, &str)] = &[
    ("show", "Show Reconnect"),
    ("reconnect", "Reconnect on its own"),
];
const ON_EXIT: &[(&str, &str)] = &[
    ("close", "Close the tab"),
    ("keep", "Keep the tab (Enter reconnects)"),
];

/// The "Fill sudo" setting, shared by Connection's Sudo password row and
/// this section's mirror of it.
pub(super) fn sudo_choice(p: Props) -> Choice {
    Choice::new(p.form.sudo, |e| {
        (on_off(e.sudo_autofill.value), e.sudo_autofill.source)
    })
}

pub(super) fn control(id: RowId, p: Props) -> AnyView {
    let (env, f) = (p.env, p.form);
    let on = Signal::stored(true);
    match id {
        RowId::Scrollback => number_ctl(
            env,
            "Scrollback",
            f.scrollback,
            |e| (format!("{} lines", e.scrollback.value), e.scrollback.source),
            "lines",
        )
        .into_any(),
        RowId::FontSize => number_ctl(
            env,
            "Font size",
            f.font_size,
            |e| {
                let text = if e.font_size.source == Source::App {
                    "Skin default".to_string()
                } else {
                    format!("{} pt", e.font_size.value)
                };
                (text, e.font_size.source)
            },
            "pt",
        )
        .into_any(),
        RowId::Tmux => switch_ctl(
            env,
            "Start in tmux",
            Choice::new(f.tmux, |e| (on_off(e.tmux.value), e.tmux.source)),
            on,
            None,
        )
        .into_any(),
        RowId::LogSession => view! {
            <div class="he-stack">
                {switch_ctl(
                    env,
                    "Session logging",
                    Choice::new(f.log, |e| (on_off(e.log_session.value), e.log_session.source)),
                    on,
                    None,
                )}
                <span class="caption">
                    "The apps write the log. This page\u{2019}s terminal cannot save a file as \
                     you type, so it does not."
                </span>
            </div>
        }
        .into_any(),
        RowId::CommandHistory => switch_ctl(
            env,
            "Command history",
            Choice::new(f.history, |e| {
                (on_off(e.command_history.value), e.command_history.source)
            }),
            on,
            None,
        )
        .into_any(),
        RowId::OnDrop => seg_ctl(
            env,
            "When the connection drops",
            Choice::new(f.on_drop, |e| {
                (on_drop_value(e.on_drop.value).into(), e.on_drop.source)
            }),
            ON_DROP,
            on,
        )
        .into_any(),
        RowId::OnExit => seg_ctl(
            env,
            "When the shell exits",
            Choice::new(f.on_exit, |e| {
                (on_exit_value(e.on_exit.value).into(), e.on_exit.source)
            }),
            ON_EXIT,
            on,
        )
        .into_any(),
        RowId::StartupSnippet => startup(p).into_any(),
        RowId::FillSudo => {
            apps_only(switch_ctl(env, "Fill sudo", sudo_choice(p), on, None).into_any())
        }
        RowId::FillSu => apps_only(
            switch_ctl(
                env,
                "Fill su",
                Choice::new(f.su, |e| {
                    (on_off(e.su_autofill.value), e.su_autofill.source)
                }),
                on,
                None,
            )
            .into_any(),
        ),
        RowId::QuickActions => quick_actions(p).into_any(),
        _ => ().into_any(),
    }
}

/// A control with the note that the browser's terminal does not use it.
fn apps_only(c: AnyView) -> AnyView {
    view! {
        <div class="he-stack">
            {c} <span class="caption">{opnterm_web_core::host_editor::FILL_NEEDS_THE_APPS}</span>
        </div>
    }
    .into_any()
}

fn startup(p: Props) -> impl IntoView {
    let (ctx, me) = (p.env.ctx, p.host_id);
    let host = p.env.kind.is_host();
    let options = move || {
        let mut v = vec![("none".to_string(), "None".to_string())];
        let mut snippets = ctx
            .with_ws_tracked(|w| {
                w.snippets
                    .iter()
                    .filter(|s| s.hosts.is_empty() || (host && s.hosts.contains(&me)))
                    .map(|s| (s.id.0.to_string(), s.name.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        snippets.sort_by_key(|(_, n)| n.to_lowercase());
        v.extend(snippets);
        v
    };
    select_ctl(
        p.env,
        "Startup snippet",
        Choice::new(p.form.startup, |e| {
            (
                match e.startup_snippet.value {
                    None => "none".to_string(),
                    Some(id) => id.0.to_string(),
                },
                e.startup_snippet.source,
            )
        }),
        options,
        None,
    )
}

fn quick_actions(p: Props) -> impl IntoView {
    let f = p.form;
    let chips = move || {
        f.actions
            .get()
            .into_iter()
            .enumerate()
            .map(|(i, QuickAction { label, command })| {
                chip(
                    format!("\u{26a1} {label}  {command}"),
                    false,
                    format!("Remove {label}"),
                    move || {
                        f.actions.update(|l| {
                            if i < l.len() {
                                l.remove(i);
                            }
                        })
                    },
                )
            })
            .collect_view()
    };
    let add = Callback::new(move |command: String| {
        let label = f.action_label.get_untracked();
        let (label, command) = (label.trim().to_string(), command.trim().to_string());
        if label.is_empty() || command.is_empty() {
            return;
        }
        f.actions.update(|l| l.push(QuickAction { label, command }));
        f.action_label.set(String::new());
        f.action_command.set(String::new());
    });
    view! {
        <div class="he-stack">
            <div class="chips">{chips}</div>
            <div class="inline-row">
                <label class="bare">
                    <span class="sr-only">"Action label"</span>
                    <input
                        type="text"
                        autocomplete="off"
                        placeholder="Label"
                        prop:value=move || f.action_label.get()
                        on:input=move |ev| f.action_label.set(event_target_value(&ev))
                    />
                </label>
                {adder("Action command", "Command", "+ Action", f.action_command, add)}
            </div>
        </div>
    }
}
