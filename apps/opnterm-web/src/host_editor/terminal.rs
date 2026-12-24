// SPDX-License-Identifier: GPL-3.0-or-later
//! The Terminal section: scrollback, font size, tmux, logging, history,
//! what a drop or an exit does, the startup snippet, su, and the
//! quick actions.

use super::controls::{Choice, chip, number_ctl, on_off, seg_ctl, select_ctl, switch_ctl};
use super::form::{on_drop_value, on_exit_value};
use super::{Props, adder};
use leptos::prelude::*;
use opnterm_web_core::core::destinations::{check_config_folder, config_name_example};
use opnterm_web_core::core::inherit::Source;
use opnterm_web_core::core::model::{DEFAULT_CONFIG_NAME, QuickAction};
use opnterm_web_core::host_editor::RowId;

const ON_DROP: &[(&str, &str)] = &[
    ("show", "Show Reconnect"),
    ("reconnect", "Reconnect on its own"),
];
const ON_EXIT: &[(&str, &str)] = &[
    ("close", "Close the tab"),
    ("keep", "Keep the tab (Enter reconnects)"),
];

pub(super) fn control(id: RowId, p: Props) -> AnyView {
    let (env, f) = (p.env, p.form);
    let on = Signal::stored(true);
    match id {
        RowId::Scrollback => number_ctl(
            env,
            "Scrollback",
            f.scrollback,
            |e| (e.scrollback.value.to_string(), e.scrollback.source),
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
                    "Save terminal output",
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
            "Remember commands",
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
        RowId::SaveConfigsTo => save_configs(p).into_any(),
        RowId::FillSu => apps_only(
            switch_ctl(
                env,
                "Offer a password for su",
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

/// Save configs to (#161): a backup destination, the folder in it and the
/// file name.
fn save_configs(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let choice = Choice::new(f.configs, |e| {
        (
            match &e.config_save.value {
                None => "none".to_string(),
                Some(c) => c.destination.0.to_string(),
            },
            e.config_save.source,
        )
    });
    let options = move || {
        let mut v = vec![("none".to_string(), "Nowhere".to_string())];
        v.extend(
            env.ctx
                .with_ws_tracked(crate::destinations::choices)
                .unwrap_or_default()
                .into_iter()
                .map(|(id, label, saves)| {
                    let label = match saves {
                        true => label,
                        false => label.replace("(apps only)", "(a download here)"),
                    };
                    (id, label)
                }),
        );
        // One on another computer, set here or above.
        let own = f.config_kept.get_value();
        let above = env.eff(|e| e.config_save.value.clone()).flatten();
        for c in own.into_iter().chain(above) {
            let id = c.destination.0.to_string();
            if !v.iter().any(|(i, _)| *i == id) {
                v.push((id, format!("{} (on another computer)", c.label)));
            }
        }
        v
    };
    let pick = Callback::new(move |v: String| {
        if v != "inherit" && v != "none" {
            // What it had above is the place to start from.
            let above = untrack(|| env.eff(|e| e.config_save.value.clone()).flatten());
            // Another computer's keeps the name it was set with.
            let kept = f.config_kept.get_value();
            let label = match crate::destinations::find(env.ctx, &v) {
                Some(d) => Some(d.name),
                None => kept
                    .into_iter()
                    .chain(above.clone())
                    .find(|c| c.destination.0.to_string() == v)
                    .map(|c| c.label),
            };
            f.config_label.set(label.unwrap_or_default());
            let (folder, name) = above.map_or_else(
                || (String::new(), DEFAULT_CONFIG_NAME.to_string()),
                |c| (c.folder, c.name),
            );
            for (s, start) in [(f.config_folder, folder), (f.config_name, name)] {
                if s.with_untracked(|s| s.trim().is_empty()) {
                    s.set(start);
                }
            }
        }
        f.configs.set(v);
    });
    let own = move || f.configs.with(|v| v != "inherit" && v != "none");
    let error = |r: Result<String, String>| match r {
        Ok(_) => ().into_any(),
        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
    };
    let fields = move || {
        own().then(|| {
            view! {
                <label>
                    "Folder in it"
                    <input
                        type="text"
                        class="config-folder"
                        autocomplete="off"
                        placeholder="Switch Configs/ATS"
                        prop:value=move || f.config_folder.get()
                        on:input=move |ev| f.config_folder.set(event_target_value(&ev))
                    />
                </label>
                {move || f.config_folder.with(|t| error(check_config_folder(t)))}
                <label>
                    "File name"
                    <input
                        type="text"
                        class="config-name"
                        autocomplete="off"
                        placeholder=DEFAULT_CONFIG_NAME
                        prop:value=move || f.config_name.get()
                        on:input=move |ev| f.config_name.set(event_target_value(&ev))
                    />
                </label>
                {move || {
                    f.config_name
                        .with(|t| match config_name_example(t) {
                            Ok(n) => {
                                view! { <span class="caption">{format!("For example {n}")}</span> }
                                    .into_any()
                            }
                            e => error(e),
                        })
                }}
            }
        })
    };
    let inherited = move || {
        (!env.kind.is_many() && f.configs.with(|v| v == "inherit"))
            .then(|| env.eff(|e| e.config_save.value.clone()).flatten())
            .flatten()
            .map(|c| {
                let at = match c.folder.as_str() {
                    "" => c.name,
                    f => format!("{f}/{}", c.name),
                };
                view! { <span class="caption">{at}</span> }
            })
    };
    view! {
        <div class="he-stack save-configs">
            {select_ctl(env, "Save configs to", choice, options, Some(pick))} {inherited} {fields}
        </div>
    }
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
