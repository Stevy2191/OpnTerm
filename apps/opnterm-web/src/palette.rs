// SPDX-License-Identifier: GPL-3.0-or-later
//! The command palette (Ctrl+K, or Ctrl+Shift+K as in the apps): one box
//! over the open tabs, the hosts of every workspace, this workspace's
//! snippets, the pages and a few actions. Up and Down move, Enter opens,
//! Esc closes. The search is the apps' (`opnterm_core::palette`).

use std::collections::BTreeMap;

use leptos::prelude::*;
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::model::Snippet;
use opnterm_web_core::core::palette::{Entry, Kind, search};
use opnterm_web_core::core::same_machine::host_detail;
use opnterm_web_core::core::snippets::{placeholders, render};
use opnterm_web_core::core::tabs::{SplitDir, TabId};

use crate::app::{Ctx, Pane};
use crate::modal::Dialog;
use crate::terminal::{Place, open_host};
use opnterm_web_core::settings_page::{self, SettingsPage};

/// Where the hosts opened last in this browser are kept (ids only).
const RECENT_KEY: &str = "opnterm.recent-hosts";
/// How many of them come first.
const RECENT: usize = 5;

/// What the palette is open for.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Everything (Ctrl+K).
    All,
    /// The + in the tab row: the hosts, those opened last first.
    NewTab,
    /// Split: what goes in the new pane beside the shown tab.
    Split(u32, SplitDir),
}

thread_local! {
    static MODE: std::cell::Cell<Mode> = const { std::cell::Cell::new(Mode::All) };
}

fn recent() -> Vec<HostId> {
    let ids = crate::commands::read_ids(RECENT_KEY);
    ids.into_iter().map(HostId).collect()
}

/// A terminal to `host` was opened.
pub(crate) fn note_recent(host: HostId) {
    let mut v = recent();
    v.retain(|h| *h != host);
    v.insert(0, host);
    v.truncate(RECENT);
    crate::commands::write_ids(RECENT_KEY, v.into_iter().map(|h| h.0));
}

/// The most lines shown.
const MAX: usize = 50;

#[derive(Clone)]
enum Target {
    Tab(u32),
    Host(WorkspaceId, HostId),
    Snippet(Snippet),
    Pane(Pane),
    Settings(SettingsPage),
    NewHost,
    ImportSsh,
    Import,
    Lock,
    /// Quick connect to the typed address.
    Quick(opnterm_web_core::core::quick::QuickTarget),
}

/// The lines for `q`: the matches, then "Connect to \u{2026}" when `q` reads
/// as an address (saved hosts that match stay above it).
fn lines(all: &[Entry<Target>], q: &str) -> Vec<Entry<Target>> {
    let mut v: Vec<Entry<Target>> = search(all, q, MAX).into_iter().cloned().collect();
    if let Some(t) = opnterm_web_core::core::quick::parse_loose(q.trim()) {
        v.push(Entry {
            kind: Kind::Connect,
            title: format!("Connect to {}", t.text()),
            detail: "A new terminal in this workspace".into(),
            target: Target::Quick(t),
        });
    }
    v
}

/// What the palette offers in `mode`.
fn entries(ctx: Ctx, mode: Mode) -> Vec<Entry<Target>> {
    match mode {
        Mode::All => everything(ctx),
        Mode::NewTab => hosts(ctx),
        Mode::Split(tab, _) => {
            let tabs = ctx.terms.tabs.get_untracked();
            let Some(here) = tabs.iter().find(|t| t.id == tab) else {
                return Vec::new();
            };
            let (ws, host) = (here.workspace, here.host);
            let mut hosts = hosts(ctx);
            let same = hosts
                .iter()
                .position(|e| matches!(e.target, Target::Host(_, h) if h == host));
            let mut same = match same {
                Some(i) => hosts.remove(i),
                // A quick connection.
                None => Entry {
                    kind: Kind::Host,
                    title: here.title.clone(),
                    detail: String::new(),
                    target: Target::Host(ws, host),
                },
            };
            same.detail = "The same host again".into();
            // The open tabs that can move there: not the only one of its
            // pane, which has nothing to leave behind.
            let alone = ctx.terms.row_of(tab).len() < 2;
            let open = tabs
                .iter()
                .filter(|t| t.parent.is_none() && !(t.id == tab && alone))
                .map(|t| Entry {
                    kind: Kind::Tab,
                    title: untrack(|| crate::frame::tab_name(ctx, t)),
                    detail: "Move this tab there".into(),
                    target: Target::Tab(t.id),
                });
            let mut v = vec![same];
            v.extend(open);
            v.extend(hosts);
            v
        }
    }
}

