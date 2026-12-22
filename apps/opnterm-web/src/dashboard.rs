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
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::main_layout::HostAction;
use opnterm_web_core::metrics::ServerMetrics;
use opnterm_web_core::metrics::{
    self, Badge, DashGroup, DashSort, DashView, Dashboard, Figure, History, Row, Span, Unchecked,
    age_text, container_text, folds_from_json, folds_to_json, group_by_folder, percent_text,
    size_text, uptime_text,
};
use opnterm_web_core::session::Net;
use opnterm_web_core::view;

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
    // Handed over just now: what it says changes at once.
    Effect::new(move |waited: Option<bool>| {
        let waits = ctx.hand_over.with(Option::is_some);
        if waited == Some(true) && !waits {
            load();
        }
        waits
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

/// The Dashboard's top: the summary line (how many hosts are online, how
/// many need attention, and how old the figures are) and, when the server
/// lacks some hosts' logins, the way to hand them over.
#[component]
pub(crate) fn DashboardSide() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    let dash = move || model(ctx, monitor).and_then(Result::ok);
    view! {
        <p class="dash-summary muted" id="dash-summary">
            {move || dash().map_or(String::new(), |d| {
                metrics::summary_line(
                    d.online,
                    d.rows.len() + d.not_checked,
                    d.attention,
                    d.last_ms.map(|t| browser::unix_ms() - t),
                )
            })}
        </p>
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
                let checks = ctx
                    .with_ws(|w| opnterm_web_core::server::Checks::of(w, id))
                    .unwrap_or_else(|| Err("the workspace is locked".to_string()));
                let r = match checks {
                    Ok(c) => opnterm_web_core::server::keep_for_checks(&net, c).await,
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

/// The old place of the Cards / Table choice; read once for the new
/// [`VIEW_KEY`].
const LAYOUT_KEY: &str = "opnterm.dashboard-layout";
/// Where the Dashboard's view (Blocks, List or Attention first) is kept in
/// this browser.
const VIEW_KEY: &str = "opnterm.dashboard-view";
/// "folder" or "none": how the Dashboard groups its hosts (#100).
const GROUP_KEY: &str = "opnterm.dashboard-group";
/// How the hosts of a group are ordered ([`DashSort::key`]).
const SORT_KEY: &str = "opnterm.dashboard-sort";
/// "1" for compact rows and cards.
const COMPACT_KEY: &str = "opnterm.dashboard-compact";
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

/// The view chosen in this browser: the new key, else the old Cards /
/// Table choice (Blocks or List), else Blocks.
fn stored_view() -> DashView {
    stored(VIEW_KEY)
        .or_else(|| stored(LAYOUT_KEY))
        .map_or_else(DashView::default, |k| DashView::from_key(&k))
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

/// The circumference of a ring's circle (radius 15).
const RING_LEN: f64 = 94.25;

/// One ring: the whole percent in it ("\u{2014}" and an empty ring while
/// there is no figure) and its label under it; `note` is its tooltip. The
/// arc is the skin's meter colour (else its accent), and the warning and
/// danger colours as the figure gets high, like the list's bars.
fn ring(label: &'static str, pct: Option<u8>, note: String) -> impl IntoView {
    let tone = metrics::ring_tone(pct);
    let arc = pct.filter(|p| *p > 0).map(|p| {
        let shown = f64::from(p.min(100)) / 100.0 * RING_LEN;
        view! {
            <circle
                class=format!("ring-arc {tone}")
                cx="18"
                cy="18"
                r="15"
                fill="none"
                stroke-width="4"
                stroke-dasharray=format!("{shown:.2} {RING_LEN}")
                transform="rotate(-90 18 18)"
            ></circle>
        }
    });
    view! {
        <div class="ring" role="img" title=note.clone() aria-label=note>
            <span class="ring-disc">
                <svg viewBox="0 0 36 36" aria-hidden="true">
                    <circle class="ring-track" cx="18" cy="18" r="15" fill="none" stroke-width="4"></circle>
                    {arc}
                </svg>
                <span class="ring-num">{pct.map_or_else(|| "\u{2014}".to_string(), |p| p.to_string())}</span>
            </span>
            <span class="ring-label muted small">{label}</span>
        </div>
    }
}

/// What a ring says when pointed at.
fn ring_note(r: &Row, label: &str, pct: Option<u8>) -> String {
    match (label, pct) {
        ("CPU", Some(p)) => format!("CPU {p} %"),
        ("MEM", Some(p)) => format!("Memory {p} %"),
        ("DISK", Some(p)) => match &r.fullest {
            Some((mount, _)) => format!("Disk {mount} {p} %"),
            None => format!("Disk {p} %"),
        },
        ("MEM", None) => "Memory: no figure yet".to_string(),
        (l, None) => format!("{}: no figure yet", if l == "DISK" { "Disk" } else { l }),
        (l, Some(p)) => format!("{l} {p} %"),
    }
}

/// The colour a host's mark and pill take: red for a down host or a
/// critical reason, amber for another reason to look, else its badge's.
fn card_tone(r: &Row) -> &'static str {
    if r.kinds.is_empty() && r.badge != Badge::Down {
        r.badge.tone()
    } else if metrics::is_critical(r) {
        "err"
    } else {
        "warn"
    }
}

/// The buttons a host's card shows: its protocol's, as its Features
/// switches and the browser allow, without More (the card's menu button).
fn card_actions(ctx: Ctx, id: HostId) -> Vec<HostAction> {
    let terminals = ctx.server.get().browser_terminals();
    ctx.with_ws(|w| {
        w.host(id)
            .map(|h| view::card_buttons(h.protocol, &h.settings.about.features, true, terminals))
    })
    .flatten()
    .unwrap_or_default()
    .into_iter()
    .filter(|a| *a != HostAction::More)
    .collect()
}

/// One host's card (Blocks): its status dot, name and address, a menu
/// button, CPU, MEM and DISK rings, the status, "Docker N", the uptime and
/// the host's buttons; what needs attention has a coloured left edge. A
/// click opens its Metrics.
fn host_card(ctx: Ctx, ws: Option<WorkspaceId>, r: Row) -> impl IntoView {
    let id = r.host;
    let needs = !r.attention.is_empty();
    let tone = card_tone(&r);
    let pill = metrics::status_text(&r);
    let up_down_only = r.issue.is_some() || r.badge == Badge::StatusOnly;
    let rings = metrics::rings(&r)
        .into_iter()
        .map(|(label, pct)| ring(label, pct, ring_note(&r, label, pct)))
        .collect_view();
    let title = if needs {
        format!("{}\n{}", r.name, r.attention.join("\n"))
    } else {
        r.issue
            .map_or_else(|| r.name.clone(), |why| format!("{}\n{why}", r.name))
    };
    let uptime = r.uptime_secs.map(metrics::short_uptime);
    let buttons = ws.map(|ws| {
        card_actions(ctx, id)
            .into_iter()
            .map(|a| crate::frame::card_button(ctx, ws, id, a))
            .collect_view()
    });
    let more = ws.map(|ws| crate::frame::card_button(ctx, ws, id, HostAction::More));
    // The host's quick actions: a chip runs one in its terminal.
    let quick = ws.map(|ws| {
        let list = ctx
            .with_workspace(ws, |w| w.host(id).map(|h| h.settings.quick_actions.clone()))
            .flatten()
            .unwrap_or_default();
        list.into_iter()
            .map(|a| {
                let command = a.command.clone();
                view! {
                    <button
                        type="button"
                        class="quick-chip"
                        title=a.command.clone()
                        on:click=move |ev: web_sys::MouseEvent| {
                            ev.stop_propagation();
                            ctx.workspace.set(Some(ws));
                            crate::terminal::run_quick(ctx, ctx.terms, ws, id, &command);
                        }
                    >
                        {a.label}
                    </button>
                }
            })
            .collect_view()
    });
    view! {
        <article
            class=format!("host-card blocks {tone}")
            class:attention=needs
            tabindex="0"
            title=title
            on:click=move |_| ctx.show_metrics(id)
            on:keydown=move |e: web_sys::KeyboardEvent| if e.key() == "Enter" { ctx.show_metrics(id) }
        >
            <header>
                <span class=format!("dot {}", r.badge.tone()) aria-hidden="true"></span>
                <span class="hc-id">
                    <span class="hc-name">{r.name.clone()}</span>
                    <span class="muted small mono hc-addr">{r.address.clone()}</span>
                </span>
                {more}
            </header>
            {if up_down_only {
                view! { <div class="hc-rings muted small">"Up/down only, no metrics"</div> }.into_any()
            } else {
                view! { <div class="hc-rings">{rings}</div> }.into_any()
            }}
            <div class="hc-status">
                <span class=format!("pill {tone}") title=format!(
                    "Checked by the server {}",
                    age_text(browser::unix_ms() - r.at_ms)
                )>{pill}</span>
                {r.stale.then(|| view! { <span class="pill warn">"Last known"</span> })}
                <span class="spacer"></span>
                {metrics::docker_text(&r).map(|d| view! { <span class="muted small">{d}</span> })}
                {uptime.map(|u| view! { <span class="muted small">{u}</span> })}
            </div>
            <div class="hc-quick">{quick}</div>
            <div class="card-btns">{buttons}</div>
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

/// A compact tile of Attention first's groups: the host's name and three
/// small bars (or "Not answering", or "up/down only").
fn tile(ctx: Ctx, r: Row) -> impl IntoView {
    let id = r.host;
    let bars = if r.badge == Badge::Down {
        view! { <div class="tile-note err small">"Not answering"</div> }.into_any()
    } else if r.issue.is_some() || r.badge == Badge::StatusOnly {
        view! { <div class="tile-note muted small">"up/down only"</div> }.into_any()
    } else {
        let bar = |label: &'static str, pct: Option<u8>| {
            let tone = metrics::ring_tone(pct);
            view! {
                <span class="mini">
                    <span class="mini-bar" title=pct.map(|p| format!("{label} {p} %"))>
                        {pct.map(|p| view! {
                            <i class=tone style:height=format!("{}%", p.min(100))></i>
                        })}
                    </span>
                    <span class="muted small">{label}</span>
                </span>
            }
        };
        let [cpu, mem, disk] = metrics::rings(&r);
        view! {
            <div class="mini-bars">
                {bar("CPU", cpu.1)}
                {bar("MEM", mem.1)}
                {bar("DSK", disk.1)}
            </div>
        }
        .into_any()
    };
    view! {
        <article
            class="attn-tile"
            tabindex="0"
            on:click=move |_| ctx.show_metrics(id)
            on:keydown=move |e: web_sys::KeyboardEvent| if e.key() == "Enter" { ctx.show_metrics(id) }
        >
            <div class="tile-head">
                <span class=format!("dot {}", r.badge.tone()) aria-hidden="true"></span>
                <span class="tile-name">{r.name.clone()}</span>
            </div>
            {bars}
        </article>
    }
}

/// A large card of Attention first's top: the host, its worst reason as a
/// big figure and in words, how many more there are, and Open.
fn urgent_card(ctx: Ctx, ws: Option<WorkspaceId>, r: Row) -> impl IntoView {
    let id = r.host;
    let tone = if metrics::is_critical(&r) {
        "err"
    } else {
        "warn"
    };
    let (big, small, n) = metrics::reason_parts(&r);
    let more = if n > 1 {
        format!(" \u{b7} +{} more", n - 1)
    } else {
        String::new()
    };
    let down = r.badge == Badge::Down;
    let checked = format!("Checked {}", age_text(browser::unix_ms() - r.at_ms));
    let connectable = ctx.server.get().browser_terminals()
        && ws.is_some()
        && ctx
            .with_ws(|w| w.host(id).map(|h| h.protocol))
            .flatten()
            .is_some_and(|p| {
                matches!(
                    p,
                    opnterm_web_core::core::model::Protocol::Ssh
                        | opnterm_web_core::core::model::Protocol::Telnet
                )
            });
    let open = move |ev: web_sys::MouseEvent| {
        ev.stop_propagation();
        match ws {
            Some(ws) if connectable => crate::frame::open_terminal(ctx, ws, id),
            _ => ctx.show_metrics(id),
        }
    };
    view! {
        <article
            class=format!("attn-card {tone}")
            tabindex="0"
            on:click=move |_| ctx.show_metrics(id)
            on:keydown=move |e: web_sys::KeyboardEvent| if e.key() == "Enter" { ctx.show_metrics(id) }
        >
            <header>
                <span class=format!("dot {tone}") aria-hidden="true"></span>
                <span class="hc-name">{r.name.clone()}</span>
                <button type="button" class="secondary small attn-open" on:click=open>"Open"</button>
            </header>
            <div class="attn-reason">
                <span class=format!("attn-big {tone}")>{big}</span>
                <span class="muted small">{format!("{small}{more}")}</span>
            </div>
            {down.then(|| view! { <div class="muted small">{checked}</div> })}
        </article>
    }
}

/// The section of an Attention first group's tiles, then the hosts the
/// server doesn't check as cards.
fn tiles_body(
    ctx: Ctx,
    rows: Vec<Row>,
    unchecked: Vec<(HostId, String, Unchecked)>,
    address_of: impl Fn(HostId) -> String,
) -> AnyView {
    let cards = (!unchecked.is_empty()).then(|| {
        view! {
            <div class="host-cards">
                {unchecked
                    .into_iter()
                    .map(|(id, name, why)| unchecked_card(ctx, id, name, address_of(id), why))
                    .collect_view()}
            </div>
        }
    });
    view! {
        <div class="attn-tiles">{rows.into_iter().map(|r| tile(ctx, r)).collect_view()}</div>
        {cards}
    }
    .into_any()
}

/// The View button's label: the view and what it groups or sorts by, as
/// the app's.
fn view_label(v: DashView, by_folder: bool, sort: DashSort) -> String {
    let group = if by_folder {
        "Group by folder"
    } else {
        "Group by none"
    };
    let sort = format!("Sort by {}", sort.label().to_lowercase());
    match v {
        DashView::Blocks => format!("View: Blocks \u{b7} {group} \u{25be}"),
        DashView::List => format!("View: {group} \u{b7} {sort} \u{25be}"),
        DashView::Attention => "View \u{25be}".to_string(),
    }
}

/// One entry of the View menu: a tick (drawn by the style, from
/// `aria-checked`) and its label; `detail` is shown at its end.
fn menu_item(
    label: &'static str,
    role: &'static str,
    checked: impl Fn() -> bool + Send + Sync + 'static,
    detail: Option<&'static str>,
    on_click: impl Fn() + 'static,
) -> impl IntoView {
    view! {
        <button
            type="button"
            class="dash-view-item"
            role=role
            aria-checked=move || checked().to_string()
            data-detail=detail
            on:click=move |_| on_click()
        >
            {label}
        </button>
    }
}

/// The Dashboard's hosts: every host of the workspace as Blocks (cards
/// with rings, the default), a List (table) or Attention first, those the
/// server checks first; the View menu above them chooses the view, the
/// grouping, the order and the list's options.
#[component]
pub(crate) fn DashboardTable() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    let view_choice = RwSignal::new(stored_view());
    // Grouped by folder unless chosen otherwise, as in the app.
    let by_folder = RwSignal::new(stored(GROUP_KEY).as_deref() != Some("none"));
    let sort =
        RwSignal::new(stored(SORT_KEY).map_or_else(DashSort::default, |k| DashSort::from_key(&k)));
    let compact = RwSignal::new(stored(COMPACT_KEY).as_deref() == Some("1"));
    let menu_open = RwSignal::new(false);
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
    // A group's hosts as Blocks or a List.
    let group_body = move |g: DashGroup, v: DashView, tight: bool| -> AnyView {
        let ws = ctx.workspace_id();
        if v == DashView::Blocks {
            view! {
                <div class="host-cards" class:compact=tight>
                    {g.rows.into_iter().map(|r| host_card(ctx, ws, r)).collect_view()}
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
                    <table class="dash-table" class:compact=tight>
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
    };
    let choose_view = move |v: DashView| {
        view_choice.set(v);
        store(VIEW_KEY, v.key());
    };
    let view_menu = move || {
        view! {
            <div class="dash-menu-shield" on:click=move |_| menu_open.set(false)></div>
            <div class="dash-view-menu" id="dash-view-menu" role="menu" aria-label="View">
                <div class="dash-view-head" role="presentation">"View"</div>
                {DashView::ALL
                    .into_iter()
                    .map(|v| menu_item(
                        v.label(),
                        "menuitemradio",
                        move || view_choice.get() == v,
                        None,
                        move || choose_view(v),
                    ))
                    .collect_view()}
                <div class="dash-view-head" role="presentation">"Group by"</div>
                {[(true, "Folder"), (false, "None")]
                    .into_iter()
                    .map(|(folder, label)| menu_item(
                        label,
                        "menuitemradio",
                        move || by_folder.get() == folder,
                        None,
                        move || {
                            by_folder.set(folder);
                            store(GROUP_KEY, if folder { "folder" } else { "none" });
                        },
                    ))
                    .collect_view()}
                <div class="dash-view-head" role="presentation">"Sort by"</div>
                {DashSort::ALL
                    .into_iter()
                    .map(|s| menu_item(
                        s.label(),
                        "menuitemradio",
                        move || sort.get() == s,
                        None,
                        move || {
                            sort.set(s);
                            store(SORT_KEY, s.key());
                        },
                    ))
                    .collect_view()}
                <hr />
                {menu_item(
                    "Compact rows",
                    "menuitemcheckbox",
                    move || compact.get(),
                    None,
                    move || {
                        compact.update(|c| *c = !*c);
                        store(COMPACT_KEY, if compact.get_untracked() { "1" } else { "0" });
                    },
                )}
                {menu_item(
                    "Start groups collapsed",
                    "menuitemcheckbox",
                    move || folds.with(|f| f.start_collapsed),
                    None,
                    move || save_folds(&mut |f| f.start_collapsed = !f.start_collapsed),
                )}
                {menu_item("Collapse all", "menuitem", || false, None, move || set_all(true))}
                {menu_item("Expand all", "menuitem", || false, None, move || set_all(false))}
                {menu_item(
                    "Columns\u{2026}",
                    "menuitem",
                    || false,
                    Some(COLUMNS_SHOWN),
                    move || menu_open.set(false),
                )}
            </div>
        }
    };
    view! {
        <div
            class="dash-head"
            on:keydown=move |e: web_sys::KeyboardEvent| {
                if e.key() == "Escape" {
                    menu_open.set(false);
                }
            }
        >
            <span class="spacer"></span>
            <div class="dash-view-wrap">
                <button
                    type="button"
                    class="secondary"
                    id="dash-view"
                    aria-haspopup="menu"
                    aria-expanded=move || menu_open.get().to_string()
                    on:click=move |_| menu_open.update(|o| *o = !*o)
                >
                    {move || view_label(view_choice.get(), by_folder.get(), sort.get())}
                </button>
                <Show when=move || menu_open.get()>{view_menu}</Show>
            </div>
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
            Some(Ok(d)) => {
                let v = view_choice.get();
                let grouped = by_folder.get();
                let tight = compact.get();
                let order = sort.get();
                let mut groups = if grouped {
                    ctx.with_ws_tracked(|w| group_by_folder(w, d)).unwrap_or_default()
                } else {
                    vec![DashGroup {
                        rows: d.rows,
                        unchecked: d.unchecked,
                        ..DashGroup::default()
                    }]
                };
                for g in &mut groups {
                    metrics::sort_rows(&mut g.rows, order);
                }
                let f = folds.get();
                if v == DashView::Attention {
                    let (urgent, rest) = metrics::attention_first(groups);
                    let ws = ctx.workspace_id();
                    let top = view! {
                        <div class="attn-top">
                            <h2 class="attn-title">{metrics::attention_title(urgent.len())}</h2>
                            <div class="attn-urgent">
                                {urgent.into_iter().map(|r| urgent_card(ctx, ws, r)).collect_view()}
                            </div>
                        </div>
                    };
                    let rest = rest
                        .into_iter()
                        .map(|g| {
                            let collapsed = grouped && f.is_collapsed(&g.key);
                            let header = grouped.then(|| group_header(&g, collapsed, folds));
                            let body = (!collapsed)
                                .then(|| tiles_body(ctx, g.rows, g.unchecked, address_of));
                            view! { <section class="dash-group-box">{header}{body}</section> }
                        })
                        .collect_view();
                    return view! { {top}<div class="attn-rest">{rest}</div> }.into_any();
                }
                groups
                    .into_iter()
                    .map(|g| {
                        let collapsed = grouped && f.is_collapsed(&g.key);
                        let header = grouped.then(|| group_header(&g, collapsed, folds));
                        let body = (!collapsed).then(|| group_body(g, v, tight));
                        view! { <section class="dash-group-box">{header}{body}</section> }
                    })
                    .collect_view()
                    .into_any()
            }
        }}
    }
}

/// What the View menu's "Columns\u{2026}" says the List shows: its columns
/// always fit (the table scrolls sideways, Host pinned).
const COLUMNS_SHOWN: &str = "CPU, Memory, Disk +2";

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
