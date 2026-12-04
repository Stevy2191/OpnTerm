// SPDX-License-Identifier: GPL-3.0-or-later
//! "Running on the server": this account's server sessions, with Attach
//! (a terminal tab on it) and End. Shown under the hosts once there is one.

use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::proto::server_sessions::{Kind, Running, RunningList};
use opnterm_web_core::server;
use opnterm_web_core::session::Net;

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::terminal::{Terms, attach_running};

/// How often the list refreshes while it shows.
const REFRESH_MS: u64 = 20_000;

fn net(ctx: Ctx) -> Option<Net> {
    let shared = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared()))?;
    Some(Net {
        client: Rc::new(crate::app::client()),
        shared,
    })
}

/// "3 min ago", from Unix seconds.
fn ago(then: i64) -> String {
    let now = browser::unix_ms() / 1000;
    let s = (now - then).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// The vault's name and workspace for a session's host, if it has it.
fn host_of(ctx: Ctx, r: &Running) -> Option<(WorkspaceId, HostId, String)> {
    let id = HostId(r.host);
    ctx.with_vault(|v| {
        v.workspaces
            .iter()
            .find_map(|w| w.host(id).map(|h| (w.id(), id, h.name.clone())))
    })
    .flatten()
}

#[component]
pub fn RunningOnServer() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let list = RwSignal::new(None::<RunningList>);
    let error = RwSignal::new(None::<String>);
    let load = move || {
        let Some(net) = net(ctx) else { return };
        // The answer can come after the panel is gone (signed out,
        // locked, or the view rebuilt): try_set then drops it.
        leptos::task::spawn_local(async move {
            match server::running(&net).await {
                Ok(l) => {
                    let _ = list.try_set(Some(l));
                    let _ = error.try_set(None);
                }
                // Server sessions off, or the server out of reach: the
                // panel just doesn't show.
                Err(_) => {
                    let _ = list.try_set(None);
                }
            }
        });
    };
    // Again when tabs come and go (a session started or detached).
    Effect::new(move |_| {
        terms.tabs.with(|t| t.len());
        load();
    });
    if let Ok(h) = set_interval_with_handle(load, Duration::from_millis(REFRESH_MS)) {
        on_cleanup(move || h.clear());
    }
    let end = move |id: uuid::Uuid, name: String| {
        let q = Ask::text(
            &format!(
                "End the session on {name}?\n\nWhat runs in it stops, on every device attached to it."
            ),
            "End session",
            true,
        );
        ask_then(q, move || {
            let Some(net) = net(ctx) else { return };
            leptos::task::spawn_local(async move {
                if let Err(e) = server::end(&net, id).await {
                    let _ = error.try_set(Some(e));
                }
                load();
            });
        });
    };
    let rows = move || {
        list.get()
            .map(|l| l.sessions)
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                let known = host_of(ctx, &r);
                let name = known
                    .as_ref()
                    .map_or_else(|| format!("{}:{}", r.address, r.port), |k| k.2.clone());
                let what = match (&r.kind, &r.title) {
                    (Kind::Files, _) => "Files".to_string(),
                    (_, Some(t)) if !t.trim().is_empty() => t.clone(),
                    _ => "Terminal".to_string(),
                };
                let viewers = match r.viewers {
                    0 => "nobody attached".to_string(),
                    1 => "1 device attached".to_string(),
                    n => format!("{n} devices attached"),
                };
                let detail = format!("{what} \u{b7} started {} \u{b7} {viewers}", ago(r.started));
                let id = r.id;
                let attach = known
                    .filter(|_| r.kind == Kind::Terminal)
                    .map(|(ws, host, _)| (ws, host));
                let end_name = name.clone();
                view! {
                    <li class="running">
                        <span class="name">{name}</span>
                        <span class="muted small">{detail}</span>
                        <span class="actions">
                            {attach.map(|(ws, host)| {
                                view! {
                                    <button
                                        class="secondary"
                                        on:click=move |_| attach_running(ctx, terms, ws, host, id)
                                    >
                                        "Attach"
                                    </button>
                                }
                            })}
                            <button class="secondary" on:click=move |_| end(id, end_name.clone())>
                                "End"
                            </button>
                        </span>
                    </li>
                }
            })
            .collect_view()
    };
    let shown = move || list.with(|l| l.as_ref().is_some_and(|l| !l.sessions.is_empty()));
    let limits = move || {
        list.get().map(|l| {
            format!(
                "{} of {} running. A terminal nobody attaches to for {} h ends by itself.",
                l.sessions.len(),
                l.max_per_user,
                l.idle_secs / 3600
            )
        })
    };
    view! {
        <Show when=shown>
            <section class="running-list" aria-label="Running on the server">
                <h3>"Running on the server"</h3>
                <ul class="rows">{rows}</ul>
                <p class="muted small">{limits}</p>
                <Show when=move || error.get().is_some()>
                    <p class="err small" role="alert">{move || error.get()}</p>
                </Show>
            </section>
        </Show>
    }
}
