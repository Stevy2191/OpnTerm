// SPDX-License-Identifier: GPL-3.0-or-later
//! The Discovery tab's Map: the managed switches the server polls over
//! SNMP and what they say is plugged in where
//! (`opnterm_web_core::topology` lays it out; drawn here as SVG in the
//! skin's colours). Admins add, change, poll and remove switches; their
//! SNMP secrets go to the server and never come back.

use leptos::prelude::*;
use opnterm_web_core::discovery::{Switch, Topology};
use opnterm_web_core::server::discovery as api;
use opnterm_web_core::topology::{self as topo, SwitchForm};
use std::rc::Rc;

use crate::app::Ctx;
use crate::discovery::net_when_free;
use crate::modal::{Ask, Dialog, Parts, ask_then, modal, segments};

fn is_admin(ctx: Ctx) -> bool {
    ctx.rev.track();
    ctx.account
        .with_value(|a| a.as_ref().is_some_and(|a| a.user().is_admin))
}

/// Loads the switches and the map.
pub(crate) fn load(ctx: Ctx) {
    let d = ctx.disc;
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        let (s, t) = (api::switches(&n).await, api::topology(&n).await);
        match s {
            Ok(s) => {
                let _ = d.switches.try_set(Some(s));
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
        let _ = d.topology.try_set(Some(t));
    });
}

fn poll(ctx: Ctx, id: uuid::Uuid) {
    let d = ctx.disc;
    d.polling.update(|p| p.push(id));
    leptos::task::spawn_local(async move {
        let Some(n) = net_when_free(ctx).await else {
            return;
        };
        let r = api::poll_switch(&n, id).await;
        let _ = d.polling.try_update(|p| p.retain(|x| *x != id));
        match r {
            Ok(s) => {
                if let Some(e) = &s.error {
                    let _ = d.error.try_set(Some(format!("{}: {e}", s.name)));
                }
                load(ctx);
            }
            Err(e) => {
                let _ = d.error.try_set(Some(e));
            }
        }
    });
}

fn remove(ctx: Ctx, s: &Switch) {
    let d = ctx.disc;
    let id = s.id;
    let q = Ask::text(
        &format!(
            "Remove {}?\n\nThe server stops polling it and forgets its SNMP secret and what it learned.",
            s.name
        ),
        "Remove",
        true,
    );
    ask_then(q, move || {
        leptos::task::spawn_local(async move {
            let Some(n) = net_when_free(ctx).await else {
                return;
            };
            match api::remove_switch(&n, id).await {
                Ok(()) => load(ctx),
                Err(e) => {
                    let _ = d.error.try_set(Some(e));
                }
            }
        });
    });
}

fn edit(ctx: Ctx, s: Option<Switch>) {
    ctx.disc.editing.set(Some(s));
    ctx.open(Dialog::Switch);
}

/// The Map view: the switches, then the drawing.
#[component]
pub(crate) fn MapView() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = ctx.disc;
    if d.switches.get_untracked().is_none() {
        load(ctx);
    }
    let now = RwSignal::new(js_sys::Date::now() as i64);
    let rows = move || {
        let admin = is_admin(ctx);
        let Some(list) = d.switches.get() else {
            return view! { <p class="muted small">"Loading\u{2026}"</p> }.into_any();
        };
        if list.is_empty() {
            let text = if admin {
                "No switches yet. Add a managed switch, with its SNMP community or SNMPv3 user, \
                 and the server reads its LLDP and CDP neighbours and its forwarding table."
            } else {
                "No switches yet. An admin adds them."
            };
            return view! { <p class="muted small" id="no-switches">{text}</p> }.into_any();
        }
        let polling = d.polling.get();
        let t = now.get();
        view! {
            <ul class="disc-switch-list">
                {list.into_iter().map(|s| {
                    let busy = polling.contains(&s.id);
                    let st = StoredValue::new(s.clone());
                    let version = if s.version == opnterm_web_core::discovery::SnmpVersion::V3 { "SNMPv3" } else { "SNMPv2c" };
                    let poll_text = if busy { "Polling\u{2026}".to_string() } else { topo::poll_text(&s, t) };
                    view! {
                        <li class="disc-switch" class:off=s.error.is_some() data-name=s.name.clone()>
                            <span class="grow">
                                <span class="name">{s.sys_name.clone().unwrap_or_else(|| s.name.clone())}</span>
                                <span class="muted small">{format!(" {}:{} \u{b7} {version}", s.address, s.port)}</span>
                                <br />
                                <span class="small switch-poll" class:err=s.error.is_some() && !busy>{poll_text}</span>
                            </span>
                            {admin.then(|| view! {
                                <button type="button" class="secondary switch-poll-now" disabled=busy on:click=move |_| poll(ctx, st.get_value().id)>
                                    "Poll now"
                                </button>
                                <button type="button" class="secondary switch-edit" on:click=move |_| edit(ctx, Some(st.get_value()))>
                                    "Edit\u{2026}"
                                </button>
                                <button type="button" class="link danger switch-remove" on:click=move |_| remove(ctx, &st.get_value())>
                                    "Remove\u{2026}"
                                </button>
                            })}
                        </li>
                    }
                }).collect_view()}
            </ul>
        }
        .into_any()
    };
    let drawing = move || match d.topology.get() {
        None => view! { <p class="muted small">"Loading\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! { <p class="err small">{e}</p> }.into_any(),
        Some(Ok(t)) if t.switches.is_empty() => ().into_any(),
        Some(Ok(t)) => view! { <TopologyMap topology=t /> }.into_any(),
    };
    view! {
        <section class="card disc-switches">
            <div class="disc-card-head">
                <h2>"Switches"</h2>
                <span class="grow"></span>
                <button type="button" class="secondary" id="map-refresh" on:click=move |_| {
                    now.set(js_sys::Date::now() as i64);
                    load(ctx);
                }>"Refresh"</button>
                <Show when=move || is_admin(ctx)>
                    <button type="button" id="add-switch" on:click=move |_| edit(ctx, None)>
                        "Add switch\u{2026}"
                    </button>
                </Show>
            </div>
            {rows}
            <p class="muted small">
                "The server polls each switch every 15 minutes, where the relay\u{2019}s rules allow. \
                 Its SNMP secret is kept encrypted on the server and never shown again."
            </p>
        </section>
        <section class="card disc-map-card">{drawing}</section>
    }
}

