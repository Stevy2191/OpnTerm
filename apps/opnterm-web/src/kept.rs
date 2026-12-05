// SPDX-License-Identifier: GPL-3.0-or-later
//! "Kept on the server" (level 2): the hosts whose credential the server
//! keeps (Forget), their tunnels on the server, and the scheduled
//! snippets (new, edit, run now, runs with output, delete). Shown under
//! the hosts while there is something kept.

use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::proto::level2::{
    Run, RunSummary, Schedule, ScheduleRequest, Scheduled, Tunnel, TunnelForward, TunnelState,
};
use opnterm_web_core::proto::server_sessions::Protocol;
use opnterm_web_core::server::{self, Kept};
use opnterm_web_core::session::Net;
use uuid::Uuid;

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};

/// A call to the server made by a button.
type Call = Box<dyn FnOnce(Net) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>>>>>;

/// How often it refreshes while shown.
const REFRESH_MS: u64 = 30_000;
/// Whether "Kept on the server" is open in the sidebar ("1" or "0").
const OPEN_KEY: &str = "opnterm.kept-open";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn net(ctx: Ctx) -> Option<Net> {
    let shared = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared()))?;
    Some(Net {
        client: Rc::new(crate::app::client()),
        shared,
    })
}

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

#[component]
pub fn KeptOnServer() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let kept = RwSignal::new(None::<Kept>);
    let error = RwSignal::new(None::<String>);
    let draft = RwSignal::new(None::<Draft>);
    let runs = RwSignal::new(None::<(Uuid, Result<Vec<Run>, String>)>);
    let tunnel_input = RwSignal::new(String::new());
    let load = move || {
        let Some(net) = net(ctx) else { return };
        // The answer can come after the panel is gone (signed out,
        // locked, or the view rebuilt): try_set then drops it.
        leptos::task::spawn_local(async move {
            // Level 2 off, or not allowed: the panel just doesn't show.
            let _ = kept.try_set(server::kept(&net).await.ok());
        });
    };
    load();
    if let Ok(h) = set_interval_with_handle(load, Duration::from_millis(REFRESH_MS)) {
        on_cleanup(move || h.clear());
    }
    // Runs `f` on the server, then reloads; an error is shown.
    let act = move |f: Call| {
        let Some(net) = net(ctx) else { return };
        leptos::task::spawn_local(async move {
            let _ = error.try_set(f(net).await.err());
            load();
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
            act(Box::new(move |net| {
                Box::pin(async move { server::forget(&net, host).await })
            }))
        });
    };
    let set_tunnels = move |host: Uuid, forwards: Vec<TunnelForward>| {
        act(Box::new(move |net| {
            Box::pin(async move { server::set_tunnels(&net, host, forwards).await })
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
        let Some(k) = kept.get() else {
            return Vec::new();
        };
        k.stored
            .credentials
            .iter()
            .map(|c| {
                let host = c.host;
                let name = host_name(ctx, host)
                    .unwrap_or_else(|| format!("{}:{}", c.address, c.port));
                let tunnels: Vec<Tunnel> = k
                    .tunnels
                    .tunnels
                    .iter()
                    .filter(|t| t.host == host)
                    .cloned()
                    .collect();
                let still = ctx
                    .with_vault(|v| {
                        v.workspaces
                            .iter()
                            .any(|w| opnterm_web_core::connect::wants_kept(w, HostId(host)))
                    })
                    .unwrap_or(false);
                let detail = format!(
                    "{}:{}{}{}",
                    c.address,
                    c.port,
                    if still {
                        ""
                    } else {
                        " \u{b7} no longer set to Kept here: Forget deletes it"
                    },
                    if c.metrics { " \u{b7} monitored" } else { "" }
                );
                let ssh = c.protocol == Protocol::Ssh;
                let fname = name.clone();
                let tunnel_rows = tunnels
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
                    .collect_view();
                let add = move || {
                    let text = tunnel_input.get_untracked();
                    match TunnelForward::parse(&text) {
                        Ok(t) => {
                            let mut f = forwards_of(host);
                            if !f.contains(&t) {
                                f.push(t);
                            }
                            tunnel_input.set(String::new());
                            set_tunnels(host, f);
                        }
                        Err(e) => error.set(Some(e)),
                    }
                };
                view! {
                    <li class="running">
                        <span class="name">{name}</span>
                        <span class="muted small">{detail}</span>
                        <ul class="tunnels">{tunnel_rows}</ul>
                        <span class="actions">
                            {ssh.then(|| view! {
                                <input
                                    class="mono"
                                    placeholder="tunnel to host:port"
                                    aria-label="Add a tunnel on the server to host:port"
                                    prop:value=move || tunnel_input.get()
                                    on:input=move |e| tunnel_input.set(event_target_value(&e))
                                    on:keydown=move |e| if e.key() == "Enter" { add() }
                                />
                                <button class="secondary" on:click=move |_| add()>"Add tunnel"</button>
                            })}
                            <button class="secondary" on:click=move |_| forget(host, fname.clone())>
                                "Forget"
                            </button>
                        </span>
                    </li>
                }
            })
            .collect_view()
            .into_iter()
            .collect::<Vec<_>>()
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

    let shown = move || {
        kept.with(|k| {
            k.as_ref().is_some_and(|k| {
                !k.stored.credentials.is_empty() || !k.schedules.schedules.is_empty()
            })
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
    // One line with a count until opened (#82); remembered in this browser.
    let open = RwSignal::new(
        storage()
            .and_then(|s| s.get_item(OPEN_KEY).ok().flatten())
            .as_deref()
            == Some("1"),
    );
    let toggle = move |_| {
        let now = !open.get_untracked();
        open.set(now);
        if let Some(s) = storage() {
            let _ = s.set_item(OPEN_KEY, if now { "1" } else { "0" });
        }
    };
    let heading = move || {
        let (hosts, schedules) = kept.with(|k| {
            k.as_ref().map_or((0, 0), |k| {
                (k.stored.credentials.len(), k.schedules.schedules.len())
            })
        });
        match schedules {
            0 => format!("Kept on the server ({hosts})"),
            1 => format!("Kept on the server ({hosts}, 1 schedule)"),
            n => format!("Kept on the server ({hosts}, {n} schedules)"),
        }
    };
    view! {
        <Show when=shown>
            <section class="running-list kept-list" aria-label="Kept on the server">
                <h3>
                    <button
                        type="button"
                        class="list-toggle"
                        id="kept-toggle"
                        aria-expanded=move || open.get().to_string()
                        title="Hosts set to \u{201c}Kept\u{201d}: the server keeps their credential, \
                               sealed with its key, and runs their tunnels and scheduled snippets \
                               with no device on."
                        on:click=toggle
                    >
                        <span class="chevron" aria-hidden="true">{move || if open.get() { "\u{25be}" } else { "\u{25b8}" }}</span>
                        {heading}
                    </button>
                </h3>
                <Show when=move || open.get()>
                    <ul class="rows">{hosts}</ul>
                    <h3>"Scheduled snippets"</h3>
                    <ul class="rows">{schedules}</ul>
                    <Show when=move || draft.with(Option::is_none) && !ssh_hosts().is_empty()>
                        <button class="secondary" on:click=new_schedule>"New scheduled snippet"</button>
                    </Show>
                    {form}
                </Show>
                <Show when=move || error.get().is_some()>
                    <p class="err small" role="alert">{move || error.get()}</p>
                </Show>
            </section>
        </Show>
    }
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
    if let Ok(h) = set_interval_with_handle(load, Duration::from_millis(5_000)) {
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
            let r = server::set_tunnels(&net, host.0, f).await;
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
