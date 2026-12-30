// SPDX-License-Identifier: GPL-3.0-or-later
//! A refreshed page (#150): the browser asks before it ends terminals, and
//! after unlocking the page offers the tabs and splits that were open. The
//! list is kept for this browser tab only (`sessionStorage`), sealed with
//! the account key, and goes when signing out.

use leptos::prelude::*;
use opnterm_web_core::core::tabs::TabId;
use opnterm_web_core::open_tabs::{SavedTab, SavedTabs, Tool, offer, open, seal};
use uuid::Uuid;

use crate::app::{Ctx, Screen};
use crate::terminal::{Place, Tab, Terms};

const KEY: &str = "opnterm.open-tabs";
/// The id the list is sealed under.
const SAVED_ID: Uuid = Uuid::from_u128(0x6f70_6e74_6572_6d2d_7461_6273_0000_0001);

fn store() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok().flatten()
}

/// Signing out: the list goes.
pub(crate) fn forget(ctx: Ctx) {
    ctx.reopen.set(None);
    if let Some(s) = store() {
        let _ = s.remove_item(KEY);
    }
}

pub(crate) fn start(ctx: Ctx) {
    let terms = ctx.terms;
    // Read once, when the vault opens for the first time on this page.
    let read = RwSignal::new(false);
    Effect::new(move || {
        if ctx.screen.get() != Screen::Vault || read.get_untracked() {
            return;
        }
        let Some(text) = store().and_then(|s| s.get_item(KEY).ok().flatten()) else {
            read.set(true);
            return;
        };
        leptos::task::spawn_local(async move {
            let Some((_, vault)) = crate::history::account_soon(ctx).await else {
                return;
            };
            if !read.get_untracked() {
                let saved = open(&vault, SAVED_ID, &text).filter(|s| !s.tabs.is_empty());
                ctx.reopen.set(saved);
                read.set(true);
            }
        });
    });
    // Kept as tabs open, close and move. Until the offer is answered the
    // old list stays.
    Effect::new(move || {
        terms.tabs.track();
        terms.bench.track();
        if read.get() && ctx.reopen.get().is_none() && ctx.screen.get() == Screen::Vault {
            leptos::task::spawn_local(keep(ctx));
        }
    });
    window_event_listener(leptos::ev::beforeunload, move |ev| {
        if terms.losing_with_page() {
            // The browser words the question itself.
            ev.prevent_default();
        }
    });
}

async fn keep(ctx: Ctx) {
    let Some(s) = store() else { return };
    let tabs = ctx.terms.tabs.get_untracked();
    if tabs.is_empty() {
        let _ = s.remove_item(KEY);
        return;
    }
    let Some((_, vault)) = crate::history::account_soon(ctx).await else {
        return;
    };
    // As they are now: this may have waited for a sync.
    let tabs = ctx.terms.tabs.get_untracked();
    if tabs.is_empty() {
        return;
    }
    if let Some(text) = seal(&saved(ctx.terms, &tabs), &vault, SAVED_ID) {
        let _ = s.set_item(KEY, &text);
    }
}

fn saved(terms: Terms, tabs: &[Tab]) -> SavedTabs {
    let ids: Vec<TabId> = tabs.iter().map(|t| TabId(u64::from(t.id))).collect();
    SavedTabs {
        tabs: tabs
            .iter()
            .map(|t| SavedTab {
                workspace: t.workspace,
                host: t.host,
                title: t.title.clone(),
                tool: if t.files {
                    Tool::Files
                } else if t.editor.is_some() {
                    Tool::Editor
                } else if t.services {
                    Tool::Services
                } else if t.docker {
                    Tool::Docker
                } else if t.tmux_list.is_some() {
                    Tool::Tmux
                } else {
                    Tool::Terminal
                },
                tmux: t.tmux.clone(),
                run: t.run.clone(),
                server: t.server,
                file: t.editor.clone(),
                parent: t.parent.and_then(|p| tabs.iter().position(|x| x.id == p)),
                given: untrack(|| terms.given(t.id)),
                color: untrack(|| terms.color(t.id)),
            })
            .collect(),
        layout: terms.bench.with_untracked(|b| b.save_layout(&ids)),
    }
}

/// Opens the saved tabs, then arranges them as they were.
async fn open_all(ctx: Ctx, saved: SavedTabs) {
    let terms = ctx.terms;
    let mut ids: Vec<Option<u32>> = Vec::with_capacity(saved.tabs.len());
    for t in &saved.tabs {
        let there = ctx
            .with_workspace(t.workspace, |w| w.host(t.host).is_some())
            .unwrap_or(false);
        if !there {
            // Deleted since, or a quick connection.
            ids.push(None);
            continue;
        }
        // A tool of a host tab goes with it again.
        let parent = t.parent.and_then(|p| ids.get(p).copied().flatten());
        terms.joining.set(parent.map(|p| (t.host, p)));
        let before = terms.tabs.with_untracked(Vec::len);
        let (ws, host) = (t.workspace, t.host);
        let id = match t.tool {
            Tool::Terminal => crate::terminal::open_again(ctx, terms, t).await,
            Tool::Files => crate::files::open_files_now(ctx, terms, ws, host, Place::Here).await,
            Tool::Editor => match &t.file {
                Some(f) => crate::file_editor::open_now(ctx, terms, ws, host, f.clone()).await,
                None => None,
            },
            Tool::Services | Tool::Docker | Tool::Tmux => {
                match t.tool {
                    Tool::Services => crate::services::open(ctx, terms, ws, host, Place::Here),
                    Tool::Docker => crate::docker::open(ctx, terms, ws, host, Place::Here),
                    _ => {
                        let mode = crate::tmux::Mode::Monitor;
                        crate::tmux::open(ctx, terms, ws, host, mode, Place::Here);
                    }
                }
                terms
                    .tabs
                    .with_untracked(|l| (l.len() > before).then(|| l[l.len() - 1].id))
            }
        };
        terms.joining.set(None);
        if let Some(id) = id {
            terms.dress(id, t);
        }
        ids.push(id);
    }
    let tabs: Vec<_> = ids.iter().map(|i| i.map(|i| TabId(u64::from(i)))).collect();
    terms
        .bench
        .update(|b| b.restore_layout(&saved.layout, &tabs));
    if tabs.iter().any(Option::is_some) {
        terms.show_sessions();
    }
}

/// The offer, over the page.
#[component]
pub(crate) fn Reopen() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    move || {
        let saved = ctx.reopen.get()?;
        let text = offer(&saved.tabs.iter().collect::<Vec<_>>());
        Some(view! {
            <p class="banner reopen" role="status">
                <span>{text}</span>
                <button
                    type="button"
                    class="primary small"
                    on:click=move |_| {
                        ctx.reopen.set(None);
                        leptos::task::spawn_local(open_all(ctx, saved.clone()));
                    }
                >
                    "Open again"
                </button>
                <button type="button" class="link" aria-label="Dismiss" on:click=move |_| ctx.reopen.set(None)>
                    "\u{d7}"
                </button>
            </p>
        })
    }
}
