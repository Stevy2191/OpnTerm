// SPDX-License-Identifier: GPL-3.0-or-later
//! "Kept on the server" (level 2): the hosts whose credential the server
//! keeps (Forget), their tunnels on the server, and the scheduled
//! snippets (new, edit, run now, runs with output, delete). On the
//! Server page (#76); the lists are fetched by `server_page::watch`.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::proto::level2::{
    Run, RunSummary, Schedule, ScheduleRequest, Scheduled, Tunnel, TunnelForward, TunnelState,
};
use opnterm_web_core::proto::server_sessions::Protocol;
use opnterm_web_core::server;
use opnterm_web_core::session::Net;
use uuid::Uuid;

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::server_page::{load_kept, net};
use opnterm_web_core::sync::server_page::{
    KEPT_EMPTY, KeptRow, SCHEDULED_EMPTY_BODY, SCHEDULED_EMPTY_TITLE, filter_kept, kept_labels,
    kept_rows, tunnels_text,
};

/// A call to the server made by a button.
type Call = Box<dyn FnOnce(Net) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>>>>>;

fn ago(then: i64) -> String {
    let s = (browser::unix_ms() / 1000 - then).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

fn host_name(ctx: Ctx, host: Uuid) -> Option<String> {
    let id = HostId(host);
    ctx.with_vault(|v| {
        v.workspaces
            .iter()
            .find_map(|w| w.host(id).map(|h| h.name.clone()))
    })
    .flatten()
}

fn tunnel_text(t: &Tunnel) -> String {
    let at = if t.published {
        format!("published on port {}", t.port)
    } else {
        format!("port {} (Docker network)", t.port)
    };
    let state = match t.state {
        TunnelState::Starting => "starting".to_string(),
        TunnelState::Listening => format!("listening \u{b7} {} open", t.connections),
        TunnelState::Failed => format!("failed: {}", t.error.as_deref().unwrap_or("?")),
    };
    format!("\u{2192} {at} \u{b7} {state}")
}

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
    name: String,
    body: String,
    when: String,
    enabled: bool,
}

impl Draft {
    fn of(s: &Scheduled) -> Draft {
        Draft {
            id: Some(s.id),
            host: Some(s.host),
            name: s.name.clone(),
            body: s.body.clone(),
            when: s.schedule.text(),
            enabled: s.enabled,
        }
    }

    fn request(&self) -> Result<ScheduleRequest, String> {
        let host = self.host.ok_or("Choose a host.")?;
        if self.name.trim().is_empty() {
            return Err("Enter a name.".into());
        }
        if self.body.trim().is_empty() {
            return Err("Enter the commands to run.".into());
        }
        Ok(ScheduleRequest {
            host,
            name: self.name.trim().to_string(),
            body: self.body.clone(),
            schedule: Schedule::parse(&self.when, browser::utc_offset_minutes())?,
            enabled: self.enabled,
        })
    }
}

/// Which list of the Server page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Hosts,
    Scheduled,
}

/// The Kept hosts table (#117).
#[component]
pub(crate) fn KeptHosts() -> impl IntoView {
    view! { <KeptOnServer part=Part::Hosts /> }
}

/// The Scheduled snippets list.
#[component]
pub(crate) fn ScheduledSnippets() -> impl IntoView {
    view! { <KeptOnServer part=Part::Scheduled /> }
}

/// The Kept hosts rows, as the cards and the table show them.
pub(crate) fn rows(ctx: Ctx) -> Vec<KeptRow> {
    ctx.on_server.kept.with(|k| {
        k.as_ref()
            .map(|k| {
                kept_rows(
                    &k.stored,
                    &k.tunnels,
                    |h| host_name(ctx, h),
                    |h| {
                        ctx.with_vault(|v| {
                            v.workspaces
                                .iter()
                                .any(|w| opnterm_web_core::connect::wants_kept(w, HostId(h)))
                        })
                        .unwrap_or(false)
                    },
                )
            })
            .unwrap_or_default()
    })
}

