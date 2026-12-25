// SPDX-License-Identifier: GPL-3.0-or-later
//! The scheduled snippets on the Server page (#76): new, edit, run now,
//! runs with output, delete. One runs a snippet of a workspace on one of
//! its hosts; the list is fetched by `server_page::watch`.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::connect::places;
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::core::server_work::{Place, for_schedule};
use opnterm_web_core::proto::level2::{
    OLD_COMMANDS, Run, RunSummary, Schedule, ScheduleRequest, Scheduled,
};
use opnterm_web_core::server;
use opnterm_web_core::sync::server_page::{
    NO_HOST, SCHEDULED_EMPTY_BODY, SCHEDULED_EMPTY_TITLE, SCHEDULED_NEEDS,
};
use uuid::Uuid;

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::server_page::{BUSY, load_work, net_when_free};
use crate::tunnels::{Call, ago, host_name};

fn run_text(r: &RunSummary) -> String {
    let how = match (&r.error, r.exit) {
        (Some(e), _) => format!("failed: {e}"),
        (None, Some(n)) => format!("exit {n}"),
        (None, None) => "ended".into(),
    };
    format!(
        "{how} \u{b7} {} \u{b7} {:.1} s",
        ago(r.at),
        r.duration_ms as f64 / 1000.0
    )
}

/// The form of a new or changed scheduled snippet.
#[derive(Clone, Debug, Default, PartialEq)]
struct Draft {
    id: Option<Uuid>,
    host: Option<Uuid>,
    snippet: Option<Uuid>,
    when: String,
    enabled: bool,
    /// What it ran, when its snippet was not found.
    old_commands: Option<String>,
}

impl Draft {
    fn of(s: &Scheduled) -> Draft {
        Draft {
            id: Some(s.id),
            host: Some(s.host),
            snippet: s.snippet,
            when: s.schedule.text(),
            // One the server turned off is put right to turn it on again.
            enabled: s.enabled || s.off_reason.is_some(),
            old_commands: s.old_commands().map(str::to_string),
        }
    }

    fn request(&self) -> Result<ScheduleRequest, String> {
        let host = self.host.ok_or("Choose a host.")?;
        let snippet = self.snippet.ok_or("Choose a snippet.")?;
        Ok(ScheduleRequest {
            host,
            snippet,
            schedule: Schedule::parse(&self.when, browser::utc_offset_minutes())?,
            enabled: self.enabled,
        })
    }
}