/// Every workspace's hosts, those opened last first.
fn hosts(ctx: Ctx) -> Vec<Entry<Target>> {
    let mut v = Vec::new();
    ctx.with_vault(|vault| {
        for w in &vault.workspaces {
            let Some(space) = w.space() else { continue };
            // By name, so equal matches come in a steady order.
            let mut hosts: Vec<_> = w.hosts.iter().collect();
            hosts.sort_by_key(|h| h.name.to_lowercase());
            for h in hosts {
                v.push(Entry {
                    kind: Kind::Host,
                    title: h.name.clone(),
                    detail: host_detail(&space, h),
                    target: Target::Host(w.id(), h.id),
                });
            }
        }
    });
    let last = recent();
    v.sort_by_key(|e| match e.target {
        Target::Host(_, h) => last.iter().position(|r| *r == h).unwrap_or(last.len()),
        _ => last.len(),
    });
    v
}

/// Everything the palette can open now.
fn everything(ctx: Ctx) -> Vec<Entry<Target>> {
    let mut v = Vec::new();
    let tab = |title: &str, detail: String, target| Entry {
        kind: Kind::Tab,
        title: title.to_string(),
        detail,
        target,
    };
    for t in ctx.terms.tabs.get_untracked() {
        let what = if t.files {
            "Files"
        } else if t.editor.is_some() {
            "Editor"
        } else if t.tmux_list.is_some() {
            "tmux sessions"
        } else if t.services {
            "Services"
        } else if t.docker {
            "Docker"
        } else {
            "Terminal"
        };
        let name = untrack(|| ctx.terms.label(&t));
        v.push(tab(&name, what.to_string(), Target::Tab(t.id)));
    }
    ctx.with_vault(|vault| {
        for w in &vault.workspaces {
            let Some(space) = w.space() else { continue };
            // By name, so equal matches come in a steady order.
            let mut hosts: Vec<_> = w.hosts.iter().collect();
            hosts.sort_by_key(|h| h.name.to_lowercase());
            for h in hosts {
                v.push(Entry {
                    kind: Kind::Host,
                    title: h.name.clone(),
                    detail: host_detail(&space, h),
                    target: Target::Host(w.id(), h.id),
                });
            }
        }
    });
    ctx.with_ws(|w| {
        for s in &w.snippets {
            v.push(Entry {
                kind: Kind::Snippet,
                title: s.name.clone(),
                detail: s.body.lines().next().unwrap_or_default().to_string(),
                target: Target::Snippet(s.clone()),
            });
        }
    });
    let page = |kind, title: &str, detail: &str, target| Entry {
        kind,
        title: title.to_string(),
        detail: detail.to_string(),
        target,
    };
    v.push(page(
        Kind::Page,
        "Dashboard",
        "Hosts, checks and alerts",
        Target::Pane(Pane::Dashboard),
    ));
    if ctx.on_server.offered() {
        v.push(page(
            Kind::Page,
            "Server",
            "Running sessions, tunnels, scheduled snippets",
            Target::Pane(Pane::Server),
        ));
    }
    v.push(page(
        Kind::Page,
        "Discovery",
        "Network scans and inventory",
        Target::Pane(Pane::Discovery),
    ));
    v.push(page(
        Kind::Page,
        "Scripts",
        "Your script library: import, edit, export",
        Target::Pane(Pane::Scripts),
    ));
    v.push(page(
        Kind::Page,
        "Runs",
        "Run a script on hosts; the runs and their output",
        Target::Pane(Pane::Runs),
    ));
    v.push(page(
        Kind::Page,
        "Notifications",
        "Host alerts, failed scheduled snippets and sign-ins",
        Target::Pane(Pane::Notices),
    ));
    let (admin, server) = ctx
        .account
        .with_value(|a| (a.as_ref().is_some_and(|a| a.user().is_admin), a.is_some()));
    let pages = settings_page::nav(admin, server)
        .into_iter()
        .flat_map(|(_, p)| p)
        .chain([SettingsPage::About]);
    for sec in pages {
        v.push(page(
            Kind::Page,
            &format!("Settings: {}", sec.label()),
            "Settings",
            Target::Settings(sec),
        ));
    }
    v.push(page(
        Kind::Page,
        "Credentials",
        "Saved credentials",
        Target::Pane(Pane::Credentials),
    ));
    v.push(page(
        Kind::Action,
        "New host\u{2026}",
        "In this workspace",
        Target::NewHost,
    ));
    v.push(page(
        Kind::Action,
        "Import SSH config\u{2026}",
        "Into this workspace",
        Target::ImportSsh,
    ));
    v.push(page(
        Kind::Action,
        "Import hosts\u{2026}",
        "From OpnTerm, PuTTY, Termix or Remote Desktop Manager",
        Target::Import,
    ));
    v.push(page(
        Kind::Action,
        "Lock",
        "Lock the vault on this page",
        Target::Lock,
    ));
    v
}