#[component]
fn KeptOnServer(part: Part) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let kept = ctx.on_server.kept;
    let filter = RwSignal::new(String::new());
    // The host whose tunnels the dialog shows: (id, name).
    let tunnels_for = RwSignal::new(None::<(Uuid, String)>);
    let error = RwSignal::new(None::<String>);
    let draft = RwSignal::new(None::<Draft>);
    let runs = RwSignal::new(None::<(Uuid, Result<Vec<Run>, String>)>);
    let tunnel_input = RwSignal::new(String::new());
    let load = move || load_kept(ctx);
    // Runs `f` on the server, then reloads; an error is shown.
    let act = move |f: Call| {
        let Some(net) = net(ctx) else { return };
        leptos::task::spawn_local(async move {
            let _ = error.try_set(f(net).await.err());
            load();
            // Once more a moment later: a tunnel starts, a forgotten
            // host's tunnels stop, on the server's own time (#117).
            set_timeout(load, std::time::Duration::from_millis(1500));
        });
    };
    let forget = move |host: Uuid, name: String| {
        let q = Ask::text(
            &format!(
                "Forget {name} on the server?\n\nThe server deletes the credential it keeps for \
                 this host, with its tunnels, scheduled snippets and their runs, and its metrics."
            ),
            "Forget",
            true,
        );
        ask_then(q, move || {
            // Gone from the list at once; back with the next fetch if the
            // server refuses (#117).
            kept.update(|k| {
                if let Some(k) = k {
                    k.stored.credentials.retain(|c| c.host != host);
                    k.tunnels.tunnels.retain(|t| t.host != host);
                    k.schedules.schedules.retain(|s| s.host != host);
                }
            });
            act(Box::new(move |net| {
                Box::pin(async move { server::forget(&net, host).await })
            }))
        });
    };
    let set_tunnels = move |host: Uuid, forwards: Vec<TunnelForward>| {
        act(Box::new(move |net| {
            Box::pin(
                async move { crate::run_book::set_server_tunnels(ctx, &net, host, forwards).await },
            )
        }));
    };
    let forwards_of = move |host: Uuid| -> Vec<TunnelForward> {
        kept.with(|k| {
            k.as_ref()
                .map(|k| {
                    k.tunnels
                        .tunnels
                        .iter()
                        .filter(|t| t.host == host)
                        .map(|t| TunnelForward {
                            to_host: t.to_host.clone(),
                            to_port: t.to_port,
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
    };
    let show_runs = move |id: Uuid| {
        if runs.with(|r| r.as_ref().is_some_and(|(i, _)| *i == id)) {
            runs.set(None);
            return;
        }
        let Some(net) = net(ctx) else { return };
        leptos::task::spawn_local(async move {
            let r = server::schedule_runs(&net, id).await.map(|l| l.runs);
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
    let ssh_hosts = move || -> Vec<(Uuid, String)> {
        kept.with(|k| {
            k.as_ref()
                .map(|k| {
                    k.stored
                        .credentials
                        .iter()
                        .filter(|c| c.protocol == Protocol::Ssh)
                        .map(|c| {
                            (
                                c.host,
                                host_name(ctx, c.host)
                                    .unwrap_or_else(|| format!("{}:{}", c.address, c.port)),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
    };

    let hosts = move || {
        let all = rows(ctx);
        filter_kept(&all, &filter.get())
            .into_iter()
            .map(|r| {
                let host = r.host;
                let (fname, tname) = (r.name.clone(), r.name.clone());
                let labels = kept_labels(&r)
                    .into_iter()
                    .map(|(l, warn)| view! { <span class="pill" class:warn=warn>{l}</span> })
                    .collect_view();
                view! {
                    <tr class:orphan=r.orphan>
                        <td class="name">{r.name.clone()}</td>
                        <td class="mono muted">{r.address.clone()}</td>
                        <td class="labels">{labels}</td>
                        <td class="muted">{tunnels_text(r.tunnels)}</td>
                        <td class="act">
                            {r.ssh.then(|| view! {
                                <button
                                    class="secondary"
                                    on:click=move |_| tunnels_for.set(Some((host, tname.clone())))
                                >
                                    "Add tunnel"
                                </button>
                            })}
                            <button class="secondary" on:click=move |_| forget(host, fname.clone())>
                                "Forget"
                            </button>
                        </td>
                    </tr>
                }
            })
            .collect_view()
    };
    // The tunnels dialog: the host's tunnels with Remove, and host:port to
    // add one.
    let tunnels_dialog = move || {
        tunnels_for.get().map(|(host, name)| {
            let close: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
                tunnel_input.set(String::new());
                tunnels_for.set(None);
            });
            let add: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
                match TunnelForward::parse(&tunnel_input.get_untracked()) {
                    Ok(t) => {
                        let mut f = forwards_of(host);
                        if !f.contains(&t) {
                            f.push(t);
                        }
                        tunnel_input.set(String::new());
                        error.set(None);
                        set_tunnels(host, f);
                    }
                    Err(e) => error.set(Some(e)),
                }
            });
            let list = move || {
                kept.with(|k| {
                    k.as_ref()
                        .map(|k| {
                            k.tunnels
                                .tunnels
                                .iter()
                                .filter(|t| t.host == host)
                                .cloned()
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                })
                .into_iter()
                .map(|t| {
                    let gone = TunnelForward {
                        to_host: t.to_host.clone(),
                        to_port: t.to_port,
                    };
                    view! {
                        <li class="tunnel">
                            <span class="mono">{gone.text()}</span>
                            <span class="muted small">{tunnel_text(&t)}</span>
                            <button
                                type="button"
                                class="secondary"
                                on:click=move |_| {
                                    let mut f = forwards_of(host);
                                    f.retain(|x| *x != gone);
                                    set_tunnels(host, f);
                                }
                            >
                                "Remove"
                            </button>
                        </li>
                    }
                })
                .collect_view()
            };
            crate::modal::modal(crate::modal::Parts {
                title: Signal::derive(move || format!("Tunnels of {name}")),
                subtitle: None,
                tabs: None,
                actions: None,
                width: 420,
                class: "tunnels-dialog",
                body: view! {
                    <p class="muted small">
                        "The server listens on a port of its own and forwards each connection \
                         to host:port, seen from this host."
                    </p>
                    <ul class="tunnels">{list}</ul>
                    <label>
                        "Tunnel to host:port"
                        <input
                            class="mono"
                            placeholder="localhost:8080"
                            prop:value=move || tunnel_input.get()
                            on:input=move |e| tunnel_input.set(event_target_value(&e))
                        />
                    </label>
                }
                .into_any(),
                error: Some(error),
                left: None,
                save: Some((
                    Signal::derive(|| "Add tunnel".to_string()),
                    Signal::derive(|| false),
                )),
                on_save: add,
                on_close: close,
                fixed: false,
            })
        })
    };
    let schedules = move || {
        let Some(k) = kept.get() else {
            return Vec::new();
        };
        let offset = browser::utc_offset_minutes();
        k.schedules
            .schedules
            .into_iter()
            .map(|s| {
                let id = s.id;
                let on = host_name(ctx, s.host).unwrap_or_else(|| "a host no longer kept".into());
                let mut detail = format!(
                    "on {on} \u{b7} {}",
                    if s.enabled { s.schedule.describe(offset) } else { "off".into() }
                );
                if let Some(l) = &s.last {
                    detail.push_str(&format!(" \u{b7} last: {}", run_text(l)));
                }
                let (dname, edit) = (s.name.clone(), Draft::of(&s));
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
                        </span>
                        {shown_runs}
                    </li>
                }
            })
            .collect::<Vec<_>>()
    };

    let form = move || {
        draft.get().map(|d| {
            let hosts = ssh_hosts();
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
                    <label>"Name"
                        <input prop:value=d.name.clone() on:input=field(|d, v| d.name = v) />
                    </label>
                    <label>"Runs on"
                        <select on:change=field(|d, v| d.host = Uuid::parse_str(&v).ok())>
                            {hosts.into_iter().map(|(id, name)| {
                                let sel = d.host == Some(id);
                                view! { <option value=id.to_string() selected=sel>{name}</option> }
                            }).collect_view()}
                        </select>
                    </label>
                    <label>"Commands"
                        <textarea class="mono" rows="4" prop:value=d.body.clone()
                            on:input=field(|d, v| d.body = v)></textarea>
                    </label>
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
        let host = ssh_hosts().first().map(|h| h.0);
        draft.set(Some(Draft {
            host,
            when: "every 1h".into(),
            enabled: true,
            ..Draft::default()
        }));
    };
    let no_hosts =
        move || kept.with(|k| k.as_ref().is_none_or(|k| k.stored.credentials.is_empty()));
    let no_schedules =
        move || kept.with(|k| k.as_ref().is_none_or(|k| k.schedules.schedules.is_empty()));
    let kept_view = move || {
        view! {
            <section class="server-list" aria-label="Kept hosts">
                <div class="server-list-head">
                    <p class="muted small">
                        "Hosts set to Kept: the server keeps their credential, sealed with its \
                         key, and runs their tunnels and scheduled snippets with no device on."
                    </p>
                    <input
                        type="search"
                        class="filter"
                        placeholder="Filter"
                        aria-label="Filter kept hosts"
                        prop:value=move || filter.get()
                        on:input=move |e| filter.set(event_target_value(&e))
                    />
                </div>
                <Show
                    when=move || !no_hosts()
                    fallback=|| view! { <p class="empty muted">{KEPT_EMPTY}</p> }
                >
                    <div class="table-wrap">
                        <table class="server-table">
                            <thead>
                                <tr>
                                    <th>"Host"</th>
                                    <th>"Address"</th>
                                    <th>"Status"</th>
                                    <th>"Tunnels"</th>
                                    <th class="act"><span class="sr-only">"Actions"</span></th>
                                </tr>
                            </thead>
                            <tbody>{hosts}</tbody>
                        </table>
                    </div>
                </Show>
                {tunnels_dialog}
                <Show when=move || error.get().is_some() && tunnels_for.with(Option::is_none)>
                    <p class="err small" role="alert">{move || error.get()}</p>
                </Show>
            </section>
        }
    };
    if part == Part::Hosts {
        return kept_view().into_any();
    }
    view! {
        <section class="server-list" aria-label="Scheduled snippets">
            <Show when=move || no_schedules() && draft.with(Option::is_none)>
                <div class="empty">
                    <strong>{SCHEDULED_EMPTY_TITLE}</strong>
                    <p class="muted">{SCHEDULED_EMPTY_BODY}</p>
                </div>
            </Show>
            <ul class="rows">{schedules}</ul>
            <Show when=move || draft.with(Option::is_none) && !ssh_hosts().is_empty()>
                <button on:click=new_schedule>"New scheduled snippet"</button>
            </Show>
            {form}
            <Show when=move || error.get().is_some()>
                <p class="err small" role="alert">{move || error.get()}</p>
            </Show>
        </section>
    }
    .into_any()
}

/// A host's tunnels on the server, in its editor's Forwarding tab: a web
/// page can't listen on a port, so a tunnel on the server stands in for a
/// port forward. Each one is changed at once (not with the editor's Save).
#[component]
pub fn HostTunnels(host: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let state = RwSignal::new(None::<Result<(bool, Vec<Tunnel>), String>>);
    let error = RwSignal::new(None::<String>);
    let input = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let load = move || {
        let Some(net) = net(ctx) else { return };
        leptos::task::spawn_local(async move {
            let _ = state.try_set(Some(server::host_tunnels(&net, host.0).await));
        });
    };
    load();
    if let Ok(h) = set_interval_with_handle(load, std::time::Duration::from_millis(5_000)) {
        on_cleanup(move || h.clear());
    }
    let forwards = move || -> Vec<TunnelForward> {
        state.with_untracked(|s| match s {
            Some(Ok((_, list))) => list
                .iter()
                .map(|t| TunnelForward {
                    to_host: t.to_host.clone(),
                    to_port: t.to_port,
                })
                .collect(),
            _ => Vec::new(),
        })
    };
    let set = move |f: Vec<TunnelForward>| {
        let Some(net) = net(ctx) else { return };
        busy.set(true);
        leptos::task::spawn_local(async move {
            let r = crate::run_book::set_server_tunnels(ctx, &net, host.0, f).await;
            let _ = busy.try_set(false);
            let _ = error.try_set(r.err());
            load();
        });
    };
    let add = move || match TunnelForward::parse(&input.get_untracked()) {
        Ok(t) => {
            let mut f = forwards();
            if f.contains(&t) {
                error.set(Some(format!("There is a tunnel to {} already.", t.text())));
                return;
            }
            f.push(t);
            input.set(String::new());
            error.set(None);
            set(f);
        }
        Err(e) => error.set(Some(e)),
    };
    let body = move || {
        match state.get() {
        None => view! { <p class="muted small">"Asking the server\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! {
            <p class="muted small">{format!("The server\u{2019}s tunnels can\u{2019}t be shown: {e}")}</p>
        }
        .into_any(),
        Some(Ok((false, _))) => view! {
            <p class="caption">
                "A tunnel needs this host\u{2019}s credential kept on the server, which signs in \
                 with it. In the Advanced tab, set Run sessions on the server to Credential kept \
                 on the server, save, and connect once; then add tunnels here."
            </p>
        }
        .into_any(),
        Some(Ok((true, list))) => {
            let rows = list
                .into_iter()
                .map(|t| {
                    let gone = TunnelForward {
                        to_host: t.to_host.clone(),
                        to_port: t.to_port,
                    };
                    let label = gone.text();
                    view! {
                        <li class="tunnel">
                            <span class="mono">{label}</span>
                            <span class="muted small">{tunnel_text(&t)}</span>
                            <button
                                type="button"
                                class="secondary"
                                prop:disabled=move || busy.get()
                                on:click=move |_| {
                                    let mut f = forwards();
                                    f.retain(|x| *x != gone);
                                    set(f);
                                }
                            >
                                "Remove"
                            </button>
                        </li>
                    }
                })
                .collect_view();
            view! {
                <ul class="tunnels host-tunnels">{rows}</ul>
                <div class="new-tunnel">
                    <input
                        type="text"
                        class="mono-input"
                        id="new-tunnel"
                        autocomplete="off"
                        spellcheck="false"
                        placeholder="host:port, e.g. db.lan:5432"
                        aria-label="New tunnel to host:port"
                        prop:value=move || input.get()
                        on:input=move |e| input.set(event_target_value(&e))
                        on:keydown=move |e| {
                            if e.key() == "Enter" {
                                // Not the editor's Save.
                                e.prevent_default();
                                add();
                            }
                        }
                    />
                    <button
                        type="button"
                        class="secondary"
                        prop:disabled=move || busy.get()
                        on:click=move |_| add()
                    >
                        "New tunnel"
                    </button>
                </div>
            }
            .into_any()
        }
    }
    };
    view! {
        <div class="field-group">
            <h3>"Tunnels on the server"</h3>
            <p class="caption">
                "The server listens on a port of its own and carries each connection through this \
                 host to the address you give, like a port forward. Containers on the server\u{2019}s \
                 Docker network reach that port; an admin can publish it. Tunnels change at once, \
                 without Save."
            </p>
            {body}
            <Show when=move || error.get().is_some()>
                <p class="tunnel-error" role="alert">{move || error.get()}</p>
            </Show>
        </div>
    }
}
