// SPDX-License-Identifier: GPL-3.0-or-later
//! The Server page's Running sessions (#76, #117): a table of this
//! account's server sessions (Host, Where, Started, Status) with Attach and
//! End, and End all detached. The list is fetched by `server_page::watch`.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::proto::server_sessions::{Kind, Running};
use opnterm_web_core::sync::server_page::{
    RUNNING_EMPTY, detached_ids, ended_detached_text, idle_line, where_text,
};
use opnterm_web_core::sync::server_tabs::{end_all_detached_label, viewers_text};

use crate::app::Ctx;
use crate::terminal::{Terms, attach_running};

/// "14:02" today, "Mon 14:02" this week, else the date.
pub(crate) fn started_text(secs: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(secs as f64 * 1000.0));
    let hm = format!("{:02}:{:02}", d.get_hours(), d.get_minutes());
    let age = browser::unix_ms() / 1000 - secs;
    let today = js_sys::Date::new_0();
    if age < 86_400 && d.get_date() == today.get_date() {
        hm
    } else if age < 6 * 86_400 {
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        format!("{} {hm}", DAYS[d.get_day() as usize % 7])
    } else {
        browser::local_time(secs * 1000)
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
    // The row goes at once; Undo in the note for 5 s (#117).
    let end = move |id: uuid::Uuid, name: String| {
        crate::ending::end_with_undo(ctx, id, &name);
    };
    let detached = move || list.with(|l| l.as_ref().map(detached_ids).unwrap_or_default());
    let end_detached = move |_| {
        let ids = detached();
        let text = ended_detached_text(ids.len());
        crate::ending::ends_with_undo(ctx, ids, text);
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
                let place = where_text(&r);
                let id = r.id;
                let attach = known
                    .filter(|_| r.kind == Kind::Terminal)
                    .map(|(ws, host, _)| (ws, host));
                let attached = r.viewers > 0;
                let end_name = name.clone();
                view! {
                    <tr>
                        <td class="name">{name}</td>
                        <td class="mono where" title=place.clone()>{place.clone()}</td>
                        <td class="muted">{started_text(r.started)}</td>
                        <td>
                            <span class="status" class:attached=attached>
                                <span class="dot" aria-hidden="true"></span>
                                {viewers_text(r.viewers)}
                            </span>
                        </td>
                        <td class="act">
                            {attach.map(|(ws, host)| {
                                view! {
                                    <button on:click=move |_| attach_running(ctx, terms, ws, host, id)>
                                        "Attach"
                                    </button>
                                }
                            })}
                            <button class="secondary" on:click=move |_| end(id, end_name.clone())>
                                "End"
                            </button>
                        </td>
                    </tr>
                }
            })
            .collect_view()
    };
    let empty = move || list.with(|l| l.as_ref().is_none_or(|l| l.sessions.is_empty()));
    let line = move || list.get().map(|l| idle_line(&l));
    view! {
        <section class="server-list" aria-label="Running sessions">
            <div class="server-list-head">
                <p class="muted small">{line}</p>
                <Show when=move || !detached().is_empty()>
                    <button class="secondary" on:click=end_detached>
                        {move || end_all_detached_label(detached().len())}
                    </button>
                </Show>
            </div>
            <Show
                when=move || !empty()
                fallback=|| view! { <p class="empty muted">{RUNNING_EMPTY}</p> }
            >
                <div class="table-wrap">
                    <table class="server-table">
                        <thead>
                            <tr>
                                <th>"Host"</th>
                                <th>"Where"</th>
                                <th>"Started"</th>
                                <th>"Status"</th>
                                <th class="act"><span class="sr-only">"Actions"</span></th>
                            </tr>
                        </thead>
                        <tbody>{rows}</tbody>
                    </table>
                </div>
            </Show>
        </section>
    }
}
