// SPDX-License-Identifier: GPL-3.0-or-later
//! Command history (#105): what each terminal tab records, and the list
//! kept per host in this browser.
//!
//! - One recorder per terminal tab watches the keys sent and what comes
//!   back (`opnterm_core::cmd_history::Recorder`): a line is kept once
//!   Enter is pressed and the host echoed it, so nothing typed with echo
//!   off (a password) is.
//! - The list is kept in this browser sealed with the account key, read
//!   when the vault is unlocked and dropped from memory when it locks. It
//!   is never synced: commands can hold secrets.
//! - Only tabs of saved hosts record (not quick connections).
//! - "Keep command history" (Settings > Appearance > Terminals, on by
//!   default) turned off clears it and stops recording.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::cmd_history::{merge, open, seal};
use opnterm_web_core::core::cmd_history::{CommandHistory, CursorLine, Recorder};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::vault::UnlockedVault;
use uuid::Uuid;

use crate::app::{Ctx, Screen};

/// The id the saved copy is sealed under.
const SAVED_ID: Uuid = Uuid::from_u128(0x6f70_6e74_6572_6d2d_6869_7374_0000_0001);
/// Changes are written this long after the last one.
const SAVE_AFTER_MS: u64 = 2_000;

fn saved_key(user: Uuid) -> String {
    format!("history:{user}")
}

#[derive(Default)]
struct State {
    ctx: Option<Ctx>,
    /// The account the list is of; its copy was read.
    user: Option<Uuid>,
    loaded: bool,
    loading: bool,
    recorders: HashMap<u32, Recorder>,
    /// A write is waiting.
    saving: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static LIST: ArcRwSignal<CommandHistory> = ArcRwSignal::new(CommandHistory::default());
    static ENABLED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// The commands kept, per host id.
pub(crate) fn list() -> ArcRwSignal<CommandHistory> {
    LIST.with(Clone::clone)
}

/// Whether terminals record ("Keep command history").
pub(crate) fn enabled() -> bool {
    ENABLED.with(|e| match e.get() {
        Some(on) => on,
        None => {
            let on = crate::look::keep_history();
            e.set(Some(on));
            on
        }
    })
}

/// Turns recording on or off; off clears the history.
pub(crate) fn set_enabled(ctx: Ctx, on: bool) {
    ENABLED.with(|e| e.set(Some(on)));
    if !on {
        STATE.with(|s| s.borrow_mut().recorders.clear());
        clear_all(ctx);
    }
}

/// The signed-in account, vault open: its id and a handle to its key.
fn account(ctx: Ctx) -> Option<(Uuid, UnlockedVault)> {
    ctx.account.with_value(|a| {
        a.as_ref()
            .filter(|a| !a.is_locked())
            .and_then(|a| a.vault_handle().map(|v| (a.user().id, v)))
    })
}

/// [`account`], waiting (up to 15 s) while a sync has it.
pub(crate) async fn account_soon(ctx: Ctx) -> Option<(Uuid, UnlockedVault)> {
    for _ in 0..150 {
        if let Some(a) = account(ctx) {
            return Some(a);
        }
        if ctx.screen.get_untracked() != Screen::Vault {
            return None;
        }
        browser::sleep_ms(100).await;
    }
    None
}

/// Reads the saved copy whenever the vault opens.
pub(crate) fn start(ctx: Ctx) {
    STATE.with(|s| s.borrow_mut().ctx = Some(ctx));
    Effect::new(move || {
        if ctx.screen.get() == Screen::Vault {
            load(ctx);
        }
    });
}

fn load(ctx: Ctx) {
    if STATE.with(|s| s.borrow().loading) {
        return;
    }
    leptos::task::spawn_local(load_now(ctx));
}

async fn load_now(ctx: Ctx) {
    let Some((user, vault)) = account_soon(ctx).await else {
        return;
    };
    let go = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.user != Some(user) {
            s.user = Some(user);
            s.loaded = false;
            list().set(CommandHistory::default());
        }
        let go = !s.loaded && !s.loading;
        s.loading |= go;
        go
    });
    if !go {
        return;
    }
    {
        // Turned off while locked: what was kept goes.
        if !enabled() {
            browser::remove(&saved_key(user)).await;
        }
        let saved = match browser::load(&saved_key(user)).await {
            Some(text) => open(&vault, SAVED_ID, &text),
            None => CommandHistory::default(),
        };
        let same = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.loading = false;
            let same = s.user == Some(user);
            s.loaded |= same;
            same
        });
        if same {
            // Kept while it was being read: on top.
            let meanwhile = list().get_untracked();
            let changed = !meanwhile.is_empty();
            list().set(merge(saved, &meanwhile));
            if changed {
                save_soon(ctx);
            }
        }
    }
}

