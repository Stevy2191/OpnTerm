// SPDX-License-Identifier: GPL-3.0-or-later
//! The Server page (#76): what runs and is kept on the OpnTerm server for
//! this account, out of the host sidebar: three cards (Running sessions,
//! Kept hosts with their tunnels, Scheduled snippets) and the chosen
//! card's list under them (#117). The
//! title bar's Server button opens it, with a badge counting the running
//! sessions; the sidebar keeps only the hosts, each with a small marker
//! when it has a session running or a credential kept on the server.

use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
pub(crate) use opnterm_web_core::on_server::running_terminal;
use opnterm_web_core::proto::server_sessions::RunningList;
use opnterm_web_core::server::{self, Kept};
use opnterm_web_core::session::Net;

use crate::app::{Ctx, Pane};
use opnterm_web_core::sync::server_page::{
    Fill, ListChoice, allowed_text, fill, fill_share, kept_card, scheduled_card,
};

/// How often "Running on the server" refreshes.
const RUNNING_MS: u64 = 20_000;
/// How often "Kept on the server" refreshes.
const KEPT_MS: u64 = 30_000;

/// What the server runs and keeps for this account, as last fetched.
/// `None`: not fetched, or the server doesn't offer it (server sessions
/// off, level 2 off or not allowed).
#[derive(Clone, Copy)]
pub(crate) struct OnServer {
    pub(crate) running: RwSignal<Option<RunningList>>,
    pub(crate) kept: RwSignal<Option<Kept>>,
    /// Sessions ended here that the server may still list (ending takes it
    /// a moment, and End waits 5 s for Undo): left out of `running` (#117).
    pub(crate) ending: RwSignal<std::collections::HashSet<uuid::Uuid>>,
}

impl OnServer {
    pub(crate) fn new() -> Self {
        OnServer {
            running: RwSignal::new(None),
            kept: RwSignal::new(None),
            ending: RwSignal::new(std::collections::HashSet::new()),
        }
    }

    /// Forgets both lists (lock, sign-out).
    pub(crate) fn clear(self) {
        self.running.set(None);
        self.kept.set(None);
    }

    /// The list as fetched, without the sessions ending here; those the
    /// server no longer lists are forgotten.
    fn shown(self, mut list: RunningList) -> RunningList {
        let ids: std::collections::HashSet<uuid::Uuid> =
            list.sessions.iter().map(|r| r.id).collect();
        let pending = crate::ending::pending();
        let _ = self
            .ending
            .try_update(|e| e.retain(|id| ids.contains(id) || pending.contains(id)));
        let ending = self.ending.try_get_untracked().unwrap_or_default();
        list.sessions.retain(|r| !ending.contains(&r.id));
        list
    }

    /// Takes session `id` out of the list now (End pressed).
    pub(crate) fn hide(self, id: uuid::Uuid) {
        self.ending.update(|e| {
            e.insert(id);
        });
        self.running.update(|r| {
            if let Some(r) = r {
                r.sessions.retain(|s| s.id != id);
            }
        });
    }

    /// Puts session `id` back (Undo, or the server refused): shown again
    /// with the next fetch, which starts now.
    pub(crate) fn unhide(self, ctx: Ctx, id: uuid::Uuid) {
        self.ending.update(|e| {
            e.remove(&id);
        });
        load_running(ctx);
    }

    /// "4 of 20 running", once the list is in.
    pub(crate) fn running_of(self) -> Option<String> {
        self.running.with(|r| {
            r.as_ref()
                .map(opnterm_web_core::sync::server_tabs::running_count)
        })
    }

    /// The number of sessions running now (the title bar's badge).
    pub(crate) fn running_count(self) -> usize {
        self.running
            .with(|r| r.as_ref().map_or(0, |r| r.sessions.len()))
    }

    /// The server offers something to show (the Server button is shown).
    pub(crate) fn offered(self) -> bool {
        self.running.with(Option::is_some) || self.kept.with(Option::is_some)
    }
}

