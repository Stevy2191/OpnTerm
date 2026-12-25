// SPDX-License-Identifier: GPL-3.0-or-later
//! The hosts' tunnels on the server: the Server page's table (#76) and a
//! host's own list in its editor. The lists are fetched by
//! `server_page::watch`.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::connect::cannot_run;
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::proto::level2::{Tunnel, TunnelForward, TunnelState};
use opnterm_web_core::server;
use opnterm_web_core::session::Net;
use uuid::Uuid;

use crate::app::Ctx;
use crate::server_page::{BUSY, load_work, net_when_free};
use opnterm_web_core::sync::server_page::{
    TUNNELS_EMPTY, TUNNELS_NOTE, TunnelRow, filter_tunnels, tunnel_label, tunnel_rows, tunnels_text,
};

/// A call to the server made by a button.
pub(crate) type Call =
    Box<dyn FnOnce(Net) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>>>>>;

pub(crate) fn ago(then: i64) -> String {
    let s = (browser::unix_ms() / 1000 - then).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

pub(crate) fn host_name(ctx: Ctx, host: Uuid) -> Option<String> {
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

/// The Tunnels table (#117).
#[component]
pub(crate) fn TunnelsOnServer() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let work = ctx.on_server.work;
    let filter = RwSignal::new(String::new());
    // The host whose tunnels the dialog shows: (id, name).
    let tunnels_for = RwSignal::new(None::<(Uuid, String)>);
    let error = RwSignal::new(None::<String>);
    let tunnel_input = RwSignal::new(String::new());
    let load = move || load_work(ctx);
    // Runs `f` on the server, then reloads; an error is shown.
    let act = move |f: Call| {
        leptos::task::spawn_local(async move {
            let done = match net_when_free(ctx).await {
                Some(net) => f(net).await,
                None => Err(BUSY.to_string()),
            };
            let _ = error.try_set(done.err());
            load();
            // Once more a moment later: a tunnel starts and stops on the
            // server's own time (#117).
            set_timeout(load, std::time::Duration::from_millis(1500));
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
        work.with(|k| {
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
    let hosts = move || {
        let all = rows(ctx);
        filter_tunnels(&all, &filter.get())
            .into_iter()
            .map(|r| {
                let host = r.host;
                let tname = r.name.clone();
                let labels = tunnel_label(&r)
                    .map(|(l, warn)| view! { <span class="pill" class:warn=warn>{l}</span> });
                view! {
                    <tr class:orphan=r.orphan>
                        <td class="name">{r.name.clone()}</td>
                        <td class="mono muted">{r.address.clone()}</td>
                        <td class="labels">{labels}</td>
                        <td class="muted">{tunnels_text(r.tunnels)}</td>
                        <td class="act">
                            {r.can_edit.then(|| view! {
                                <button
                                    class="secondary"
                                    on:click=move |_| tunnels_for.set(Some((host, tname.clone())))
                                >
                                    {if r.tunnels == 0 { "Add tunnel" } else { "Tunnels" }}
                                </button>
                            })}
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
                work.with(|k| {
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
    let no_hosts = move || rows(ctx).is_empty();
    view! {
            <section class="server-list" aria-label="Tunnels">
                <div class="server-list-head">
                    <p class="muted small">{TUNNELS_NOTE}</p>
                    <input
                        type="search"
                        class="filter"
                        placeholder="Filter"
                        aria-label="Filter hosts"
                        prop:value=move || filter.get()
                        on:input=move |e| filter.set(event_target_value(&e))
                    />
                </div>
                <Show
                    when=move || !no_hosts()
                    fallback=|| view! { <p class="empty muted">{TUNNELS_EMPTY}</p> }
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
}

/// The Tunnels rows: every SSH host the server can sign in to, and hosts
/// that are gone but still have a tunnel.
fn rows(ctx: Ctx) -> Vec<TunnelRow> {
    ctx.on_server.work.with(|w| {
        w.as_ref()
            .map(|w| {
                tunnel_rows(&crate::schedules::all_places(ctx), &w.tunnels, |h| {
                    host_name(ctx, h)
                })
            })
            .unwrap_or_default()
    })
}

/// A host's tunnels on the server, in its editor's Forwarding tab: a web
/// page can't listen on a port, so a tunnel on the server stands in for a
/// port forward. Each one is changed at once (not with the editor's Save).
#[component]
pub fn HostTunnels(host: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let state = RwSignal::new(None::<Result<Vec<Tunnel>, String>>);
    let error = RwSignal::new(None::<String>);
    let input = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let load = move || {
        leptos::task::spawn_local(async move {
            let Some(net) = net_when_free(ctx).await else {
                return;
            };
            let _ = state.try_set(Some(server::host_tunnels(&net, host.0).await));
        });
    };
    load();
    if let Ok(h) = set_interval_with_handle(load, std::time::Duration::from_millis(5_000)) {
        on_cleanup(move || h.clear());
    }
    let forwards = move || -> Vec<TunnelForward> {
        state.with_untracked(|s| match s {
            Some(Ok(list)) => list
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
        busy.set(true);
        leptos::task::spawn_local(async move {
            let r = match net_when_free(ctx).await {
                Some(net) => crate::run_book::set_server_tunnels(ctx, &net, host.0, f).await,
                None => Err(BUSY.to_string()),
            };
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
    // Why the server can't sign in to it with nobody there.
    let why = move || {
        ctx.with_vault(|v| {
            v.workspaces
                .iter()
                .find_map(|w| w.host(host).map(|h| cannot_run(w, h)))
        })
        .flatten()
        .flatten()
    };
    let body = move || {
        if let Some(why) = why() {
            return view! { <p class="caption">{why}</p> }.into_any();
        }
        match state.get() {
        None => view! { <p class="muted small">"Asking the server\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! {
            <p class="muted small">{format!("The server\u{2019}s tunnels can\u{2019}t be shown: {e}")}</p>
        }
        .into_any(),
        Some(Ok(list)) => {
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