/// Locking: the list leaves memory (read again on unlock), and what the
/// recorders had typed goes.
pub(crate) fn locked() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.loaded = false;
        s.loading = false;
        s.recorders.clear();
    });
    list().set(CommandHistory::default());
}

/// Signing out of `user` on this device: the copy goes.
pub(crate) async fn forget(user: Uuid) {
    browser::remove(&saved_key(user)).await;
    let mine = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let mine = s.user == Some(user);
        if mine {
            s.user = None;
            s.loaded = false;
        }
        mine
    });
    if mine {
        list().set(CommandHistory::default());
    }
}

/// Keys about to go to tab `id`.
pub(crate) fn input(
    id: u32,
    bytes: &[u8],
    screen: impl FnMut() -> CursorLine,
    alt: bool,
) -> Option<String> {
    STATE.with(|s| {
        s.borrow_mut()
            .recorders
            .entry(id)
            .or_default()
            .input(bytes, screen, alt)
    })
}

/// What the host sent tab `id`.
pub(crate) fn output(id: u32, bytes: &[u8]) -> Option<String> {
    STATE.with(|s| {
        s.borrow_mut()
            .recorders
            .get_mut(&id)
            .and_then(|r| r.output(bytes))
    })
}

/// Tab `id` closed.
pub(crate) fn closed(id: u32) {
    STATE.with(|s| s.borrow_mut().recorders.remove(&id));
}

/// A line tab of host `host` (in `ws`) ran: kept, for a saved host.
pub(crate) fn keep(ws: WorkspaceId, host: HostId, line: &str) {
    let Some(ctx) = STATE.with(|s| s.borrow().ctx) else {
        return;
    };
    let saved = ctx
        .with_workspace(ws, |w| w.hosts.iter().any(|h| h.id == host))
        .unwrap_or(false);
    if !saved || ctx.screen.get_untracked() != Screen::Vault {
        return;
    }
    let now = browser::unix_ms() / 1000;
    let mut changed = false;
    list().update(|h| changed = h.add(&host.0.to_string(), line, now));
    if changed {
        save_soon(ctx);
    }
}

/// Drops `commands` from `host`'s history.
pub(crate) fn delete(ctx: Ctx, host: HostId, commands: &[String]) {
    list().update(|h| h.delete(&host.0.to_string(), commands));
    save_soon(ctx);
}

/// Forgets `host`'s history.
pub(crate) fn clear_host(ctx: Ctx, host: HostId) {
    list().update(|h| h.clear_host(&host.0.to_string()));
    save_soon(ctx);
}

/// Forgets every host's history in this browser.
pub(crate) fn clear_all(ctx: Ctx) {
    list().update(CommandHistory::clear);
    save_soon(ctx);
}

/// Writes the list a little after the last change (sealed).
fn save_soon(ctx: Ctx) {
    let start = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let start = !s.saving;
        s.saving = true;
        start
    });
    if !start {
        return;
    }
    set_timeout(
        move || {
            STATE.with(|s| s.borrow_mut().saving = false);
            let Some((user, vault)) = account(ctx) else {
                // A sync has the account: again a little later.
                if ctx.screen.get_untracked() == Screen::Vault {
                    save_soon(ctx);
                }
                return;
            };
            // Not over a copy not read yet.
            let ready = STATE.with(|s| {
                let s = s.borrow();
                s.user == Some(user) && s.loaded
            });
            if !ready {
                return;
            }
            let h = list().get_untracked();
            leptos::task::spawn_local(async move {
                if h.is_empty() {
                    browser::remove(&saved_key(user)).await;
                } else {
                    browser::save(&saved_key(user), &seal(&h, &vault, SAVED_ID)).await;
                }
            });
        },
        Duration::from_millis(SAVE_AFTER_MS),
    );
}

