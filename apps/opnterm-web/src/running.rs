// SPDX-License-Identifier: GPL-3.0-or-later
//! "Running on the server": this account's server sessions, with Attach
//! (a terminal tab on it) and End. On the Server page (#76); the list is
//! fetched by `server_page::watch`.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::proto::server_sessions::{Kind, Running};
use opnterm_web_core::server;

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::terminal::{Terms, attach_running};

use crate::server_page::{load_running, net};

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
    let list = ctx.on_server.running;
    let error = RwSignal::new(None::<String>);
    let load = move || load_running(ctx);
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
    let empty = move || list.with(|l| l.as_ref().is_none_or(|l| l.sessions.is_empty()));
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
        <section class="running-list" aria-label="Running on the server">
            <h2>"Running sessions"</h2>
            <Show when=empty>
                <p class="muted small">
                    "Nothing runs on the server for you now. Hosts set to Server sessions run \
                     their terminals here, and keep running when this page closes."
                </p>
            </Show>
            <ul class="rows">{rows}</ul>
            <p class="muted small">{limits}</p>
            <Show when=move || error.get().is_some()>
                <p class="err small" role="alert">{move || error.get()}</p>
            </Show>
        </section>
    }
}
