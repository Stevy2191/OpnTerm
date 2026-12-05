// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dashboard and each host's Metrics page, from the server's
//! monitoring (`opnterm_web_core::metrics`): a browser cannot check hosts
//! itself, so these show what the server collected. Refreshed every
//! minute while shown (the server checks every minute).

use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::metrics::{
    self, Badge, Dashboard, Figure, History, Row, Span, Unchecked, age_text, container_text,
    percent_text, size_text, uptime_text,
};
use opnterm_web_core::metrics::{DockerState, ServerMetrics};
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
    pub(crate) filter: RwSignal<String>,
}

impl Monitor {
    pub(crate) fn new() -> Self {
        Monitor {
            data: RwSignal::new(None),
            filter: RwSignal::new(String::new()),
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

/// The Dashboard of the shown workspace, its rows filtered by `filter`.
fn model(ctx: Ctx, monitor: Monitor, filter: &str) -> Option<Result<Dashboard, String>> {
    let now = browser::unix_ms();
    monitor.data.with(|d| {
        d.as_ref().map(|r| match r {
            Ok(m) => Ok(ctx
                .with_ws_tracked(|w| metrics::dashboard(w, m, filter, now))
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

/// The Dashboard's side: the totals and what needs attention.
#[component]
pub(crate) fn DashboardSide() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    let dash = move || model(ctx, monitor, &monitor.filter.get()).and_then(Result::ok);
    let card = move |label: &'static str, value: Box<dyn Fn() -> String + Send + Sync>| {
        view! {
            <div class="dash-card">
                <span class="num">{value}</span>
                <span class="muted small">{label}</span>
            </div>
        }
    };
    view! {
        <div class="dash-cards">
            {card("online", Box::new(move || {
                dash().map_or("\u{2014}".into(), |d| format!("{} / {}", d.online, d.rows.len()))
            }))}
            {card("need attention", Box::new(move || {
                dash().map_or("\u{2014}".into(), |d| d.attention.to_string())
            }))}
        </div>
        <input
            type="search"
            placeholder="Search hosts"
            aria-label="Search hosts"
            prop:value=move || monitor.filter.get()
            on:input=move |ev| monitor.filter.set(event_target_value(&ev))
        />
        <h3 class="small">"Needs attention"</h3>
        <ul class="rows">
            {move || {
                dash()
                    .map(|d| d.rows)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|r| !r.attention.is_empty())
                    .map(|r| {
                        let id = r.host;
                        let since = r
                            .alert_since_ms
                            .map(|t| format!(" \u{b7} {}", age_text(browser::unix_ms() - t)))
                            .unwrap_or_default();
                        view! {
                            <li>
                                <button class="row host" on:click=move |_| ctx.show_metrics(id)>
                                    <span class="name">{r.name}</span>
                                    <span class="err small">{format!("{}{since}", r.attention.join(", "))}</span>
                                </button>
                            </li>
                        }
                    })
                    .collect_view()
            }}
        </ul>
        <Show when=move || dash().is_some_and(|d| d.attention == 0)>
            <p class="muted small empty">"Nothing needs attention."</p>
        </Show>
        <Show when=move || dash().is_some_and(|d| d.not_checked > 0)>
            <p class="muted small">
                {move || {
                    let n = dash().map_or(0, |d| d.not_checked);
                    format!(
                        "{n} {} not checked by the server:",
                        if n == 1 { "host is" } else { "hosts are" }
                    )
                }}
            </p>
            <ul class="rows unchecked">
                {move || {
                    dash()
                        .map(|d| d.unchecked)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(id, name, why)| {
                            let button = match why {
                                Unchecked::Settings | Unchecked::Refused(_) => Some(view! {
                                    <button
                                        type="button"
                                        class="secondary small"
                                        title="Open the host editor at Collect metrics"
                                        on:click=move |_| {
                                            ctx.open(crate::modal::Dialog::Host { id: Some(id), folder: None })
                                        }
                                    >
                                        {if why == Unchecked::Settings { "Set up\u{2026}" } else { "Edit\u{2026}" }}
                                    </button>
                                }.into_any()),
                                Unchecked::NoCredential => Some(view! {
                                    <button
                                        type="button"
                                        class="secondary small"
                                        title="Open a terminal, which hands the credential to the server"
                                        on:click=move |_| {
                                            if let Some(ws) = ctx.workspace_id() {
                                                crate::frame::open_terminal(ctx, ws, id);
                                            }
                                        }
                                    >
                                        "Connect"
                                    </button>
                                }.into_any()),
                                Unchecked::Server(_) | Unchecked::FirstCheck => None,
                            };
                            view! {
                                <li class="row host unchecked-row">
                                    <span class="name">{name}</span>
                                    <span class="why muted small">{why.text()}</span>
                                    {button}
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
        </Show>
    }
}

/// The Dashboard's main part: every checked host with its figures.
#[component]
pub(crate) fn DashboardTable() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    let row_view = move |r: Row| {
        let id = r.host;
        let docker = r.docker.map(|(ok, all)| format!("{ok}/{all}"));
        let note = r.issue.map(str::to_string).or_else(|| {
            r.fullest
                .as_ref()
                .filter(|(_, p)| *p >= 75)
                .map(|(m, p)| format!("Fullest: {m} {p} %"))
        });
        view! {
            <tr class="dash-row" on:click=move |_| ctx.show_metrics(id)>
                <td>
                    <button class="link" on:click=move |_| ctx.show_metrics(id)>
                        {r.name.clone()}
                    </button>
                    <div class="muted small">{r.address.clone()}</div>
                    {note.map(|n| view! { <div class="muted small">{n}</div> })}
                </td>
                <td>{badge_view(r.badge, r.stale, r.at_ms)}</td>
                <td class="metric">{meter(r.cpu.map(|c| c.clamp(0.0, 100.0) as u8))}</td>
                <td class="metric">{meter(r.mem)}</td>
                <td class="metric">{meter(r.disk)}</td>
                <td class="muted small hide-narrow">
                    {r.uptime_secs.map(uptime_text).unwrap_or_else(|| "\u{2014}".into())}
                    {docker.map(|d| view! { <div>{format!("Docker {d}")}</div> })}
                </td>
            </tr>
        }
    };
    view! {
        <h2>"Dashboard"</h2>
        {move || match model(ctx, monitor, &monitor.filter.get()) {
            None => view! { <p class="muted">"Loading\u{2026}"</p> }.into_any(),
            Some(Err(e)) => view! { <p class="err">{e}</p> }.into_any(),
            Some(Ok(d)) if d.rows.is_empty() => {
                let text = if monitor.filter.get_untracked().trim().is_empty() {
                    "The server checks none of this workspace\u{2019}s hosts yet."
                } else {
                    "No hosts match."
                };
                view! { <p class="muted">{text}</p> }.into_any()
            }
            Some(Ok(d)) => {
                let updated = d
                    .last_ms
                    .map(|t| format!("Updated {}", age_text(browser::unix_ms() - t)))
                    .unwrap_or_default();
                view! {
                    <p class="muted small">{updated}</p>
                    <div class="table-wrap">
                        <table class="dash-table">
                            <thead>
                                <tr>
                                    <th>"Host"</th>
                                    <th>"Status"</th>
                                    <th>"CPU"</th>
                                    <th>"Memory"</th>
                                    <th>"Disk"</th>
                                    <th class="hide-narrow">"Uptime"</th>
                                </tr>
                            </thead>
                            <tbody>{d.rows.into_iter().map(row_view).collect_view()}</tbody>
                        </table>
                    </div>
                }
                .into_any()
            }
        }}
    }
}

/// One graph of the Metrics page.
fn graph(label: &'static str, values: Vec<Option<f64>>, span: Span) -> impl IntoView {
    let latest = values.iter().rev().find_map(|v| *v);
    let lines = metrics::lines(&values, span.bridge_buckets(), GRAPH_W, GRAPH_H);
    let empty = lines.is_empty();
    view! {
        <div class="graph">
            <div class="graph-head">
                <span>{label}</span>
                <span class="num">{percent_text(latest)}</span>
            </div>
            <svg
                viewBox=format!("0 0 {GRAPH_W} {GRAPH_H}")
                preserveAspectRatio="none"
                role="img"
                aria-label=format!("{label} over the last {}", span.label())
            >
                <line class="grid" x1="0" y1="50" x2=GRAPH_W.to_string() y2="50"></line>
                {lines
                    .into_iter()
                    .map(|points| view! { <polyline class="line" points=points></polyline> })
                    .collect_view()}
            </svg>
            {empty.then(|| view! { <p class="muted small">"No figures for this range."</p> })}
        </div>
    }
}

/// A host's Metrics page.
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
        model(ctx, monitor, "").map(|r| {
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
    let graphs = move || {
        let s = span.get();
        let now = browser::unix_ms();
        history.with(|h| {
            [
                ("CPU", Figure::Cpu),
                ("Memory", Figure::Mem),
                ("Disk", Figure::Disk),
            ]
            .into_iter()
            .map(|(label, f)| graph(label, metrics::buckets(h.points(), f, s, now), s))
            .collect_view()
        })
    };
    view! {
        <div class="metrics-head">
            <h2>{name}</h2>
            <span class="spacer"></span>
            <button class="secondary" on:click=move |_| ctx.pane.set(Pane::Dashboard)>
                "Dashboard"
            </button>
            <button class="secondary" on:click=move |_| {
                ctx.open(crate::modal::Dialog::Host { id: Some(id), folder: None })
            }>"Edit host"</button>
        </div>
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
    }
}

/// The figures of the latest sample.
fn summary(r: Row) -> impl IntoView {
    let probe = r.sample.probe.clone();
    let field = |label: &'static str, value: String| {
        view! {
            <dt>{label}</dt>
            <dd>{value}</dd>
        }
    };
    let mem = probe.as_ref().and_then(|p| p.mem).map(|m| {
        format!(
            "{} of {} ({})",
            size_text(m.used_kib),
            size_text(m.total_kib),
            percent_text(r.mem.map(f64::from))
        )
    });
    let load = r
        .load
        .map(|[a, b, c]| format!("{a:.2} \u{b7} {b:.2} \u{b7} {c:.2}"));
    let disks: Vec<String> = probe
        .as_ref()
        .map(|p| {
            p.disks
                .iter()
                .map(|d| {
                    let pct =
                        (d.total_kib > 0).then(|| d.used_kib as f64 / d.total_kib as f64 * 100.0);
                    format!(
                        "{}  {} of {} ({})",
                        d.mount,
                        size_text(d.used_kib),
                        size_text(d.total_kib),
                        percent_text(pct)
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let containers: Vec<String> = match probe.as_ref().map(|p| &p.docker) {
        Some(DockerState::Containers(cs)) => cs
            .iter()
            .map(|c| format!("{}  {}", c.name, container_text(c.state)))
            .collect(),
        _ => Vec::new(),
    };
    let checked = format!("Checked {}", age_text(browser::unix_ms() - r.at_ms));
    view! {
        <p class="status-line">
            {badge_view(r.badge, r.stale, r.at_ms)}
            <span class="muted small">{checked}</span>
        </p>
        {(!r.attention.is_empty()).then(|| view! {
            <p class="err">{format!("Needs attention: {}", r.attention.join(", "))}</p>
        })}
        {r.issue.map(|i| view! { <p class="muted small">{i}</p> })}
        <dl>
            {field("CPU", percent_text(r.cpu.map(f64::from)))}
            {load.map(|l| field("Load", l))}
            {mem.map(|m| field("Memory", m))}
            {(!disks.is_empty()).then(|| field("Disks", disks.join("\n")))}
            {r.uptime_secs.map(|u| field("Uptime", uptime_text(u)))}
            {r.os.clone().map(|o| field("System", o))}
            {(!containers.is_empty()).then(|| field("Docker", containers.join("\n")))}
        </dl>
    }
}