// ----- the History list -----

/// A right-click menu on the History list, at a point.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MenuAt {
    x: i32,
    y: i32,
}

/// The History list beside the terminals (#105): the active terminal's
/// host's commands, newest first.
#[component]
pub(crate) fn HistoryPanel() -> impl IntoView {
    use opnterm_web_core::cmd_history::Pick;
    use opnterm_web_core::core::cmd_history::{as_snippet, snippet_name};

    let ctx = expect_context::<Ctx>();
    let terms = ctx.terms;
    let query = RwSignal::new(String::new());
    let pick = RwSignal::new(Pick::default());
    let menu: RwSignal<Option<MenuAt>> = RwSignal::new(None);
    let note: RwSignal<Option<String>> = RwSignal::new(None);
    let all = RwSignal::from(list());

    // The active terminal tab of a saved host: (tab, workspace, host).
    let here = move || {
        let id = terms.active.get()?;
        let (ws, host) = terms.tabs.with(|t| {
            t.iter()
                .find(|t| t.id == id && t.is_terminal())
                .map(|t| (t.workspace, t.host))
        })?;
        ctx.rev.track();
        ctx.with_workspace(ws, |w| w.hosts.iter().any(|h| h.id == host))
            .unwrap_or(false)
            .then_some((id, ws, host))
    };
    let entries = move || {
        let Some((_, _, host)) = here() else {
            return Vec::new();
        };
        let q = query.get();
        all.with(|h| {
            h.list(&host.0.to_string(), &q)
                .into_iter()
                .map(|e| (e.command.clone(), e.at))
                .collect::<Vec<_>>()
        })
    };
    let commands = move || entries().into_iter().map(|(c, _)| c).collect::<Vec<_>>();
    // Drops chosen commands no longer listed.
    Effect::new(move || {
        let shown = commands();
        if pick.with_untracked(|p| p.chosen.iter().any(|c| !shown.contains(c))) {
            pick.update(|p| p.keep_only(&shown));
        }
    });
    let chosen = move || pick.with(|p| p.in_run_order(&commands()));

    let send = move |cmd: &str, run: bool| {
        let Some((id, _, _)) = here() else { return };
        let mut text = cmd.to_string();
        if run {
            text.push('\r');
        }
        if terms.send_to(id, text.as_bytes()) {
            terms.show(Some(id));
        } else {
            note.set(Some("This terminal is not connected.".into()));
        }
    };
    let run_chosen = move |run: bool| {
        let c = chosen();
        if let [one] = c.as_slice() {
            send(one, run);
        }
    };
    let to_snippet = move || {
        let c = chosen();
        if c.is_empty() {
            return;
        }
        if let Some((_, ws, host)) = here() {
            crate::editors::new_snippet_with(ctx, ws, snippet_name(&c), as_snippet(&c), vec![host]);
        }
    };
    let copy = move || {
        let text = chosen().join("\n");
        leptos::task::spawn_local(async move {
            if let Err(e) = browser::copy(&text).await {
                note.set(Some(e));
            }
        });
    };
    let drop_chosen = move || {
        let c = chosen();
        if let Some((_, _, host)) = here() {
            delete(ctx, host, &c);
        }
    };
    let clear = move || {
        let Some((_, _, host)) = here() else { return };
        let q = crate::modal::Ask::new(
            "Clear this host\u{2019}s command history?",
            "Its History list in this browser is emptied.",
            "Clear",
            true,
        );
        crate::modal::ask_then(q, move || clear_host(ctx, host));
    };
    let one = move || chosen().len() == 1;
    let some = move || !chosen().is_empty();

    let row = move |(cmd, at): (String, i64)| {
        let c1 = cmd.clone();
        let c2 = cmd.clone();
        let c3 = cmd.clone();
        let c4 = cmd.clone();
        let when = opnterm_web_core::approvals::ago_text(browser::unix_ms(), at * 1000);
        view! {
            <li
                class="hist-row"
                class:chosen=move || pick.with(|p| p.has(&c1))
                tabindex="0"
                title="Double-click or Enter to run it again"
                on:click=move |ev: web_sys::MouseEvent| {
                    let list = commands();
                    pick.update(|p| {
                        p.click(&list, &c2, ev.shift_key(), ev.ctrl_key() || ev.meta_key())
                    });
                }
                on:dblclick=move |_| {
                    pick.update(|p| *p = Pick::default());
                    send(&c3, true);
                }
                on:contextmenu=move |ev: web_sys::MouseEvent| {
                    ev.prevent_default();
                    if !pick.with_untracked(|p| p.has(&c4)) {
                        let list = commands();
                        pick.update(|p| p.click(&list, &c4, false, false));
                    }
                    menu.set(Some(MenuAt { x: ev.client_x(), y: ev.client_y() }));
                }
            >
                <code class="hist-cmd">{cmd}</code>
                <span class="hist-when">{when}</span>
            </li>
        }
    };
    let item = move |label: &'static str, enabled: bool, act: Box<dyn Fn()>| {
        view! {
            <button
                type="button"
                class="menu-item"
                role="menuitem"
                disabled=!enabled
                on:click=move |_| {
                    menu.set(None);
                    act();
                }
            >
                {label}
            </button>
        }
    };

    view! {
        <div class="history">
            <Show
                when=move || here().is_some()
                fallback=|| view! { <p class="muted small">"Open a saved host\u{2019}s terminal to see the commands typed there."</p> }
            >
                <input
                    type="search"
                    class="hist-search"
                    placeholder="Search history"
                    aria-label="Search history"
                    prop:value=move || query.get()
                    on:input=move |ev| query.set(event_target_value(&ev))
                />
                <div class="hist-actions">
                    <button type="button" class="secondary" disabled=move || !one() on:click=move |_| run_chosen(true)>"Run"</button>
                    <button type="button" class="secondary" disabled=move || !one() on:click=move |_| run_chosen(false)>"Type"</button>
                    <button type="button" class="secondary" disabled=move || !some() on:click=move |_| to_snippet()>"Add to snippets"</button>
                    <button type="button" class="secondary" id="history-clear" on:click=move |_| clear()>"Clear\u{2026}"</button>
                </div>
                <ul
                    class="hist-list"
                    role="listbox"
                    aria-label="Command history"
                    aria-multiselectable="true"
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if ev.key() == "Enter" {
                            ev.prevent_default();
                            run_chosen(true);
                        }
                    }
                >
                    <For each=entries key=|e| e.clone() children=row />
                </ul>
                <Show when=move || entries().is_empty()>
                    <p class="muted small">
                        {move || if query.get().trim().is_empty() {
                            "No commands yet. Commands typed in this host\u{2019}s terminals show here."
                        } else {
                            "No command matches."
                        }}
                    </p>
                </Show>
            </Show>
            <Show when=move || note.get().is_some()>
                <p class="note" role="status">{move || note.get()}</p>
            </Show>
            {move || menu.get().map(|m| view! {
                <div class="menu-backdrop" on:click=move |_| menu.set(None)
                    on:contextmenu=move |ev: web_sys::MouseEvent| { ev.prevent_default(); menu.set(None); }></div>
                <div
                    class="menu hist-menu"
                    role="menu"
                    style:left=format!("{}px", m.x)
                    style:top=format!("{}px", m.y)
                >
                    {item("Run", one(), Box::new(move || run_chosen(true)))}
                    {item("Type", one(), Box::new(move || run_chosen(false)))}
                    {item("Add to snippets", true, Box::new(to_snippet))}
                    {item("Copy", true, Box::new(copy))}
                    {item("Delete from history", true, Box::new(drop_chosen))}
                </div>
            })}
        </div>
    }
}