pub(crate) fn net(ctx: Ctx) -> Option<Net> {
    let shared = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared()))?;
    Some(Net {
        client: Rc::new(crate::app::client()),
        shared,
    })
}

/// Fetches "Running on the server" again.
pub(crate) fn load_running(ctx: Ctx) {
    let Some(net) = net(ctx) else { return };
    let on = ctx.on_server;
    // The answer can come after a lock or sign-out: try_set then drops it.
    leptos::task::spawn_local(async move {
        // Server sessions off, or the server out of reach: nothing shows.
        let list = server::running(&net).await.ok().map(|l| on.shown(l));
        let _ = on.running.try_set(list);
    });
}

/// Fetches "Kept on the server" again.
pub(crate) fn load_kept(ctx: Ctx) {
    // Nothing to ask for before the workspaces are handed over.
    if ctx.hand_over.with_untracked(Option::is_some) {
        return;
    }
    let Some(net) = net(ctx) else { return };
    let kept = ctx.on_server.kept;
    leptos::task::spawn_local(async move {
        // Level 2 off, or not allowed: nothing shows.
        let _ = kept.try_set(server::kept(&net).await.ok());
    });
}

/// Keeps both lists fresh while the vault shows: now, every little while,
/// and when tabs come and go (a session started or detached).
pub(crate) fn watch(ctx: Ctx) {
    let terms = ctx.terms;
    Effect::new(move |_| {
        terms.tabs.with(|t| t.len());
        load_running(ctx);
    });
    Effect::new(move |_| {
        ctx.hand_over.track();
        load_kept(ctx);
    });
    if let Ok(h) =
        set_interval_with_handle(move || load_running(ctx), Duration::from_millis(RUNNING_MS))
    {
        on_cleanup(move || h.clear());
    }
    if let Ok(h) = set_interval_with_handle(move || load_kept(ctx), Duration::from_millis(KEPT_MS))
    {
        on_cleanup(move || h.clear());
    }
}

/// Shows the Server page.
pub(crate) fn open(ctx: Ctx) {
    crate::frame::show_page(ctx, Pane::Server);
}

/// The title bar's Server button: opens the page, with the number of
/// running sessions.
#[component]
pub(crate) fn ServerButton() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let on = ctx.on_server;
    let current = move || ctx.terms.active.get().is_none() && ctx.pane.get() == Pane::Server;
    let count = move || on.running_count();
    // Requests waiting for this person's vote (#110).
    let approvals = crate::approvals::waiting_count;
    let has_approvals = RwSignal::from(crate::approvals::supported());
    let title = move || match (count(), on.running_of()) {
        (0, _) | (_, None) => {
            "Server: sessions, kept hosts and scheduled snippets on the server".to_string()
        }
        (_, Some(of)) => format!("Server: {of} on the server"),
    };
    view! {
        <Show when=move || on.offered() || has_approvals.get()>
            <button
                type="button"
                class="titlebar-btn server-toggle"
                class:on=current
                title=title
                aria-label=title
                aria-pressed=move || current().to_string()
                on:click=move |_| open(ctx)
            >
                <span class="server-glyph" aria-hidden="true"></span>
                <span class="server-label">"Server"</span>
                <Show when=move || count() != 0>
                    <span class="badge server-count">{count}</span>
                </Show>
                <Show when=move || approvals() != 0>
                    <span
                        class="badge approvals-count"
                        id="approvals-count"
                        title="Waiting for your approval"
                    >
                        {approvals}
                    </span>
                </Show>
            </button>
        </Show>
    }
}

/// Where the chosen list is kept between visits.
const CHOSEN_KEY: &str = "opnterm.server-page-list";

fn chosen_at_start() -> ListChoice {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(CHOSEN_KEY).ok().flatten())
        .map_or(ListChoice::Running, |k| ListChoice::from_key(&k))
}

fn remember_chosen(c: ListChoice) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(CHOSEN_KEY, c.key());
    }
}

