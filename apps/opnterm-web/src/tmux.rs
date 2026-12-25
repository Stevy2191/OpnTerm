// SPDX-License-Identifier: GPL-3.0-or-later
//! The tmux tab: the host's running tmux sessions, each with Connect,
//! Rename and End, and New session. Opened from a host's tmux button
//! (the monitor), and before a terminal to a host with "Start in tmux" on
//! when sessions already run there (pick one or start a new one).
//!
//! The list comes from its own SSH connection that runs tmux commands, as
//! the desktop's tmux view does.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use leptos::prelude::*;
use opnterm_web_core::connect::plan;
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::tmux::{
    TMUX_MISSING_STATUS, TmuxOp, TmuxSession, clean_tmux_name, parse_tmux_list, tmux_list_command,
    tmux_op_command, tmux_session_summary,
};
use opnterm_web_core::session::{self, CommandConn, Net};

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::terminal::{Place, Tab, TabState, Terms, open_host_in_tmux, page_ask};

/// What the tab is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The host's tmux button: stays open; Connect opens a terminal tab.
    Monitor,
    /// Before a terminal: Connect (or New session) replaces this tab with
    /// the terminal; with no session running it does so at once.
    Pick,
}

thread_local! {
    /// The connection of each tmux tab.
    static CONNS: RefCell<HashMap<u32, Rc<CommandConn>>> = RefCell::new(HashMap::new());
}

fn conn(id: u32) -> Option<Rc<CommandConn>> {
    CONNS.with(|c| c.borrow().get(&id).cloned())
}

/// Ends tab `id`'s connection, if it is a tmux tab with one.
pub(crate) fn close(id: u32) {
    if let Some(c) = CONNS.with(|c| c.borrow_mut().remove(&id)) {
        leptos::task::spawn_local(async move { c.close().await });
    }
}