fn run(ctx: Ctx, mode: Mode, t: Target) {
    ctx.close(Dialog::Palette);
    let place = match mode {
        Mode::Split(tab, dir) => ctx
            .terms
            .bench
            .with_untracked(|b| b.pane_of(TabId(u64::from(tab))))
            .map_or(Place::Here, |pane| Place::Split(pane, dir)),
        _ => Place::Here,
    };
    match t {
        Target::Tab(id) => match place {
            Place::Split(pane, dir) => ctx.terms.split_moving(id, pane, dir),
            Place::Here => ctx.terms.show(Some(id)),
        },
        Target::Host(ws, h) if place != Place::Here => open_host(ctx, ctx.terms, ws, h, place),
        Target::Host(ws, h) => crate::frame::open_terminal(ctx, ws, h),
        Target::Snippet(s) => {
            // No questions and a connected terminal shown: sent at once,
            // where typing goes; else the snippets panel, which asks.
            let active = ctx
                .terms
                .active
                .get_untracked()
                .filter(|id| ctx.terms.has_session(*id));
            match (active, placeholders(&s.body).is_empty()) {
                (Some(_), true) => {
                    if let Ok(text) = render(&s.body, &BTreeMap::new()) {
                        crate::snippets::send_like_typing(ctx, s.name, text, s.id);
                    }
                }
                _ => {
                    ctx.terms.commands.tab.set(Default::default());
                    ctx.terms.show_commands(true);
                }
            }
        }
        Target::Pane(p) => crate::frame::show_page(ctx, p),
        Target::Settings(sec) => ctx.settings(sec),
        Target::NewHost => ctx.open(Dialog::Host {
            id: None,
            folder: None,
        }),
        Target::ImportSsh => ctx.open(Dialog::ImportSsh(None)),
        Target::Import => ctx.open(Dialog::Import(None)),
        Target::Lock => ctx.lock(),
        Target::Quick(t) => {
            let Some(ws) = ctx.workspace_id() else { return };
            if !ctx.server.get_untracked().is_ready() {
                ctx.error.set(Some(crate::text::NOT_READY.into()));
                return;
            }
            crate::terminal::quick_connect(ctx, ctx.terms, ws, &t, place);
        }
    }
}

/// Opens the palette (once).
pub(crate) fn open(ctx: Ctx) {
    open_as(ctx, Mode::All);
}