/// The Server page (#117): three cards, and the chosen card's list.
#[component]
pub(crate) fn ServerPage() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let on = ctx.on_server;
    // Fresh lists when the page opens, not at the next refresh.
    load_running(ctx);
    load_kept(ctx);
    let chosen = RwSignal::new(chosen_at_start());
    let choose = move |c: ListChoice| {
        chosen.set(c);
        remember_chosen(c);
    };
    let kept_rows = move || crate::kept::rows(ctx);
    let card = move |c: ListChoice| {
        let body = move || match c {
            ListChoice::Running => on.running.get().map(|l| {
                let n = l.sessions.len();
                let fill = match fill(n, l.max_per_user) {
                    Fill::Room => "room",
                    Fill::Nearly => "nearly",
                    Fill::Full => "full",
                };
                let width = format!("{:.0}%", fill_share(n, l.max_per_user) * 100.0);
                view! {
                    <span class="card-big">{n.to_string()}</span>
                    <span class="card-line">{allowed_text(&l)}</span>
                    <span class=format!("bar {fill}") aria-hidden="true">
                        <span style:width=width></span>
                    </span>
                }
                .into_any()
            }),
            ListChoice::Kept => on.kept.get().map(|_| {
                let rows = kept_rows();
                let (line, orphans) = kept_card(&rows);
                view! {
                    <span class="card-big">{rows.len().to_string()}</span>
                    <span class="card-line">{line}</span>
                    {orphans.map(|o| view! { <span class="card-line warn">{o}</span> })}
                }
                .into_any()
            }),
            ListChoice::Scheduled => on.kept.get().map(|k| {
                let all = k.schedules.schedules.len();
                let enabled = k.schedules.schedules.iter().filter(|s| s.enabled).count();
                view! {
                    <span class="card-big">{all.to_string()}</span>
                    <span class="card-line">{scheduled_card(enabled, all)}</span>
                }
                .into_any()
            }),
        };
        let offered = move || match c {
            ListChoice::Running => on.running.with(Option::is_some),
            _ => on.kept.with(Option::is_some),
        };
        view! {
            <Show when=offered>
                <button
                    type="button"
                    class="server-card"
                    class:chosen=move || chosen.get() == c
                    aria-pressed=move || (chosen.get() == c).to_string()
                    on:click=move |_| choose(c)
                >
                    <span class="card-title">{c.title()}</span>
                    {body}
                </button>
            </Show>
        }
    };
    // A card the server doesn't offer can't stay chosen.
    let shown = move || match chosen.get() {
        ListChoice::Running if on.running.with(Option::is_none) => ListChoice::Kept,
        c => c,
    };
    view! {
        <div class="page-body server-page">
            <h1>"Server"</h1>
            <p class="muted">
                "What the OpnTerm server runs and keeps for you, with no device on: \
                 sessions you can attach to again, hosts whose credential it keeps, \
                 with their tunnels, and scheduled snippets."
            </p>
            <Show when=move || !on.offered()>
                <p class="muted">
                    "This server runs nothing for you: an admin turns server sessions on in \
                     Settings, Server sessions."
                </p>
            </Show>
            <crate::approvals_view::ApprovalsSection />
            <div class="server-cards">
                {card(ListChoice::Running)}
                {card(ListChoice::Kept)}
                {card(ListChoice::Scheduled)}
            </div>
            {move || match shown() {
                ListChoice::Running => view! {
                    <Show when=move || on.running.with(Option::is_some)>
                        <crate::running::RunningOnServer />
                    </Show>
                }
                .into_any(),
                ListChoice::Kept => view! {
                    <Show when=move || on.kept.with(Option::is_some)>
                        <crate::kept::KeptHosts />
                    </Show>
                }
                .into_any(),
                ListChoice::Scheduled => view! {
                    <Show when=move || on.kept.with(Option::is_some)>
                        <crate::schedules::ScheduledSnippets />
                    </Show>
                }
                .into_any(),
            }}
        </div>
    }
}
