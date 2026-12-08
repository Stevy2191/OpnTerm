// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dashboard and each host's Metrics page, from the server's
//! monitoring (`opnterm_web_core::metrics`): a browser cannot check hosts
//! itself, so these show what the server collected. Refreshed every
//! minute while shown (the server checks every minute).

use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::folds::Folds;
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::metrics::ServerMetrics;
use opnterm_web_core::metrics::{
    self, Badge, DashGroup, Dashboard, Figure, History, Row, Span, Unchecked, age_text,
    container_text, folds_from_json, folds_to_json, group_by_folder, percent_text, size_text,
    uptime_text,
};
use opnterm_web_core::session::Net;

use crate::app::{Ctx, Pane};

/// How often the figures are fetched again while shown.
const REFRESH: Duration = Duration::from_secs(60);
/// The graphs' drawing size (scaled to the page's width).
const GRAPH_W: f64 = 600.0;
const GRAPH_H: f64 = 100.0;

/// The server's latest figures, shared by the Dashboard's two halves and
/// the Metrics page.
#[derive(Clone, Copy)]
pub(crate) struct Monitor {
    /// `None` before the first answer.
    pub(crate) data: RwSignal<Option<Result<ServerMetrics, String>>>,
}

impl Monitor {
    pub(crate) fn new() -> Self {
        Monitor {
            data: RwSignal::new(None),
        }
    }
}

fn net(ctx: Ctx) -> Option<Net> {
    let shared = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared()))?;
    Some(Net {
        client: Rc::new(crate::app::client()),
        shared,
    })
}

fn error_text(e: String) -> String {
    format!("Could not load the figures: {e}")
}

/// Fetches the latest figures now and every minute while the calling
/// component is mounted (the sidebar, for its status dots and the
/// Dashboard).
pub(crate) fn poll(ctx: Ctx, monitor: Monitor) {
    let loading = StoredValue::new(false);
    let load = move || {
        if loading.get_value() {
            return;
        }
        let Some(net) = net(ctx) else { return };
        loading.set_value(true);
        leptos::task::spawn_local(async move {
            let r = opnterm_web_core::server::metrics(&net)
                .await
                .map_err(error_text);
            // Gone meanwhile (locked, signed out): dropped.
            let _ = monitor.data.try_set(Some(r));
            let _ = loading.try_set_value(false);
        });
    };
    // The first figures as soon as the account is free (right after
    // signing in, a sync has it).
    Effect::new(move |_| {
        ctx.rev.track();
        if monitor.data.with_untracked(Option::is_none) {
            load();
        }
    });
    if let Ok(h) = set_interval_with_handle(load, REFRESH) {
        on_cleanup(move || h.clear());
    }
}

/// The Dashboard of the shown workspace.
fn model(ctx: Ctx, monitor: Monitor) -> Option<Result<Dashboard, String>> {
    let now = browser::unix_ms();
    monitor.data.with(|d| {
        d.as_ref().map(|r| match r {
            Ok(m) => Ok(ctx
                .with_ws_tracked(|w| metrics::dashboard(w, m, "", now))
                .unwrap_or_default()),
            Err(e) => Err(e.clone()),
        })
    })
}

fn badge_view(badge: Badge, stale: bool, at_ms: i64) -> impl IntoView {
    let (text, tone) = if stale {
        ("Last known", "warn")
    } else {
        (badge.text(), badge.tone())
    };
    let title = format!(
        "Checked by the server {}",
        age_text(browser::unix_ms() - at_ms)
    );
    view! { <span class=format!("pill {tone}") title=title>{text}</span> }
}

fn meter(pct: Option<u8>) -> impl IntoView {
    let tone = match pct {
        Some(p) if p >= 90 => "err",
        Some(p) if p >= 75 => "warn",
        _ => "ok",
    };
    view! {
        <span class="meter">
            <span class=format!("fill {tone}") style:width=format!("{}%", pct.unwrap_or(0))></span>
        </span>
        <span class="num">{percent_text(pct.map(f64::from))}</span>
    }
}

/// The Dashboard's top: how many hosts and how many need attention, and,
/// when the server lacks some hosts' logins, the way to hand them over.
#[component]
pub(crate) fn DashboardSide() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    let dash = move || model(ctx, monitor).and_then(Result::ok);
    view! {
        <div class="dash-cards">
            <div class="dash-card" id="dash-hosts-total">
                <span class="num">{move || dash().map_or("\u{2014}".into(), |d| {
                    (d.rows.len() + d.not_checked).to_string()
                })}</span>
                <span class="muted small">{move || dash().map_or(String::new(), |d| {
                    let mut t = format!("hosts \u{b7} {} online", d.online);
                    if d.not_checked > 0 {
                        t.push_str(&format!(" \u{b7} {} not checked", d.not_checked));
                    }
                    t
                })}</span>
            </div>
            <div
                class="dash-card"
                id="dash-attention"
                class:warn=move || dash().is_some_and(|d| d.attention > 0)
            >
                <span class="num">{move || dash().map_or("\u{2014}".into(), |d| d.attention.to_string())}</span>
                <span class="muted small">"need attention"</span>
            </div>
        </div>
        <KeepLogins />
    }
}