/// Opens the tmux tab of `host`, where `place` says.
pub(crate) fn open(
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    mode: Mode,
    place: Place,
) {
    if !ctx.server.get_untracked().is_ready() {
        ctx.error.set(Some(crate::text::NOT_READY.into()));
        return;
    }
    let Some(name) = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten()
    else {
        ctx.error
            .set(Some("The vault is busy. Try again in a moment.".into()));
        return;
    };
    ctx.error.set(None);
    terms.add_tab(
        Tab {
            id: 0,
            title: match mode {
                Mode::Monitor => format!("tmux: {name}"),
                Mode::Pick => name,
            },
            workspace,
            host,
            state: TabState::Connecting,
            tmux: None,
            files: false,
            tmux_list: Some(mode),
            services: false,
            docker: false,
            editor: None,
            unsaved: false,
            run: None,
            server: None,
            parent: None,
        },
        place,
        |_| {},
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Connecting,
    Ready,
    /// tmux is not installed on the host.
    NoTmux,
    Closed(String),
}

/// One tmux tab's state; every field is a handle, so this is `Copy`.
#[derive(Clone, Copy)]
struct Tx {
    id: u32,
    workspace: WorkspaceId,
    host: HostId,
    mode: Mode,
    ctx: Ctx,
    terms: Terms,
    phase: RwSignal<Phase>,
    sessions: RwSignal<Vec<TmuxSession>>,
    /// The session being renamed (its id) and the name typed.
    renaming: RwSignal<Option<(String, String)>>,
    error: RwSignal<Option<String>>,
    busy: RwSignal<bool>,
}

impl Tx {
    fn alive(self) -> bool {
        self.phase.try_get_untracked().is_some()
    }

    fn names(self) -> Vec<String> {
        self.sessions
            .with_untracked(|s| s.iter().map(|s| s.name.clone()).collect())
    }

    /// A terminal in `session` (`None`: a new one). In Pick mode it takes
    /// this tab's place.
    fn connect(self, session: Option<String>) {
        open_host_in_tmux(
            self.ctx,
            self.terms,
            self.workspace,
            self.host,
            Place::Here,
            session,
            self.names(),
        );
        if self.mode == Mode::Pick {
            self.terms.close(self.id);
        }
    }

    fn start(self) {
        let planned = self
            .ctx
            .with_workspace(self.workspace, |w| plan(w, self.host, &[]));
        let p = match planned {
            Some(Ok(p)) => p,
            Some(Err(e)) => return self.failed(e.to_string()),
            None => return self.failed("The vault is busy. Try again in a moment.".into()),
        };
        let Some(shared) = self
            .ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.shared()))
        else {
            return self.failed("The vault is busy. Try again in a moment.".into());
        };
        let net = Net {
            client: Rc::new(crate::app::client()),
            shared,
        };
        let ask = page_ask(self.ctx, self.terms, self.workspace, self.id);
        leptos::task::spawn_local(async move {
            let opened = session::open_commands(&net, &p, ask).await;
            if !self.alive() {
                if let Ok(c) = opened {
                    c.close().await;
                }
                return;
            }
            match opened {
                Ok(c) => {
                    CONNS.with(|m| m.borrow_mut().insert(self.id, Rc::new(c)));
                    self.refresh().await;
                }
                Err(e) => self.failed(e),
            }
        });
    }

    /// Connecting or listing failed. Picking a session before a terminal
    /// is a convenience: the terminal then starts as usual and says what
    /// is wrong itself.
    fn failed(self, why: String) {
        if self.mode == Mode::Pick {
            return self.connect(None);
        }
        self.terms.set_state(self.id, TabState::Closed(why.clone()));
        self.phase.set(Phase::Closed(why));
    }

    async fn refresh(self) {
        let Some(c) = conn(self.id) else { return };
        let r = c.run(&tmux_list_command()).await;
        if !self.alive() {
            return;
        }
        match r {
            Ok((_, Some(TMUX_MISSING_STATUS))) => {
                if self.mode == Mode::Pick {
                    return self.connect(None);
                }
                self.terms.set_state(self.id, TabState::Open);
                self.phase.set(Phase::NoTmux);
            }
            Ok((text, _)) => {
                let list = parse_tmux_list(&text);
                if self.mode == Mode::Pick && list.is_empty() {
                    return self.connect(None);
                }
                self.sessions.set(list);
                self.terms.set_state(self.id, TabState::Open);
                self.phase.set(Phase::Ready);
            }
            Err(e) if c.closed() => self.failed(e),
            Err(e) => self.error.set(Some(e)),
        }
    }

    fn reload(self) {
        leptos::task::spawn_local(async move { self.refresh().await });
    }

    /// Runs `op`, then lists again.
    fn op(self, op: TmuxOp) {
        let Some(c) = conn(self.id) else { return };
        self.busy.set(true);
        self.error.set(None);
        leptos::task::spawn_local(async move {
            let r = c.run(&tmux_op_command(&op)).await;
            if !self.alive() {
                return;
            }
            match r {
                Ok((_, Some(0) | None)) => {}
                Ok((text, _)) => self.error.set(Some(text.trim().to_string())),
                Err(e) => self.error.set(Some(e)),
            }
            self.refresh().await;
            let _ = self.busy.try_set(false);
        });
    }

    fn rename(self) {
        let Some((id, typed)) = self.renaming.get_untracked() else {
            return;
        };
        self.renaming.set(None);
        match clean_tmux_name(&typed) {
            Some(name) => self.op(TmuxOp::RenameSession { id, name }),
            None => self.error.set(Some("Type a name.".into())),
        }
    }
}