/// The + in the tab row.
pub(crate) fn open_new_tab(ctx: Ctx) {
    open_as(ctx, Mode::NewTab);
}

/// Asks what goes in a new pane beside the shown tab.
pub(crate) fn open_split(ctx: Ctx, dir: SplitDir) {
    if let Some(id) = ctx.terms.active.get_untracked() {
        open_as(ctx, Mode::Split(ctx.terms.host_tab(id), dir));
    }
}

fn open_as(ctx: Ctx, mode: Mode) {
    MODE.with(|m| m.set(mode));
    if !ctx.dialogs.with_untracked(|d| d.contains(&Dialog::Palette)) {
        ctx.open(Dialog::Palette);
    }
}

#[component]
pub(crate) fn PaletteDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let mode = MODE.with(std::cell::Cell::get);
    let (label, hint) = match mode {
        Mode::All => ("Go to", "Hosts, tabs, snippets, or user@host\u{2026}"),
        Mode::NewTab => ("New tab", "Host or user@host\u{2026}"),
        Mode::Split(..) => (
            "New pane",
            "What goes here: a host, an open tab, or user@host\u{2026}",
        ),
    };
    let all = StoredValue::new_local(entries(ctx, mode));
    let query = RwSignal::new(String::new());
    let at = RwSignal::new(0usize);
    let input: NodeRef<leptos::html::Input> = NodeRef::new();
    Effect::new(move |_| {
        if let Some(i) = input.get() {
            let _ = i.focus();
        }
    });
    // The lines shown: kind, title, detail.
    let found = Memo::new(move |_| {
        let q = query.get();
        all.with_value(|a| {
            lines(a, &q)
                .into_iter()
                .map(|e| (e.kind, e.title, e.detail))
                .collect::<Vec<_>>()
        })
    });
    let pick = move |i: usize| {
        let q = query.get_untracked();
        let t = all.with_value(|a| lines(a, &q).get(i).map(|e| e.target.clone()));
        if let Some(t) = t {
            run(ctx, mode, t);
        }
    };
    let keydown = move |ev: leptos::ev::KeyboardEvent| {
        let n = found.with_untracked(Vec::len);
        match ev.key().as_str() {
            "ArrowDown" if n > 0 => at.update(|a| *a = (*a + 1) % n),
            "ArrowUp" if n > 0 => at.update(|a| *a = (*a + n - 1) % n),
            "Enter" => pick(at.get_untracked()),
            _ => return,
        }
        ev.prevent_default();
    };
    view! {
        <div class="palette-back" on:mousedown=move |_| ctx.close(Dialog::Palette)>
            <div
                class="palette"
                role="dialog"
                aria-label=label
                on:mousedown=|ev| ev.stop_propagation()
            >
                <input
                    node_ref=input
                    type="text"
                    class="palette-input"
                    placeholder=hint
                    aria-label="Search"
                    autocomplete="off"
                    spellcheck="false"
                    prop:value=move || query.get()
                    on:input=move |ev| {
                        query.set(event_target_value(&ev));
                        at.set(0);
                    }
                    on:keydown=keydown
                />
                <ul class="palette-list" role="listbox">
                    {move || {
                        found
                            .get()
                            .into_iter()
                            .enumerate()
                            .map(|(i, (kind, title, detail))| {
                                view! {
                                    <li
                                        role="option"
                                        class="palette-item"
                                        class:current=move || at.get() == i
                                        aria-selected=move || (at.get() == i).to_string()
                                        on:mousemove=move |_| at.set(i)
                                        on:click=move |_| pick(i)
                                    >
                                        <span class="palette-kind">{kind.label()}</span>
                                        <span class="palette-title">{title}</span>
                                        <span class="palette-detail muted">{detail}</span>
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                </ul>
                <Show when=move || found.with(Vec::is_empty)>
                    <p class="muted palette-none">"Nothing matches."</p>
                </Show>
            </div>
        </div>
    }
}