/// The drawing.
#[component]
fn TopologyMap(topology: Topology) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let m = topo::layout(&topology);
    let (w, h) = (m.width, m.height);
    let wires = m
        .wires
        .iter()
        .map(|l| view! { <line class="map-wire" x1=l.x1 y1=l.y1 x2=l.x2 y2=l.y2 /> })
        .collect_view();
    let links = m
        .links
        .into_iter()
        .map(|l| {
            view! {
                <g class="map-link">
                    <path d=l.path />
                    <text class="map-link-label" x=l.a.x y=l.a.y text-anchor="middle">{l.a.text}</text>
                    {l.b.map(|b| view! {
                        <text class="map-link-label" x=b.x y=b.y text-anchor="middle">{b.text}</text>
                    })}
                </g>
            }
        })
        .collect_view();
    let boxes = m
        .boxes
        .into_iter()
        .map(|b| {
            let mac = b.mac.clone();
            let pick = move |_| {
                if let Some(m) = &mac {
                    crate::discovery::select_mac(ctx, m);
                }
            };
            let (tx, ty) = (
                b.x + 10.0,
                b.y + if b.sub.is_some() {
                    17.0
                } else {
                    b.h / 2.0 + 4.5
                },
            );
            view! {
                <g class=format!("map-box {}", b.class) data-mac=b.mac.clone() on:click=pick>
                    <title>{b.hint}</title>
                    <rect x=b.x y=b.y width=b.w height=b.h rx="6" />
                    <text class="map-title" x=tx y=ty>{b.title}</text>
                    {b.sub.map(|s| view! { <text class="map-sub" x=tx y=b.y + 32.0>{s}</text> })}
                </g>
            }
        })
        .collect_view();
    view! {
        <div class="disc-map-scroll">
            <svg
                class="topology-map"
                id="topology-map"
                viewBox=format!("0 0 {w:.0} {h:.0}")
                width=format!("{w:.0}")
                height=format!("{h:.0}")
                role="img"
                aria-label="Map of the switches and what is plugged into them"
            >
                {wires}
                {links}
                {boxes}
            </svg>
        </div>
    }
}