#[component]
pub(crate) fn TmuxView(id: u32, workspace: WorkspaceId, host: HostId, mode: Mode) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let tx = Tx {
        id,
        workspace,
        host,
        mode,
        ctx,
        terms,
        phase: RwSignal::new(Phase::Connecting),
        sessions: RwSignal::new(Vec::new()),
        renaming: RwSignal::new(None),
        error: RwSignal::new(None),
        busy: RwSignal::new(false),
    };
    tx.start();
    let host_name = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten()
        .unwrap_or_default();
    let intro = match mode {
        Mode::Pick => format!(
            "tmux sessions are running on {host_name}. Connect to one, or start a new session."
        ),
        Mode::Monitor => format!("The tmux sessions running on {host_name}."),
    };
    let row = move |s: TmuxSession| {
        let sid = s.id.clone();
        let name = s.name.clone();
        let summary = tmux_session_summary(&s);
        let renaming_this = {
            let sid = sid.clone();
            move || {
                tx.renaming
                    .with(|r| r.as_ref().is_some_and(|(i, _)| *i == sid))
            }
        };
        let (rename_id, rename_name) = (sid.clone(), name.clone());
        let (end_id, end_name) = (sid.clone(), name.clone());
        let connect_name = name.clone();
        let windows = s
            .windows
            .iter()
            .map(|w| w.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        view! {
            <li class="tmux-session">
                <div class="tmux-main">
                    <Show
                        when=renaming_this.clone()
                        fallback={
                            let name = name.clone();
                            move || view! { <span class="tmux-name">{name.clone()}</span> }
                        }
                    >
                        <form class="tmux-rename" on:submit=move |ev| {
                            ev.prevent_default();
                            tx.rename();
                        }>
                            <input
                                type="text"
                                aria-label="New name"
                                autofocus=true
                                prop:value=move || tx.renaming.get().map(|(_, n)| n).unwrap_or_default()
                                on:input=move |ev| {
                                    let v = event_target_value(&ev);
                                    tx.renaming.update(|r| if let Some((_, n)) = r { *n = v });
                                }
                                on:keydown=move |ev: web_sys::KeyboardEvent| {
                                    if ev.key() == "Escape" {
                                        tx.renaming.set(None);
                                    }
                                }
                            />
                            <button type="submit" class="small">"Save"</button>
                            <button type="button" class="secondary small" on:click=move |_| tx.renaming.set(None)>
                                "Cancel"
                            </button>
                        </form>
                    </Show>
                    <span class="muted small">{summary}</span>
                    <span class="muted small tmux-windows">{windows}</span>
                </div>
                <div class="actions">
                    <button
                        type="button"
                        class="tmux-connect"
                        disabled=move || tx.busy.get()
                        on:click=move |_| tx.connect(Some(connect_name.clone()))
                    >
                        "Connect"
                    </button>
                    <button
                        type="button"
                        class="secondary tmux-rename-btn"
                        disabled=move || tx.busy.get()
                        on:click=move |_| tx.renaming.set(Some((rename_id.clone(), rename_name.clone())))
                    >
                        "Rename"
                    </button>
                    <button
                        type="button"
                        class="secondary tmux-end"
                        disabled=move || tx.busy.get()
                        on:click=move |_| {
                            let (id, name) = (end_id.clone(), end_name.clone());
                            ask_then(
                                Ask::new(
                                    &format!("End the tmux session {name}?"),
                                    "Everything running in it stops.",
                                    "End",
                                    true,
                                ),
                                move || tx.op(TmuxOp::KillSession(id)),
                            );
                        }
                    >
                        "End"
                    </button>
                </div>
            </li>
        }
    };
    view! {
        <div class="tmux-tab">
            <header class="tmux-head">
                <h2>{format!("tmux on {host_name}")}</h2>
                <span class="spacer"></span>
                <button
                    type="button"
                    class="tmux-new"
                    disabled=move || tx.phase.get() != Phase::Ready || tx.busy.get()
                    on:click=move |_| tx.connect(None)
                >
                    "New session"
                </button>
                <Show when=move || mode == Mode::Monitor>
                    <button
                        type="button"
                        class="secondary"
                        disabled=move || tx.phase.get() != Phase::Ready || tx.busy.get()
                        on:click=move |_| tx.reload()
                    >
                        "Refresh"
                    </button>
                </Show>
            </header>
            {move || match tx.phase.get() {
                Phase::Connecting => view! { <p class="muted">"Connecting\u{2026}"</p> }.into_any(),
                Phase::Closed(why) => view! { <p class="err">{why}</p> }.into_any(),
                Phase::NoTmux => view! {
                    <p class="muted">"tmux is not installed on this host."</p>
                }
                .into_any(),
                Phase::Ready => {
                    let intro = intro.clone();
                    view! {
                        <p class="muted small">{intro}</p>
                        <Show when=move || tx.sessions.with(Vec::is_empty)>
                            <p class="muted">"No tmux sessions are running. New session starts one."</p>
                        </Show>
                        <ul class="tmux-sessions">
                            {move || tx.sessions.get().into_iter().map(row).collect_view()}
                        </ul>
                    }
                    .into_any()
                }
            }}
            <p class="err small">{move || tx.error.get()}</p>
        </div>
    }
}