/// Where the server can run what, in the open workspaces.
pub(crate) fn all_places(ctx: Ctx) -> Vec<Place> {
    let mut out: Vec<Place> = ctx
        .with_vault(|v| {
            let of = |w: &_| places(w, v.can_edit(w.id()));
            v.workspaces.iter().flat_map(of).collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// Those a schedule of the person's can go to.
fn open_places(ctx: Ctx) -> Vec<Place> {
    for_schedule(&all_places(ctx))
}

/// Whether the person may change what runs on `host`: not as a User of its
/// shared workspace.
fn may_change(ctx: Ctx, host: Uuid) -> bool {
    ctx.with_vault(|v| {
        let ws = v.workspaces.iter().find(|w| w.host(HostId(host)).is_some());
        ws.is_none_or(|w| v.can_edit(w.id()))
    })
    .unwrap_or(false)
}

/// The snippets offered for `host`.
fn offered(places: &[Place], host: Option<Uuid>) -> Vec<(Uuid, String)> {
    places
        .iter()
        .find(|p| Some(p.host.0) == host)
        .map(|p| p.snippets.iter().map(|(i, n)| (i.0, n.clone())).collect())
        .unwrap_or_default()
}

/// The Scheduled snippets list.
#[component]
pub(crate) fn ScheduledSnippets() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let work = ctx.on_server.work;
    let error = RwSignal::new(None::<String>);
    let draft = RwSignal::new(None::<Draft>);
    let runs = RwSignal::new(None::<(Uuid, Result<Vec<Run>, String>)>);
    // Runs `f` on the server, then reloads; an error is shown.
    let act = move |f: Call| {
        leptos::task::spawn_local(async move {
            let done = match net_when_free(ctx).await {
                Some(net) => f(net).await,
                None => Err(BUSY.to_string()),
            };
            let _ = error.try_set(done.err());
            load_work(ctx);
        });
    };
    let show_runs = move |id: Uuid| {
        if runs.with(|r| r.as_ref().is_some_and(|(i, _)| *i == id)) {
            runs.set(None);
            return;
        }
        leptos::task::spawn_local(async move {
            let r = match net_when_free(ctx).await {
                Some(net) => server::schedule_runs(&net, id).await.map(|l| l.runs),
                None => Err(BUSY.to_string()),
            };
            let _ = runs.try_set(Some((id, r)));
        });
    };
    let save_draft = move || {
        let Some(d) = draft.get() else { return };
        match d.request() {
            Err(e) => error.set(Some(e)),
            Ok(req) => {
                draft.set(None);
                act(Box::new(move |net| {
                    Box::pin(async move { server::save_schedule(&net, d.id, req).await })
                }));
            }
        }
    };

    let schedules = move || {
        let Some(k) = work.get() else {
            return Vec::new();
        };
        let offset = browser::utc_offset_minutes();
        k.schedules
            .schedules
            .into_iter()
            .map(|s| {
                let id = s.id;
                let on = host_name(ctx, s.host).unwrap_or_else(|| NO_HOST.into());
                let mut detail = format!("on {on} \u{b7} {}", s.when_text(offset));
                if let Some(l) = &s.last {
                    detail.push_str(&format!(" \u{b7} last: {}", run_text(l)));
                }
                let (dname, edit) = (s.name.clone(), Draft::of(&s));
                let change = may_change(ctx, s.host);
                let shown_runs = move || {
                    runs.with(|r| match r {
                        Some((i, Ok(list))) if *i == id => Some(if list.is_empty() {
                            view! { <p class="muted small">"It has not run yet."</p> }.into_any()
                        } else {
                            list.iter()
                                .map(|r| {
                                    let out = if r.output.is_empty() {
                                        "(no output)".to_string()
                                    } else if r.truncated {
                                        format!("\u{2026} (earlier output not kept)\n{}", r.output)
                                    } else {
                                        r.output.clone()
                                    };
                                    view! {
                                        <details>
                                            <summary class="small">{run_text(&r.summary)}</summary>
                                            <pre class="run-output">{out}</pre>
                                        </details>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }),
                        Some((i, Err(e))) if *i == id => {
                            Some(view! { <p class="err small">{e.clone()}</p> }.into_any())
                        }
                        _ => None,
                    })
                };
                view! {
                    <li class="running">
                        <span class="name">{s.name.clone()}</span>
                        <span class="muted small">{detail}</span>
                        <span class="actions">
                            <button class="secondary" on:click=move |_| act(Box::new(move |net| {
                                Box::pin(async move { server::run_schedule(&net, id).await })
                            }))>"Run now"</button>
                            <button class="secondary" on:click=move |_| show_runs(id)>"Runs"</button>
                            {change.then(|| view! {
                            <button class="secondary" on:click=move |_| draft.set(Some(edit.clone()))>
                                "Edit"
                            </button>
                            <button class="secondary" on:click=move |_| {
                                let q = Ask::text(
                                    &format!(
                                        "Delete \u{201c}{dname}\u{201d}?\n\nIt stops running, and its runs are deleted."
                                    ),
                                    "Delete",
                                    true,
                                );
                                ask_then(q, move || {
                                    act(Box::new(move |net| {
                                        Box::pin(async move { server::remove_schedule(&net, id).await })
                                    }))
                                });
                            }>"Delete"</button>
                            })}
                        </span>
                        {shown_runs}
                    </li>
                }
            })
            .collect::<Vec<_>>()
    };

    let form = move || {
        draft.get().map(|d| {
            let all = open_places(ctx);
            // A deleted host or snippet is picked again.
            let hosts: Vec<(Uuid, String)> =
                all.iter().map(|p| (p.host.0, p.name.clone())).collect();
            let no_host = !hosts.iter().any(|(id, _)| d.host == Some(*id));
            let list = offered(&all, d.host);
            let no_snippet = !list.iter().any(|(id, _)| d.snippet == Some(*id));
            let ask = if list.is_empty() && !no_host {
                "No snippet can run here"
            } else {
                "Choose a snippet"
            };
            let pick_host = move |e: leptos::ev::Event| {
                let host = Uuid::parse_str(&event_target_value(&e)).ok();
                let list = offered(&open_places(ctx), host);
                draft.update(|d| {
                    if let Some(d) = d {
                        d.host = host;
                        // The snippet stays when it can run there too.
                        d.snippet = d.snippet.filter(|s| list.iter().any(|(id, _)| id == s));
                    }
                });
            };
            let field = move |f: fn(&mut Draft, String)| {
                move |e: leptos::ev::Event| {
                    let v = event_target_value(&e);
                    draft.update(|d| {
                        if let Some(d) = d {
                            f(d, v)
                        }
                    });
                }
            };
            let when_hint = move || {
                draft.with(|d| {
                    d.as_ref().map(|d| {
                        match Schedule::parse(&d.when, browser::utc_offset_minutes()) {
                            Ok(s) => format!(
                                "Runs {} on the server, as one command with no terminal, stopped \
                                 after 5 minutes. The last 20 runs (7 days) are kept, encrypted.",
                                s.describe(browser::utc_offset_minutes())
                            ),
                            Err(e) => e,
                        }
                    })
                })
            };
            view! {
                <form class="schedule-form" on:submit=move |e| { e.prevent_default(); save_draft(); }>
                    <h4>{if d.id.is_some() { "Edit scheduled snippet" } else { "New scheduled snippet" }}</h4>
                    <label>"Runs on"
                        <select on:change=pick_host>
                            {no_host.then(|| view! { <option value="" prop:selected=true>"Choose a host"</option> })}
                            {hosts.into_iter().map(|(id, name)| {
                                let sel = d.host == Some(id);
                                view! { <option value=id.to_string() prop:selected=sel>{name}</option> }
                            }).collect_view()}
                        </select>
                    </label>
                    <label>"Snippet"
                        <select on:change=field(|d, v| d.snippet = Uuid::parse_str(&v).ok())>
                            {no_snippet.then(|| view! { <option value="" prop:selected=true>{ask}</option> })}
                            {list.into_iter().map(|(id, name)| {
                                let sel = d.snippet == Some(id);
                                view! { <option value=id.to_string() prop:selected=sel>{name}</option> }
                            }).collect_view()}
                        </select>
                    </label>
                    {d.old_commands.clone().map(|old| view! {
                        <p class="muted small">{OLD_COMMANDS}</p>
                        <pre class="run-output old-commands">{old}</pre>
                    })}
                    <label>"When"
                        <input class="mono" placeholder="every 30m, every 2h or daily 03:30"
                            prop:value=d.when.clone() on:input=field(|d, v| d.when = v) />
                    </label>
                    <p class="muted small">{when_hint}</p>
                    <label class="check">
                        <input type="checkbox" prop:checked=d.enabled
                            on:change=move |e| {
                                let on = event_target_checked(&e);
                                draft.update(|d| if let Some(d) = d { d.enabled = on });
                            } />
                        "Enabled"
                    </label>
                    <span class="actions">
                        <button type="button" class="secondary" on:click=move |_| draft.set(None)>"Cancel"</button>
                        <button type="submit">"Save"</button>
                    </span>
                </form>
            }
        })
    };

    let new_schedule = move |_| {
        let all = open_places(ctx);
        let first = all.iter().find(|p| !p.snippets.is_empty());
        draft.set(Some(Draft {
            host: first.map(|p| p.host.0),
            snippet: first.map(|p| p.snippets[0].0.0),
            when: "every 1h".into(),
            enabled: true,
            ..Draft::default()
        }));
    };
    // Something to choose for a new one.
    let offers = move || open_places(ctx).iter().any(|p| !p.snippets.is_empty());
    let no_schedules =
        move || work.with(|k| k.as_ref().is_none_or(|k| k.schedules.schedules.is_empty()));
    view! {
        <section class="server-list" aria-label="Scheduled snippets">
            <Show when=move || no_schedules() && draft.with(Option::is_none)>
                <div class="empty">
                    <strong>{SCHEDULED_EMPTY_TITLE}</strong>
                    <p class="muted">{SCHEDULED_EMPTY_BODY}</p>
                </div>
            </Show>
            <ul class="rows">{schedules}</ul>
            <Show when=move || draft.with(Option::is_none) && offers()>
                <button on:click=new_schedule>"New scheduled snippet"</button>
            </Show>
            <Show when=move || draft.with(Option::is_none) && !offers()>
                <p class="muted small">{SCHEDULED_NEEDS}</p>
            </Show>
            {form}
            <Show when=move || error.get().is_some()>
                <p class="err small" role="alert">{move || error.get()}</p>
            </Show>
        </section>
    }
}