/// Add switch… and Edit…: admins only.
#[component]
pub(crate) fn SwitchDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Switch;
    let Some(editing) = ctx.disc.editing.get_untracked() else {
        return crate::editors::locked(me);
    };
    let id = editing.as_ref().map(|s| s.id);
    let saved = editing.is_some();
    let f = editing
        .as_ref()
        .map(SwitchForm::of)
        .unwrap_or_else(|| SwitchForm {
            port: "161".into(),
            auth: "sha256".into(),
            privacy: "aes".into(),
            ..SwitchForm::default()
        });
    let form = RwSignal::new(f.clone());
    let version = RwSignal::new(if f.v3 { "v3" } else { "v2c" }.to_string());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let save = move || {
        if busy.get_untracked() {
            return;
        }
        error.set(None);
        let mut f = form.get_untracked();
        f.v3 = version.get_untracked() == "v3";
        let req = match f.request() {
            Ok(r) => r,
            Err(e) => return error.set(Some(e)),
        };
        busy.set(true);
        leptos::task::spawn_local(async move {
            let Some(n) = net_when_free(ctx).await else {
                let _ = busy.try_set(false);
                return;
            };
            let r = api::save_switch(&n, id, &req).await;
            let _ = busy.try_set(false);
            match r {
                Ok(s) => {
                    ctx.close(me);
                    ctx.disc.editing.set(None);
                    ctx.note.set(Some("Saved; the server polls it now".into()));
                    load(ctx);
                    // Its first poll takes a moment: the map follows.
                    poll(ctx, s.id);
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    let text = move |label: &'static str,
                     id: &'static str,
                     get: fn(&SwitchForm) -> String,
                     set: fn(&mut SwitchForm, String),
                     placeholder: &'static str| {
        view! {
            <label class="field">
                <span class="caption">{label}</span>
                <input
                    id=id
                    type="text"
                    autocomplete="off"
                    spellcheck="false"
                    placeholder=placeholder
                    prop:value=move || form.with(get)
                    on:input=move |ev| form.update(|f| set(f, event_target_value(&ev)))
                />
            </label>
        }
    };
    let secret = move |label: &'static str,
                       id: &'static str,
                       get: fn(&SwitchForm) -> String,
                       set: fn(&mut SwitchForm, String)| {
        let placeholder = if saved {
            "Saved; type a new one to change it"
        } else {
            ""
        };
        view! {
            <label class="field">
                <span class="caption">{label}</span>
                <input
                    id=id
                    type="password"
                    autocomplete="new-password"
                    placeholder=placeholder
                    prop:value=move || form.with(get)
                    on:input=move |ev| form.update(|f| set(f, event_target_value(&ev)))
                />
            </label>
        }
    };
    let choice = move |label: &'static str,
                       id: &'static str,
                       options: &'static [(&'static str, &'static str)],
                       get: fn(&SwitchForm) -> String,
                       set: fn(&mut SwitchForm, String)| {
        view! {
            <label class="field">
                <span class="caption">{label}</span>
                <select id=id on:change=move |ev| form.update(|f| set(f, event_target_value(&ev)))>
                    {options.iter().map(|(v, l)| {
                        let sel = form.with_untracked(get) == *v;
                        view! { <option value=*v selected=sel>{*l}</option> }
                    }).collect_view()}
                </select>
            </label>
        }
    };
    let body = view! {
        {text("Name", "switch-name", |f| f.name.clone(), |f, v| f.name = v, "Core switch")}
        <div class="row2">
            {text("IP address", "switch-address", |f| f.address.clone(), |f, v| f.address = v, "10.0.0.2")}
            {text("SNMP port", "switch-port", |f| f.port.clone(), |f, v| f.port = v, "161")}
        </div>
        {segments(
            "SNMP version",
            version,
            || vec![("v2c".into(), "v2c (community)".into()), ("v3".into(), "v3 (user)".into())],
            &[],
            None,
            None,
        )}
        <Show when=move || version.get() == "v2c">
            {secret("Community", "switch-community", |f| f.community.clone(), |f, v| f.community = v)}
        </Show>
        <Show when=move || version.get() == "v3">
            {text("User", "switch-user", |f| f.user.clone(), |f, v| f.user = v, "")}
            <div class="row2">
                {choice("Authentication", "switch-auth", &[("sha256", "SHA-256"), ("sha", "SHA-1"), ("", "None")], |f| f.auth.clone(), |f, v| f.auth = v)}
                {secret("Authentication password", "switch-auth-password", |f| f.auth_password.clone(), |f, v| f.auth_password = v)}
            </div>
            <div class="row2">
                {choice("Privacy", "switch-privacy", &[("aes", "AES-128"), ("", "None")], |f| f.privacy.clone(), |f, v| f.privacy = v)}
                {secret("Privacy password", "switch-privacy-password", |f| f.privacy_password.clone(), |f, v| f.privacy_password = v)}
            </div>
        </Show>
        <p class="muted small">
            "Read-only access is enough. The server reads LLDP-MIB, CISCO-CDP-MIB, IF-MIB and the \
             bridge tables; it keeps the secret encrypted with its own key and never sends it back."
        </p>
    };
    let title = if saved { "Edit switch" } else { "Add switch" };
    modal(Parts {
        title: Signal::derive(move || title.to_string()),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 520,
        class: "switch-dialog",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((Signal::derive(|| "Save".to_string()), busy.into())),
        on_save: Rc::new(save),
        on_close: Rc::new(move || {
            ctx.close(me);
            ctx.disc.editing.set(None);
        }),
        fixed: false,
    })
    .into_any()
}
