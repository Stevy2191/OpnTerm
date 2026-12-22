// SPDX-License-Identifier: GPL-3.0-or-later
//! "Kept on the server" (level 2): the hosts whose credential the server
//! keeps (Forget), and a host's tunnels on the server. On the Server page
//! (#76); the lists are fetched by `server_page::watch`.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::connect::cannot_run;
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::proto::level2::{Tunnel, TunnelForward, TunnelState};
use opnterm_web_core::server;
use opnterm_web_core::session::Net;
use uuid::Uuid;

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::server_page::{load_kept, net};
use opnterm_web_core::sync::server_page::{
    KEPT_EMPTY, KeptRow, filter_kept, kept_labels, kept_rows, tunnels_text,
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

/// The Kept hosts table (#117).
#[component]
pub(crate) fn KeptHosts() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let kept = ctx.on_server.kept;
    let filter = RwSignal::new(String::new());
    // The host whose tunnels the dialog shows: (id, name).
    let tunnels_for = RwSignal::new(None::<(Uuid, String)>);
    let error = RwSignal::new(None::<String>);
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
    let no_hosts =
        move || kept.with(|k| k.as_ref().is_none_or(|k| k.stored.credentials.is_empty()));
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