/// "N hosts aren't checked: the server doesn't have their logins" and the
/// one button that keeps them there (after saying so), instead of opening
/// a session to each.
#[component]
fn KeepLogins() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    let waiting = move || {
        model(ctx, monitor)
            .and_then(Result::ok)
            .map(|d| {
                d.unchecked
                    .into_iter()
                    .filter(|(_, _, why)| *why == Unchecked::NoCredential)
                    .map(|(id, name, _)| (id, name))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let asking = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let failed = RwSignal::new(Vec::<String>::new());
    let go = move |_| {
        let hosts = waiting();
        let Some(net) = net(ctx) else { return };
        busy.set(true);
        failed.set(Vec::new());
        leptos::task::spawn_local(async move {
            let mut bad = Vec::new();
            for (id, name) in hosts {
                let plan = ctx
                    .with_ws(|w| opnterm_web_core::connect::plan(w, id, &[]))
                    .ok_or_else(|| "the workspace is locked".to_string())
                    .and_then(|p| p.map_err(|e| e.to_string()));
                let r = match plan {
                    Ok(plan) => opnterm_web_core::server::keep_for_checks(&net, &plan).await,
                    Err(e) => Err(e),
                };
                if let Err(e) = r {
                    bad.push(format!("{name}: {e}"));
                }
            }
            // The server lists them as waiting for their first check now.
            let r = opnterm_web_core::server::metrics(&net)
                .await
                .map_err(error_text);
            let _ = monitor.data.try_set(Some(r));
            let _ = failed.try_set(bad);
            let _ = busy.try_set(false);
            let _ = asking.try_set(false);
        });
    };
    view! {
        <Show when=move || !waiting().is_empty() || !failed.with(Vec::is_empty)>
            <div class="dash-keep" id="dash-keep">
                {move || {
                    let n = waiting().len();
                    (n > 0).then(|| view! {
                        <p class="small">
                            {format!(
                                "{n} {} checked: the server doesn\u{2019}t have {} login yet.",
                                if n == 1 { "host isn\u{2019}t" } else { "hosts aren\u{2019}t" },
                                if n == 1 { "its" } else { "their" },
                            )}
                        </p>
                    })
                }}
                <Show when=move || asking.get()>
                    <p class="small muted">
                        "Their logins are kept on the server, sealed to its key, so it can sign \
                         in and check them every minute. Each host\u{2019}s settings can stop \
                         this again (Run sessions on the server)."
                    </p>
                </Show>
                <div class="actions">
                    <Show
                        when=move || asking.get()
                        fallback=move || view! {
                            <Show when=move || !waiting().is_empty()>
                                <button type="button" class="keep-logins" on:click=move |_| asking.set(true)>
                                    "Let the server check them\u{2026}"
                                </button>
                            </Show>
                        }
                    >
                        <button type="button" class="keep-logins-yes" disabled=move || busy.get() on:click=go>
                            {move || if busy.get() { "Handing over\u{2026}" } else { "Keep their logins on the server" }}
                        </button>
                        <button type="button" class="secondary" disabled=move || busy.get() on:click=move |_| asking.set(false)>
                            "Cancel"
                        </button>
                    </Show>
                </div>
                <ul class="err small keep-failed">
                    {move || failed.get().into_iter().map(|f| view! { <li>{f}</li> }).collect_view()}
                </ul>
            </div>
        </Show>
    }
}

/// Where the Dashboard's Cards or Table choice is kept in this browser.
const LAYOUT_KEY: &str = "opnterm.dashboard-layout";
/// "folder" or "none": how the Dashboard groups its hosts (#100).
const GROUP_KEY: &str = "opnterm.dashboard-group";
/// Which groups are collapsed ([`folds_to_json`]).
const FOLDS_KEY: &str = "opnterm.dashboard-folds";

fn stored(key: &str) -> Option<String> {
    storage().and_then(|s| s.get_item(key).ok().flatten())
}

fn store(key: &str, value: &str) {
    if let Some(s) = storage() {
        let _ = s.set_item(key, value);
    }
}

/// The Dashboard table's column titles.
fn table_head() -> impl IntoView {
    view! {
        <thead>
            <tr>
                <th>"Host"</th>
                <th>"Status"</th>
                <th>"CPU"</th>
                <th>"Memory"</th>
                <th>"Disk"</th>
                <th>"Uptime"</th>
            </tr>
        </thead>
    }
}

/// A group's header: its name and counts (down hosts and those needing
/// attention in red, so collapsing hides nothing wrong); a click opens or
/// collapses it.
fn group_header(g: &DashGroup, collapsed: bool, folds: RwSignal<Folds>) -> AnyView {
    let key = g.key.clone();
    let toggle = move |_| {
        folds.update(|f| f.toggle(&key));
        store(FOLDS_KEY, &folds_to_json(&folds.get_untracked()));
    };
    let counts = g
        .counts()
        .into_iter()
        .enumerate()
        .map(|(i, (text, problem))| {
            view! {
                {(i > 0).then_some(" \u{b7} ")}
                <span class:err=problem>{text}</span>
            }
        })
        .collect_view();
    view! {
        <button
            type="button"
            class="dash-group"
            aria-expanded=(!collapsed).to_string()
            on:click=toggle
        >
            <span class="dash-group-arrow">{if collapsed { "\u{25b8}" } else { "\u{25be}" }}</span>
            <span class="dash-group-title">{g.title.clone()}</span>
            <span class="muted small">{counts}</span>
        </button>
    }
    .into_any()
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// A bar with its label and figure, on a host's card.
fn card_meter(label: &'static str, pct: Option<u8>, text: Option<String>) -> impl IntoView {
    view! {
        <div class="hc-meter">
            <span class="muted small">{label}</span>
            {meter(pct)}
            {text.map(|t| view! { <span class="muted small hc-sub">{t}</span> })}
        </div>
    }
}

/// One host's card (#67, as in the app): its status, CPU, memory and disk,
/// the fullest disk, Docker and uptime; what needs attention on top. A
/// click opens its Metrics.
fn host_card(ctx: Ctx, r: Row) -> impl IntoView {
    let id = r.host;
    let fullest = r.fullest.clone();
    let docker = r.docker.map(|(ok, all)| format!("{ok}/{all} healthy"));
    let uptime = r.uptime_secs.map(uptime_text);
    let note = r.issue.map(str::to_string);
    let attention = (!r.attention.is_empty()).then(|| r.attention.join(", "));
    let needs = attention.is_some();
    let tone = match r.badge.tone() {
        "ok" if attention.is_some() => "warn",
        t => t,
    };
    view! {
        <article
            class=format!("host-card {tone}")
            class:attention=needs
            tabindex="0"
            on:click=move |_| ctx.show_metrics(id)
            on:keydown=move |e: web_sys::KeyboardEvent| if e.key() == "Enter" { ctx.show_metrics(id) }
        >
            <header>
                <span class="hc-name">{r.name.clone()}</span>
                {badge_view(r.badge, r.stale, r.at_ms)}
            </header>
            <div class="muted small mono hc-addr">{r.address.clone()}</div>
            {attention.map(|a| view! { <div class="hc-attention small" role="status">{format!("\u{26a0} {a}")}</div> })}
            {note.map(|n| view! { <div class="muted small">{n}</div> })}
            {card_meter("CPU", r.cpu.map(|c| c.clamp(0.0, 100.0) as u8), None)}
            {card_meter("Memory", r.mem, None)}
            {card_meter(
                "Disk",
                r.disk,
                fullest.map(|(m, p)| format!("fullest: {m} {p} %")),
            )}
            <footer class="muted small">
                <span>{uptime.map(|u| format!("up {u}")).unwrap_or_else(|| "\u{2014}".into())}</span>
                {docker.map(|d| view! { <span>{format!("Docker {d}")}</span> })}
            </footer>
        </article>
    }
}

/// What a host the server doesn't check offers: its editor (settings or
/// network rules), or a terminal (which hands its login over too).
fn unchecked_action(ctx: Ctx, id: HostId, why: &Unchecked) -> Option<AnyView> {
    match why {
        Unchecked::Settings | Unchecked::Refused(_) => Some(
            view! {
                <button
                    type="button"
                    class="secondary small"
                    title="Open the host editor at Collect metrics"
                    on:click=move |ev| {
                        ev.stop_propagation();
                        ctx.open(crate::modal::Dialog::Host { id: Some(id), folder: None })
                    }
                >
                    {if *why == Unchecked::Settings { "Set up\u{2026}" } else { "Edit\u{2026}" }}
                </button>
            }
            .into_any(),
        ),
        Unchecked::NoCredential
        | Unchecked::Server(_)
        | Unchecked::MonitoringOff
        | Unchecked::FirstCheck => None,
    }
}

/// The card of a host the server doesn't check: its name and why.
fn unchecked_card(
    ctx: Ctx,
    id: HostId,
    name: String,
    address: String,
    why: Unchecked,
) -> impl IntoView {
    let action = unchecked_action(ctx, id, &why);
    let pill = if why == Unchecked::FirstCheck {
        "Checking soon"
    } else {
        "Not checked"
    };
    view! {
        <article class="host-card off unchecked-row">
            <header>
                <span class="hc-name name">{name}</span>
                <span class="pill">{pill}</span>
            </header>
            <div class="muted small mono hc-addr">{address}</div>
            <div class="why muted small">{why.text()}</div>
            {action}
        </article>
    }
}

/// The Dashboard's hosts: every host of the workspace, as cards (the
/// default, as in the app) or a table; those the server checks first.
#[component]
pub(crate) fn DashboardTable() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    let cards = RwSignal::new(
        storage()
            .and_then(|s| s.get_item(LAYOUT_KEY).ok().flatten())
            .as_deref()
            != Some("table"),
    );
    let set_layout = move |as_cards: bool| {
        cards.set(as_cards);
        if let Some(s) = storage() {
            let _ = s.set_item(LAYOUT_KEY, if as_cards { "cards" } else { "table" });
        }
    };
    // Grouped by folder unless chosen otherwise, as in the app.
    let by_folder = RwSignal::new(stored(GROUP_KEY).as_deref() != Some("none"));
    let set_grouping = move |folder: bool| {
        by_folder.set(folder);
        store(GROUP_KEY, if folder { "folder" } else { "none" });
    };
    let folds =
        RwSignal::new(stored(FOLDS_KEY).map_or_else(Folds::default, |t| folds_from_json(&t)));
    let save_folds = move |f: &mut dyn FnMut(&mut Folds)| {
        folds.update(|v| f(v));
        store(FOLDS_KEY, &folds_to_json(&folds.get_untracked()));
    };
    // The groups shown now, for Collapse all and Expand all.
    let group_keys = move || -> Vec<String> {
        match model(ctx, monitor) {
            Some(Ok(d)) => ctx
                .with_ws(|w| group_by_folder(w, d))
                .unwrap_or_default()
                .into_iter()
                .map(|g| g.key)
                .collect(),
            _ => Vec::new(),
        }
    };
    let set_all = move |collapsed: bool| {
        let keys = group_keys();
        save_folds(&mut |f| f.set_all(keys.iter().map(String::as_str), collapsed));
    };
    let address_of = move |id: HostId| {
        ctx.with_ws(|w| w.host(id).map(|h| h.address.clone()))
            .flatten()
            .unwrap_or_default()
    };
    let row_view = move |r: Row| {
        let id = r.host;
        let docker = r.docker.map(|(ok, all)| format!("{ok}/{all}"));
        let attention = (!r.attention.is_empty()).then(|| r.attention.join(", "));
        let needs = attention.is_some();
        let note = r.issue.map(str::to_string).or_else(|| {
            r.fullest
                .as_ref()
                .filter(|(_, p)| *p >= 75)
                .map(|(m, p)| format!("Fullest: {m} {p} %"))
        });
        view! {
            <tr class="dash-row" class:attention=needs on:click=move |_| ctx.show_metrics(id)>
                <td>
                    <button class="link" on:click=move |_| ctx.show_metrics(id)>
                        {r.name.clone()}
                    </button>
                    <div class="muted small">{r.address.clone()}</div>
                    {attention.map(|a| view! { <div class="hc-attention small">{format!("\u{26a0} {a}")}</div> })}
                    {note.map(|n| view! { <div class="muted small">{n}</div> })}
                </td>
                <td>{badge_view(r.badge, r.stale, r.at_ms)}</td>
                <td class="metric">{meter(r.cpu.map(|c| c.clamp(0.0, 100.0) as u8))}</td>
                <td class="metric">{meter(r.mem)}</td>
                <td class="metric">{meter(r.disk)}</td>
                <td class="muted small">
                    {r.uptime_secs.map(uptime_text).unwrap_or_else(|| "\u{2014}".into())}
                    {docker.map(|d| view! { <div>{format!("Docker {d}")}</div> })}
                </td>
            </tr>
        }
    };
    let unchecked_row = move |id: HostId, name: String, why: Unchecked| {
        let action = unchecked_action(ctx, id, &why);
        view! {
            <tr class="dash-row unchecked-row">
                <td>
                    <span class="name">{name}</span>
                    <div class="muted small">{address_of(id)}</div>
                </td>
                <td><span class="pill">"Not checked"</span></td>
                <td colspan="4" class="muted small"><span class="why">{why.text()}</span> {action}</td>
            </tr>
        }
    };
    view! {
        <div class="dash-head">
            <span class="muted small dash-updated">{move || {
                model(ctx, monitor)
                    .and_then(Result::ok)
                    .and_then(|d| d.last_ms)
                    .map(|t| format!("Updated {}", age_text(browser::unix_ms() - t)))
                    .unwrap_or_default()
            }}</span>
            <div class="segs dash-layout" role="group" aria-label="Show the hosts as">
                <button
                    type="button"
                    class="seg"
                    class:current=move || cards.get()
                    aria-pressed=move || cards.get().to_string()
                    on:click=move |_| set_layout(true)
                >
                    "Cards"
                </button>
                <button
                    type="button"
                    class="seg"
                    class:current=move || !cards.get()
                    aria-pressed=move || (!cards.get()).to_string()
                    on:click=move |_| set_layout(false)
                >
                    "Table"
                </button>
            </div>
            <div class="segs dash-grouping" role="group" aria-label="Group the hosts by">
                <button
                    type="button"
                    class="seg"
                    class:current=move || by_folder.get()
                    aria-pressed=move || by_folder.get().to_string()
                    on:click=move |_| set_grouping(true)
                >
                    "By folder"
                </button>
                <button
                    type="button"
                    class="seg"
                    class:current=move || !by_folder.get()
                    aria-pressed=move || (!by_folder.get()).to_string()
                    on:click=move |_| set_grouping(false)
                >
                    "No groups"
                </button>
            </div>
            <Show when=move || by_folder.get()>
                <div class="segs dash-folding" role="group" aria-label="Collapse groups">
                    <button type="button" class="seg" id="dash-collapse-all" on:click=move |_| set_all(true)>
                        "Collapse all"
                    </button>
                    <button type="button" class="seg" id="dash-expand-all" on:click=move |_| set_all(false)>
                        "Expand all"
                    </button>
                    <button
                        type="button"
                        class="seg"
                        id="dash-start-collapsed"
                        title="New groups start collapsed, showing their counts; groups you open stay open"
                        class:current=move || folds.with(|f| f.start_collapsed)
                        aria-pressed=move || folds.with(|f| f.start_collapsed).to_string()
                        on:click=move |_| save_folds(&mut |f| f.start_collapsed = !f.start_collapsed)
                    >
                        "Start collapsed"
                    </button>
                </div>
            </Show>
        </div>
        {move || match model(ctx, monitor) {
            None => view! { <p class="muted">"Loading\u{2026}"</p> }.into_any(),
            Some(Err(e)) => view! { <p class="err">{e}</p> }.into_any(),
            Some(Ok(d)) if d.rows.is_empty() && d.unchecked.is_empty() => {
                // A workspace with no hosts at all: where to start.
                match ctx.workspace_id() {
                    Some(ws) => view! {
                        <div class="dash-empty">
                            <p class="muted">
                                "No hosts in this workspace yet. Add one, bring them in from \
                                 an SSH config, or let the server find them on its network."
                            </p>
                            {crate::frame::getting_started(ctx, ws)}
                        </div>
                    }
                    .into_any(),
                    None => ().into_any(),
                }
            }
            Some(Ok(d)) if by_folder.get() => {
                let groups = ctx.with_ws_tracked(|w| group_by_folder(w, d)).unwrap_or_default();
                let as_cards = cards.get();
                let f = folds.get();
                groups
                    .into_iter()
                    .map(|g| {
                        let collapsed = f.is_collapsed(&g.key);
                        let header = group_header(&g, collapsed, folds);
                        let body = (!collapsed).then(|| {
                            if as_cards {
                                view! {
                                    <div class="host-cards">
                                        {g.rows.into_iter().map(|r| host_card(ctx, r)).collect_view()}
                                        {g.unchecked
                                            .into_iter()
                                            .map(|(id, name, why)| unchecked_card(ctx, id, name, address_of(id), why))
                                            .collect_view()}
                                    </div>
                                }
                                .into_any()
                            } else {
                                view! {
                                    <div class="table-wrap">
                                        <table class="dash-table">
                                            {table_head()}
                                            <tbody>
                                                {g.rows.into_iter().map(row_view).collect_view()}
                                                {g.unchecked
                                                    .into_iter()
                                                    .map(|(id, name, why)| unchecked_row(id, name, why))
                                                    .collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }
                                .into_any()
                            }
                        });
                        view! { <section class="dash-group-box">{header}{body}</section> }
                    })
                    .collect_view()
                    .into_any()
            }
            Some(Ok(d)) => {
                if cards.get() {
                    return view! {
                        <div class="host-cards">
                            {d.rows.into_iter().map(|r| host_card(ctx, r)).collect_view()}
                            {d.unchecked
                                .into_iter()
                                .map(|(id, name, why)| unchecked_card(ctx, id, name, address_of(id), why))
                                .collect_view()}
                        </div>
                    }
                    .into_any();
                }
                view! {
                    <div class="table-wrap">
                        <table class="dash-table">
                            {table_head()}
                            <tbody>
                                {d.rows.into_iter().map(row_view).collect_view()}
                                {d.unchecked
                                    .into_iter()
                                    .map(|(id, name, why)| unchecked_row(id, name, why))
                                    .collect_view()}
                            </tbody>
                        </table>
                    </div>
                }
                .into_any()
            }
        }}
    }
}

/// One graph of the Metrics page. Pointing at it shows the figure and
/// the time under the pointer.
fn graph(label: &'static str, values: Vec<Option<f64>>, span: Span, now: i64) -> impl IntoView {
    let latest = values.iter().rev().find_map(|v| *v);
    let lines = metrics::lines(&values, span.bridge_buckets(), GRAPH_W, GRAPH_H);
    let empty = lines.is_empty();
    let n = values.len();
    let values = std::sync::Arc::new(values);
    let hover = RwSignal::new(None::<usize>);
    let point = move |ev: leptos::ev::MouseEvent| {
        use wasm_bindgen::JsCast;
        let Some(el) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        let rect = el.get_bounding_client_rect();
        if rect.width() <= 0.0 || n < 2 {
            return;
        }
        let x = ((f64::from(ev.client_x()) - rect.left()) / rect.width()).clamp(0.0, 1.0);
        hover.set(Some((x * (n - 1) as f64).round() as usize));
    };
    let at_x = move |i: usize| i as f64 / (n.max(2) - 1) as f64 * GRAPH_W;
    let vals = values.clone();
    let readout = move || match hover.get() {
        Some(i) => {
            let when = metrics::time_text(
                metrics::bucket_start_ms(span, now, i),
                i32::from(browser::utc_offset_minutes()),
                span,
            );
            match vals.get(i).copied().flatten() {
                Some(v) => format!("{} at {when}", percent_text(Some(v))),
                None => format!("no figure at {when}"),
            }
        }
        None => percent_text(latest),
    };
    let vals = values.clone();
    let marker = move || {
        hover.get().map(|i| {
            let x = at_x(i);
            let dot = vals.get(i).copied().flatten().map(|v| {
                let y = GRAPH_H - v.clamp(0.0, 100.0) / 100.0 * GRAPH_H;
                view! { <line class="dot" x1=x x2=x y1=y y2=y></line> }
            });
            view! {
                <line class="cursor" x1=x x2=x y1="0" y2=GRAPH_H.to_string()></line>
                {dot}
            }
        })
    };
    view! {
        <div class="graph">
            <div class="graph-head">
                <span>{label}</span>
                <span class="num" class:hovering=move || hover.get().is_some()>{readout}</span>
            </div>
            <svg
                viewBox=format!("0 0 {GRAPH_W} {GRAPH_H}")
                preserveAspectRatio="none"
                role="img"
                aria-label=format!("{label} over the last {}", span.label())
                on:mousemove=point
                on:mouseleave=move |_| hover.set(None)
            >
                <line class="grid" x1="0" y1="50" x2=GRAPH_W.to_string() y2="50"></line>
                {lines
                    .into_iter()
                    .map(|points| view! { <polyline class="line" points=points></polyline> })
                    .collect_view()}
                {marker}
            </svg>
            {empty.then(|| view! { <p class="muted small">"No figures for this range."</p> })}
        </div>
    }
}

/// A host's Metrics page: what needs attention, summary cards, the
/// graphs, then the disks and containers (#84).
#[component]
pub(crate) fn HostMetrics(id: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    poll(ctx, monitor);
    let span = RwSignal::new(Span::Hour);
    let history = RwSignal::new(History::default());
    let history_error = RwSignal::new(None::<String>);
    let fetching = StoredValue::new(false);
    let fetch = move || {
        if fetching.get_value() {
            return;
        }
        let Some(net) = net(ctx) else { return };
        let since =
            history.with_untracked(|h| h.since(span.get_untracked().start_ms(browser::unix_ms())));
        fetching.set_value(true);
        leptos::task::spawn_local(async move {
            let r = opnterm_web_core::server::metrics_history(&net, id.0, since).await;
            fetching.try_set_value(false);
            match r {
                Ok(samples) => {
                    history.try_update(|h| h.add(since, &samples));
                    let _ = history_error.try_set(None);
                }
                Err(e) => {
                    let _ = history_error.try_set(Some(e));
                }
            }
        });
    };
    Effect::new(move |_| {
        span.track();
        fetch();
    });
    if let Ok(h) = set_interval_with_handle(fetch, REFRESH) {
        on_cleanup(move || h.clear());
    }
    let name = move || {
        ctx.with_ws_tracked(|w| w.host(id).map(|h| h.name.clone()))
            .flatten()
            .unwrap_or_else(|| "This host".into())
    };
    // The host's row, or why the server does not check it.
    let row = move || -> Option<Result<Result<Row, String>, String>> {
        model(ctx, monitor).map(|r| {
            r.map(|d| match d.rows.into_iter().find(|r| r.host == id) {
                Some(r) => Ok(r),
                None => Err(d
                    .unchecked
                    .into_iter()
                    .find(|u| u.0 == id)
                    .map_or_else(|| Unchecked::Settings.text(), |u| u.2.text())),
            })
        })
    };
    let shown = move || row().and_then(Result::ok).and_then(Result::ok);
    let graphs = move || {
        let s = span.get();
        let now = browser::unix_ms();
        history.with(|h| {
            [
                ("CPU", Figure::Cpu),
                ("Memory", Figure::Mem),
                ("All disks", Figure::Disk),
            ]
            .into_iter()
            .map(|(label, f)| graph(label, metrics::buckets(h.points(), f, s, now), s, now))
            .collect_view()
        })
    };
    view! {
        <div class="metrics-head">
            <h2>{name}</h2>
            {move || shown().map(|r| view! {
                {badge_view(r.badge, r.stale, r.at_ms)}
                <span class="muted small">{format!("Checked {}", age_text(browser::unix_ms() - r.at_ms))}</span>
            })}
            <span class="spacer"></span>
            <button class="secondary" on:click=move |_| ctx.pane.set(Pane::Dashboard)>
                "Dashboard"
            </button>
            <button class="secondary" on:click=move |_| {
                ctx.open(crate::modal::Dialog::Host { id: Some(id), folder: None })
            }>"Edit host"</button>
        </div>
        {move || shown().and_then(|r| {
            let p = r.sample.probe.as_ref();
            metrics::system_text(p.and_then(|p| p.os_name.as_deref()), r.os.as_deref())
        }).map(|t| view! { <p class="muted small metrics-system" id="metrics-system">{t}</p> })}
        {move || match row() {
            None => view! { <p class="muted">"Loading\u{2026}"</p> }.into_any(),
            Some(Err(e)) => view! { <p class="err">{e}</p> }.into_any(),
            Some(Ok(Err(why))) => view! { <p class="muted">{why}</p> }.into_any(),
            Some(Ok(Ok(r))) => summary(r).into_any(),
        }}
        <div class="seg-row" role="group" aria-label="Range">
            {Span::ALL
                .into_iter()
                .map(|s| view! {
                    <button
                        class="seg"
                        class:current=move || span.get() == s
                        aria-pressed=move || (span.get() == s).to_string()
                        on:click=move |_| span.set(s)
                    >
                        {s.label()}
                    </button>
                })
                .collect_view()}
        </div>
        <Show when=move || history_error.get().is_some()>
            <p class="err small">{move || history_error.get().map(error_text)}</p>
        </Show>
        <div class="graphs">{graphs}</div>
        <p class="muted small">
            "From the server\u{2019}s checks: one a minute for the last day, then one every \
             15 minutes, kept 30 days."
        </p>
        {move || shown().map(details)}
    }
}

/// A summary card: a label, a big figure in `tone`, an optional bar and a
/// line under it.
fn card(
    id: &'static str,
    label: &'static str,
    value: String,
    tone: &'static str,
    bar: Option<u8>,
    sub: Option<String>,
) -> impl IntoView {
    view! {
        <div class="metric-card" id=id>
            <span class="muted small">{label}</span>
            <span class=format!("num {tone}")>{value}</span>
            {bar.map(|p| view! {
                <span class="bar">
                    <span class=format!("fill {tone}") style:width=format!("{p}%")></span>
                </span>
            })}
            {sub.map(|s| view! { <span class="muted small">{s}</span> })}
        </div>
    }
}

/// What needs attention, then the latest figures as cards.
fn summary(r: Row) -> impl IntoView {
    let probe = r.sample.probe.as_ref();
    let cpu = r.cpu.map(|c| c.floor().clamp(0.0, 100.0) as u8);
    let cores = probe.and_then(|p| p.cores);
    let load = r.load.map(|l| {
        format!(
            "Load (1 \u{b7} 5 \u{b7} 15 min): {}",
            metrics::load_text(l, cores)
        )
    });
    let mem = probe
        .and_then(|p| p.mem)
        .map(|m| format!("{} of {}", size_text(m.used_kib), size_text(m.total_kib)));
    let containers = probe
        .map(|p| metrics::container_lines(&p.docker))
        .unwrap_or_default();
    let problems = containers.iter().filter(|c| c.problem).count();
    let docker = metrics::docker_summary(&containers).map(|(text, tone)| {
        let sub = match problems {
            0 => None,
            1 => Some("1 needs attention".to_string()),
            n => Some(format!("{n} need attention")),
        };
        (text, tone, sub)
    });
    // When the host started, as the graphs say times.
    let since = r.uptime_secs.map(|u| {
        let started = r.at_ms - i64::try_from(u).unwrap_or(0).saturating_mul(1000);
        format!(
            "since {}",
            metrics::time_text(
                started,
                i32::from(browser::utc_offset_minutes()),
                Span::Month
            )
        )
    });
    view! {
        {(!r.attention.is_empty()).then(|| view! {
            <div class="banner err metrics-attention" id="metrics-attention" role="status">
                {format!("Needs attention: {}", r.attention.join(", "))}
                {r.alert_since_ms.map(|t| view! {
                    <span class="muted small">{format!(" (since {})", age_text(browser::unix_ms() - t))}</span>
                })}
            </div>
        })}
        {r.issue.map(|i| view! { <p class="muted small">{i}</p> })}
        <div class="metric-cards">
            {card("card-cpu", "CPU", percent_text(r.cpu.map(f64::from)), metrics::percent_tone(cpu), cpu, load)}
            {card(
                "card-mem",
                "Memory",
                percent_text(r.mem.map(f64::from)),
                metrics::percent_tone(r.mem),
                r.mem,
                mem,
            )}
            {card(
                "card-disk",
                "Fullest disk",
                r.fullest.as_ref().map_or_else(|| "\u{2014}".into(), |(_, p)| format!("{p} %")),
                metrics::percent_tone(r.fullest.as_ref().map(|f| f.1)),
                r.fullest.as_ref().map(|f| f.1),
                r.fullest.as_ref().map(|(m, _)| m.clone()),
            )}
            {card(
                "card-uptime",
                "Uptime",
                r.uptime_secs.map_or_else(|| "\u{2014}".into(), uptime_text),
                "",
                None,
                since,
            )}
            {docker.map(|(text, tone, sub)| card("card-docker", "Docker", text, tone, None, sub))}
        </div>
    }
}

/// The disks and containers, as tables.
fn details(r: Row) -> impl IntoView {
    let probe = r.sample.probe.clone();
    let disks = probe
        .as_ref()
        .map(|p| metrics::disk_lines(&p.disks))
        .unwrap_or_default();
    let containers = probe
        .as_ref()
        .map(|p| metrics::container_lines(&p.docker))
        .unwrap_or_default();
    view! {
        <div class="metrics-details">
            {(!disks.is_empty()).then(|| disks_table(disks))}
            {(!containers.is_empty()).then(|| containers_table(containers))}
        </div>
    }
}

fn disks_table(disks: Vec<metrics::DiskLine>) -> impl IntoView {
    view! {
        <section class="metrics-part" id="metrics-disks">
            <h3>{format!("Disks ({})", disks.len())}</h3>
            <table class="dash-table">
                <thead>
                    <tr>
                        <th>"Mount"</th>
                        <th>"Used"</th>
                        <th class="bar-col">"Full"</th>
                    </tr>
                </thead>
                <tbody>
                    {disks
                        .into_iter()
                        .map(|d| {
                            let tone = metrics::percent_tone(d.percent);
                            view! {
                                <tr class:system=d.system>
                                    <td class="mono">{d.mount}</td>
                                    <td class="metric">
                                        {format!("{} of {}", size_text(d.used_kib), size_text(d.total_kib))}
                                    </td>
                                    <td class="metric bar-col">
                                        <span class="meter wide">
                                            <span
                                                class=format!("fill {tone}")
                                                style:width=format!("{}%", d.percent.unwrap_or(0))
                                            ></span>
                                        </span>
                                        <span class="num">{percent_text(d.percent.map(f64::from))}</span>
                                    </td>
                                </tr>
                            }
                        })
                        .collect_view()}
                </tbody>
            </table>
        </section>
    }
}

/// Containers past this many get a filter box.
const FILTER_FROM: usize = 10;

fn containers_table(containers: Vec<metrics::ContainerLine>) -> impl IntoView {
    let total = containers.len();
    let problems = containers.iter().filter(|c| c.problem).count();
    let filter = RwSignal::new(String::new());
    let containers = std::sync::Arc::new(containers);
    let rows = move || {
        let needle = filter.get().trim().to_lowercase();
        containers
            .iter()
            .filter(|c| needle.is_empty() || c.name.to_lowercase().contains(&needle))
            .map(|c| {
                view! {
                    <tr>
                        <td>{c.name.clone()}</td>
                        <td><span class=format!("pill {}", c.tone())>{container_text(c.state)}</span></td>
                    </tr>
                }
            })
            .collect_view()
    };
    let heading = match problems {
        0 => format!("Docker ({total})"),
        n => format!("Docker ({total}, {n} need attention)"),
    };
    view! {
        <section class="metrics-part" id="metrics-docker">
            <details open>
                <summary><h3>{heading}</h3></summary>
                {(total > FILTER_FROM).then(|| view! {
                    <input
                        type="search"
                        class="metrics-filter"
                        placeholder="Filter containers"
                        aria-label="Filter containers"
                        prop:value=move || filter.get()
                        on:input=move |ev| filter.set(event_target_value(&ev))
                    />
                })}
                <table class="dash-table">
                    <thead>
                        <tr>
                            <th>"Name"</th>
                            <th>"State"</th>
                        </tr>
                    </thead>
                    <tbody>{rows}</tbody>
                </table>
            </details>
        </section>
    }
}
