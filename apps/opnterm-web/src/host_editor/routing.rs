// SPDX-License-Identifier: GPL-3.0-or-later
//! The Routing section: where SSH is opened from, jump hosts, the network
//! and a proxy command.

use super::Props;
use super::controls::{Choice, note, select_ctl};
use super::form::route_value;
use crate::modal::segments;
use leptos::prelude::*;
use opnterm_web_core::core::model::WorkspaceKind;
use opnterm_web_core::editing::jump_targets;
use opnterm_web_core::host_editor::RowId;

pub(super) fn control(id: RowId, p: Props) -> AnyView {
    match id {
        RowId::OpenSshFrom => open_ssh_from(p).into_any(),
        RowId::JumpHosts => jump_hosts(p).into_any(),
        RowId::Network => network(p).into_any(),
        RowId::ProxyCommand => proxy_command(p).into_any(),
        _ => ().into_any(),
    }
}

/// Automatic, This device or Through a server. Only in a server workspace.
fn open_ssh_from(p: Props) -> impl IntoView {
    let (env, f, about) = (p.env, p.form, p.about);
    let server = env
        .ctx
        .with_ws(|w| matches!(w.workspace_ref().kind, WorkspaceKind::Server { .. }))
        .unwrap_or(false);
    let c = Choice::new(f.route, |e| {
        (route_value(e.route.value).into(), e.route.source)
    });
    let selected = move || {
        if about.about.with(|a| a.automatic) {
            0
        } else if c.value(env) == "server" {
            2
        } else {
            1
        }
    };
    let tip = (!server).then_some("Needs a server");
    view! {
        <div class="field he-seg">
            <span class="caption sr-only">"Connect from"</span>
            <div class="segments" role="radiogroup" aria-label="Connect from">
                {["Automatic", "This device", "Through a server"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| {
                        view! {
                            <button
                                type="button"
                                class="segment"
                                class:current=move || selected() == i
                                role="radio"
                                aria-checked=move || (selected() == i).to_string()
                                disabled=!server
                                title=tip
                                on:click=move |_| {
                                    about.about.update(|a| a.automatic = i == 0);
                                    match i {
                                        1 => f.route.set("direct".into()),
                                        2 => f.route.set("server".into()),
                                        _ => {}
                                    }
                                }
                            >
                                {label}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
            {if server {
                note(env, c, Callback::new(move |()| f.route.set("inherit".into()))).into_any()
            } else {
                view! { <span class="caption">"(Needs a server)"</span> }.into_any()
            }}
        </div>
    }
}

fn jump_hosts(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let me = env.kind.is_host().then_some(p.host_id);
    let ctx = env.ctx;
    let options = move || {
        let mut v = vec![("direct".to_string(), "Direct connection".to_string())];
        let targets = ctx
            .with_ws_tracked(|w| jump_targets(w, me))
            .unwrap_or_default();
        v.extend(targets.into_iter().map(|(id, t)| (id.0.to_string(), t)));
        v
    };
    let c = Choice::new(f.jump, |e| {
        (
            match e.jump_host.value {
                None => "direct".to_string(),
                Some(id) => id.0.to_string(),
            },
            e.jump_host.source,
        )
    });
    view! {
        <div class="he-stack">
            {select_ctl(env, "Connect through", c, options, None)}
            {env.kind.is_host().then(|| crate::about::then_through_row(ctx, p.about, p.host_id, p.has_first))}
        </div>
    }
}

fn network(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let ctx = env.ctx;
    let options = move || {
        let mut v = vec![("none".to_string(), "None".to_string())];
        let mut nets = ctx
            .with_ws_tracked(|w| {
                w.networks
                    .iter()
                    .map(|n| (n.id.0.to_string(), n.name.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        nets.sort_by_key(|(_, n)| n.to_lowercase());
        v.extend(nets);
        v
    };
    let c = Choice::new(f.network, |e| {
        (
            match e.network.value {
                None => "none".to_string(),
                Some(id) => id.0.to_string(),
            },
            e.network.source,
        )
    });
    select_ctl(env, "Network", c, options, None)
}

fn proxy_command(p: Props) -> impl IntoView {
    let (env, f) = (p.env, p.form);
    let inherited = move || {
        env.eff(|e| {
            let text = e
                .proxy_command
                .value
                .clone()
                .unwrap_or_else(|| "none".to_string());
            format!("{text}, {}", env.from(e.proxy_command.source))
        })
        .unwrap_or_default()
    };
    view! {
        <div class="he-stack">
            {segments(
                "Proxy command",
                f.proxy_mode,
                || vec![
                    ("inherit".to_string(), "Use inherited".to_string()),
                    ("none".to_string(), "None".to_string()),
                    ("command".to_string(), "Command".to_string()),
                ],
                &[],
                None,
                None,
            )}
            <Show when=move || f.proxy_mode.get() == "inherit">
                <span class="caption">{inherited}</span>
            </Show>
            <Show when=move || f.proxy_mode.get() == "command">
                <label class="bare">
                    <span class="sr-only">"Command"</span>
                    <input
                        type="text"
                        class="mono-input"
                        autocomplete="off"
                        spellcheck="false"
                        prop:value=move || f.proxy_text.get()
                        on:input=move |ev| f.proxy_text.set(event_target_value(&ev))
                    />
                </label>
                <span class="caption">
                    "%h is the address, %p the port and %r the user name. A command runs only \
                     after you approve it."
                </span>
            </Show>
        </div>
    }
}
