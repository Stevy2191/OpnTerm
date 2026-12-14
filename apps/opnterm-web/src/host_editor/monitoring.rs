// SPDX-License-Identifier: GPL-3.0-or-later
//! The Monitoring section: metrics, how often the status is checked, the
//! main disk, ignored mounts, watched paths and the alerts.

use super::controls::{Choice, chip, note, on_off, switch_ctl};
use super::{Props, adder};
use crate::modal::{Ask, ask_then};
use leptos::prelude::*;
use opnterm_web_core::core::model::{Inheritable, ServerSessions};
use opnterm_web_core::host_editor::RowId;

/// The intervals offered, in seconds.
const STATUS_SECS: [u32; 5] = [30, 60, 300, 900, 3600];

fn interval_label(secs: u32) -> String {
    match secs {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

pub(super) fn control(id: RowId, p: Props) -> AnyView {
    let (env, f) = (p.env, p.form);
    let on = Signal::stored(true);
    match id {
        RowId::Metrics => metrics(p).into_any(),
        RowId::StatusChecks => status(p).into_any(),
        RowId::MainDisk => main_disk(p).into_any(),
        RowId::IgnoreMounts => ignore(p).into_any(),
        RowId::WatchPaths => watch(p).into_any(),
        RowId::ContainerAlerts => switch_ctl(
            env,
            "Container alerts",
            Choice::new(f.container_alerts, |e| {
                (on_off(e.container_alerts.value), e.container_alerts.source)
            }),
            on,
            None,
        )
        .into_any(),
        RowId::JobAlerts => switch_ctl(
            env,
            "Scheduled job alerts",
            Choice::new(f.job_alerts, |e| {
                (on_off(e.job_alerts.value), e.job_alerts.source)
            }),
            on,
            None,
        )
        .into_any(),
        _ => ().into_any(),
    }
}

fn server_choice(p: Props) -> Choice {
    Choice::new(p.form.server, |e| {
        (
            super::form::server_value(e.server_sessions.value).into(),
            e.server_sessions.source,
        )
    })
}

/// Collect metrics. Metrics need the credential kept on the server, which
/// is offered in the same step, with the usual question.
fn metrics(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let own = env.kind.is_host();
    let ctx = env.ctx;
    let c = Choice::new(f.metrics, |e| (on_off(e.metrics.value), e.metrics.source));
    let server = server_choice(p);
    let stored = move || {
        super::form::server_of(&server.value_untracked(env))
            == Inheritable::Value(ServerSessions::Stored)
    };
    let pick = Callback::new(move |next: String| {
        f.metrics.set(next.clone());
        let now_on = c.value_untracked(env) == "on";
        if !now_on || stored() {
            return;
        }
        match ServerSessions::Stored.confirmation(!own) {
            Some((title, body, action)) => ask_then(
                Ask::new(
                    "Collect metrics needs the credential kept on the server",
                    &format!("{title}\n\n{body}"),
                    action,
                    false,
                ),
                move || f.server.set("stored".into()),
            ),
            None => f.server.set("stored".into()),
        }
    });
    // An admin turned monitoring off on this server (#83).
    let monitoring_off = move || matches!(ctx.server.get(), crate::text::ServerState::Ready(i) if i.monitoring == Some(false));
    let text = move || {
        let on = c.value(env) == "on";
        let kept = server.value(env) == "stored";
        if on && monitoring_off() {
            return "Monitoring is off on this server, so it does not check hosts. Ask the \
                    server's admin to turn it on (Settings, Features)."
                .to_string();
        }
        match (on, kept) {
            (true, true) => "The server checks this host and shows its status, CPU, memory, \
                             disk and Docker on the Dashboard. It gets the credential when you \
                             next connect, so connect once after saving."
                .to_string(),
            (true, false) => "Not checked yet: the server can only check a host whose \
                              credential it keeps (Server sessions: Credential kept on the \
                              server)."
                .to_string(),
            (false, _) => "Off: the server does not check this host for the Dashboard.".to_string(),
        }
    };
    view! {
        <div class="he-stack">
            {switch_ctl(env, "Collect metrics", c, Signal::stored(true), Some(pick))}
            <span class="caption">{text}</span>
        </div>
    }
}

fn status(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let c = Choice::new(f.status, |e| {
        (
            match e.status_check_secs.value {
                None => "off".to_string(),
                Some(n) => n.to_string(),
            },
            e.status_check_secs.source,
        )
    });
    let on = move || c.value(env) != "off";
    let toggle = move |_| {
        if on() {
            f.status.set("off".into());
        } else {
            // Back on at what it inherits, or every minute.
            let inherited = env
                .eff(|e| e.status_check_secs.value)
                .flatten()
                .unwrap_or(60);
            f.status.set(inherited.to_string());
        }
    };
    let options = move || {
        let now = c.value(env).parse::<u32>().ok();
        let mut v: Vec<u32> = STATUS_SECS.to_vec();
        if let Some(n) = now
            && !v.contains(&n)
        {
            v.push(n);
            v.sort_unstable();
        }
        v.into_iter()
            .map(|s| {
                let selected = now == Some(s);
                view! { <option value=s.to_string() selected=selected>{interval_label(s)}</option> }
            })
            .collect_view()
    };
    view! {
        <div class="he-line">
            <input
                type="checkbox"
                role="switch"
                class="switch"
                aria-label="Status checks"
                prop:checked=on
                on:change=toggle
            />
            <span class="caption">{move || if on() { "every" } else { "off" }}</span>
            <Show when=on>
                <label class="bare">
                    <span class="sr-only">"Check every"</span>
                    <select
                        class="he-interval"
                        prop:value=move || c.value(env)
                        on:change=move |ev| f.status.set(event_target_value(&ev))
                    >
                        {options}
                    </select>
                </label>
            </Show>
            {note(env, c, Callback::new(move |()| f.status.set("inherit".into())))}
        </div>
    }
}

fn main_disk(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let own = env.own();
    let is_own = move || !f.main_mount.with(|t| t.trim().is_empty()) || f.main_none.get();
    let from = move || {
        env.eff(|e| env.from(e.main_mount.source))
            .unwrap_or_default()
    };
    view! {
        <div class="he-line">
            <label class="bare">
                <span class="sr-only">"Main disk"</span>
                <input
                    type="text"
                    class="mono-input he-wide"
                    autocomplete="off"
                    spellcheck="false"
                    placeholder=move || {
                        env.eff(|e| e.main_mount.value.clone())
                            .flatten()
                            .unwrap_or_else(|| "/ or the fullest mount".to_string())
                    }
                    prop:value=move || f.main_mount.get()
                    on:input=move |ev| f.main_mount.set(event_target_value(&ev))
                />
            </label>
            {move || if is_own() {
                view! {
                    <span class="caption he-note">
                        {own}
                        " "
                        <button
                            type="button"
                            class="link use-inherited"
                            on:click=move |_| {
                                f.main_mount.set(String::new());
                                f.main_none.set(false);
                            }
                        >
                            "Use inherited"
                        </button>
                    </span>
                }
                    .into_any()
            } else {
                view! { <span class="caption he-note">{from()}</span> }.into_any()
            }}
        </div>
    }
}

fn ignore(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let own = env.own();
    let is_own = move || matches!(f.ignore.get(), Inheritable::Value(_));
    // What is shown: the list set here, or what is inherited.
    let list = move || match f.ignore.get() {
        Inheritable::Value(v) => v,
        Inheritable::Inherit => env
            .eff(|e| e.ignore_mounts.value.clone())
            .unwrap_or_default(),
    };
    let chips = move || {
        list()
            .into_iter()
            .enumerate()
            .map(|(i, m)| {
                chip(m.clone(), true, format!("Stop ignoring {m}"), move || {
                    let mut l = list();
                    if i < l.len() {
                        l.remove(i);
                    }
                    f.ignore.set(Inheritable::Value(l));
                })
            })
            .collect_view()
    };
    let add = Callback::new(move |text: String| {
        let t = text.trim().to_string();
        if t.is_empty() {
            return;
        }
        let mut l = list();
        if !l.contains(&t) {
            l.push(t);
        }
        f.ignore.set(Inheritable::Value(l));
        f.ignore_input.set(String::new());
    });
    let from = move || {
        env.eff(|e| env.from(e.ignore_mounts.source))
            .unwrap_or_default()
    };
    view! {
        <div class="he-stack">
            <div class="chips">{chips}</div>
            {adder("Ignore mounts", "/rom or squashfs", "+ Mount or filesystem type", f.ignore_input, add)}
            {move || if is_own() {
                view! {
                    <span class="caption he-note">
                        {own}
                        " "
                        <button
                            type="button"
                            class="link use-inherited"
                            on:click=move |_| f.ignore.set(Inheritable::Inherit)
                        >
                            "Use inherited"
                        </button>
                    </span>
                }
                    .into_any()
            } else {
                view! { <span class="caption he-note">{from()}</span> }.into_any()
            }}
        </div>
    }
}

fn watch(p: Props) -> impl IntoView {
    let f = p.form;
    let chips = move || {
        f.watch
            .get()
            .into_iter()
            .enumerate()
            .map(|(i, path)| {
                chip(
                    path.clone(),
                    true,
                    format!("Stop watching {path}"),
                    move || {
                        f.watch.update(|l| {
                            if i < l.len() {
                                l.remove(i);
                            }
                        })
                    },
                )
            })
            .collect_view()
    };
    let add = Callback::new(move |text: String| {
        let t = text.trim().to_string();
        if t.is_empty() {
            return;
        }
        f.watch.update(|l| {
            if !l.contains(&t) {
                l.push(t);
            }
        });
        f.watch_input.set(String::new());
    });
    view! {
        <div class="he-stack">
            <div class="chips">{chips}</div>
            {adder("Also watch paths", "/srv/data", "+ Path", f.watch_input, add)}
        </div>
    }
}
