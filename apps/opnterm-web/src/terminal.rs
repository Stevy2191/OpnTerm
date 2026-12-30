// SPDX-License-Identifier: GPL-3.0-or-later
//! Terminal tabs (phase W3; Files tabs are in `files`): SSH and Telnet
//! sessions through the server's relay, shown with xterm.js
//! (`static/term.js`), and the questions asked while one starts (host
//! keys, sign-in, Telnet's warning). Since W6 tabs sit in split panes
//! (the apps' `Workbench`), take the skin's colours and highlight output.
//!
//! Sessions keep running while the page is locked (the terminals are
//! hidden behind the lock screen, as in the apps) and end on sign-out or
//! when the tab is closed.

use crate::app::Ctx;
use crate::files::FilesView;
use crate::look::{Look, palette, term_theme};
use crate::text::{connecting_line, host_key_changed_text, host_key_text, telnet_warning};
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::connect::{ConnectPlan, PlanError, TerminalPlan, plan, plan_quick};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::main_layout::ToolKind;
use opnterm_web_core::core::repo::KnownHostEntry;
use opnterm_web_core::core::save_login::{Changed, SaveFor, SaveOffer, TypedLogin};
use opnterm_web_core::core::secret::Secret;
use opnterm_web_core::core::session::CloseReason;
use opnterm_web_core::core::session::TermSize;
use opnterm_web_core::core::tabs::{
    GRID_NEEDS, LayoutPreset, PaneId, SharedNote, SplitDir, TabColor, TabId, TabKind, TabStatus,
    Workbench,
};
use opnterm_web_core::core::terminal_behaviour::{
    AutoReconnect, ExitOutcome, KeepTab, SESSION_ENDED_KEEP, StartupOnce, connection_lost,
    history_gate, quick_action_bytes,
};
use opnterm_web_core::edit::Change;
use opnterm_web_core::keys::{self, Button, Mods};
use opnterm_web_core::look::Lines;
use opnterm_web_core::open_tabs::{SavedTab, Tool};
use opnterm_web_core::panes::{self, Rect};
use opnterm_web_core::proto::server_sessions::Kind;
use opnterm_web_core::server::{self, StartOutcome};
use opnterm_web_core::session::{self, Ask, ChangedKey, Event, Net, Session};
use opnterm_web_core::ssh::known_hosts::HostKeyStatus;
use opnterm_web_core::sync::server_run::fallback_note;
use opnterm_web_core::sync::server_tabs::{
    CONNECT_HERE, CloseServerTab, LIMIT_NO_LIST, OnClose, REATTACH, START_NEW, ask_text,
    detached_for, end_all_detached_label, kept_tmux_text, limit_body, limit_title, on_close,
    reattach_text, viewers_text,
};
use opnterm_web_core::view::WorkspaceView;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// A terminal widget (`static/term.js`).
    type Term;
    #[wasm_bindgen(js_namespace = opntermTerm, js_name = open)]
    fn term_open(
        el: &web_sys::HtmlElement,
        on_data: &js_sys::Function,
        on_resize: &js_sys::Function,
        theme: &JsValue,
    ) -> Term;
    /// Takes a copy: xterm.js reads it later.
    #[wasm_bindgen(method)]
    fn write(this: &Term, data: &js_sys::Uint8Array);
    #[wasm_bindgen(method)]
    fn fit(this: &Term);
    #[wasm_bindgen(method)]
    fn focus(this: &Term);
    #[wasm_bindgen(method)]
    fn cols(this: &Term) -> u16;
    #[wasm_bindgen(method)]
    fn rows(this: &Term) -> u16;
    #[wasm_bindgen(method)]
    fn dispose(this: &Term);
    #[wasm_bindgen(method, js_name = setTheme)]
    fn set_theme(this: &Term, theme: &JsValue);
    /// `f(row, text)` returns the line's styled ranges.
    #[wasm_bindgen(method, js_name = setHighlighter)]
    fn set_highlighter(this: &Term, f: &js_sys::Function);
    /// Styles every line again.
    #[wasm_bindgen(method)]
    fn rehighlight(this: &Term);
    /// Whether the terminal is in application cursor mode.
    #[wasm_bindgen(method, js_name = appCursor)]
    fn app_cursor(this: &Term) -> bool;
    /// The text of the line the cursor is on.
    #[wasm_bindgen(method, js_name = cursorLine)]
    fn cursor_line(this: &Term) -> String;
    /// The cursor's logical line: `[before the cursor, the whole line]`.
    #[wasm_bindgen(method, js_name = cmdLine)]
    fn cmd_line(this: &Term) -> js_sys::Array;
    /// Whether a full-screen program has the alternate screen.
    #[wasm_bindgen(method, js_name = isAlt)]
    fn is_alt(this: &Term) -> bool;
    /// `f([{ type, name, bytes }])` gets pasted or dropped images; `null`
    /// leaves them to the browser.
    #[wasm_bindgen(method, js_name = setImageHandler)]
    fn set_image_handler(this: &Term, f: &JsValue);
    /// `f()` runs after each write once xterm.js has parsed it.
    #[wasm_bindgen(method, js_name = setWrittenHandler)]
    fn set_written_handler(this: &Term, f: &JsValue);
    /// A short message over the terminal.
    #[wasm_bindgen(method)]
    fn notice(this: &Term, text: &str);
}

impl Term {
    fn print(&self, bytes: &[u8]) {
        self.write(&js_sys::Uint8Array::from(bytes));
    }

    /// A line of the page's own (dim), not the host's.
    fn say(&self, text: &str) {
        self.print(format!("\x1b[2m{text}\x1b[0m\r\n").as_bytes());
    }

    /// An error line (red).
    fn warn(&self, text: &str) {
        self.print(format!("\x1b[31m{text}\x1b[0m\r\n").as_bytes());
    }

    fn size(&self) -> TermSize {
        TermSize {
            cols: self.cols(),
            rows: self.rows(),
            px_width: 0,
            px_height: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TabState {
    Connecting,
    Open,
    Closed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: u32,
    pub title: String,
    pub workspace: WorkspaceId,
    pub host: HostId,
    pub state: TabState,
    /// The tmux session this tab attaches to ("Start in tmux").
    pub tmux: Option<String>,
    /// A Files tab (SFTP) rather than a terminal.
    pub files: bool,
    /// A tab listing the host's tmux sessions rather than a terminal.
    pub tmux_list: Option<crate::tmux::Mode>,
    /// The host's Services tab (#107) rather than a terminal.
    pub services: bool,
    /// The host's Docker tab (#106) rather than a terminal.
    pub docker: bool,
    /// The server file this tab edits (#157) rather than a terminal.
    pub editor: Option<String>,
    /// The file has changes that are not saved.
    pub unsaved: bool,
    /// What this terminal runs instead of the login shell (a container's
    /// shell, #106), again on reconnect.
    pub run: Option<String>,
    /// The session on the server this tab is attached to (server
    /// sessions). Closing the tab leaves it running there.
    pub server: Option<uuid::Uuid>,
    /// The host tab this one is a tool of (page 6): its row in the tab
    /// row is the host tab's, and the host's tool strip switches to it.
    pub parent: Option<u32>,
}

impl Tab {
    /// A terminal, not a Files, tmux or Services tab.
    pub fn is_terminal(&self) -> bool {
        !self.files
            && self.tmux_list.is_none()
            && !self.services
            && !self.docker
            && self.editor.is_none()
    }

    /// The tool this tab shows.
    pub fn tool(&self) -> ToolKind {
        if self.files || self.editor.is_some() {
            ToolKind::Files
        } else if self.tmux_list.is_some() {
            ToolKind::Tmux
        } else if self.services {
            ToolKind::Services
        } else if self.docker {
            ToolKind::Docker
        } else {
            ToolKind::Terminal
        }
    }
}

type OnData = Closure<dyn FnMut(js_sys::Uint8Array)>;
type OnResize = Closure<dyn FnMut(u16, u16)>;
type OnStyle = Closure<dyn FnMut(f64, String) -> js_sys::Float64Array>;
type OnImages = Closure<dyn FnMut(js_sys::Array)>;
type OnWritten = Closure<dyn FnMut()>;

/// What a tab holds besides what the page shows.
struct Live {
    term: Term,
    session: Option<Session>,
    /// The host's figures for the status bar (#115), per connection.
    bar: opnterm_web_core::metrics::BarPoller,
    /// The session's highlighting (set when it connects).
    lines: Rc<RefCell<Option<Lines>>>,
    /// The host's own terminal theme (#112), set when it connects.
    own_theme: Rc<RefCell<Option<String>>>,
    /// The terminal's callbacks: kept as long as it is.
    _callbacks: (OnData, OnResize, OnStyle, OnImages, OnWritten),
}

/// A command whose output is being saved (#17).
struct Capturing {
    capture: opnterm_web_core::capture::Capture,
    started: f64,
    done: Rc<dyn Fn(opnterm_web_core::capture::Outcome)>,
    ticker: Option<IntervalHandle>,
}

/// How often a running capture is checked.
const CAPTURE_TICK_MS: u64 = 100;

/// Where a new tab goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The focused pane.
    Here,
    /// A new pane beside `PaneId` (`Horizontal`: right, `Vertical`: below).
    Split(PaneId, SplitDir),
}

/// What a terminal's status line says about highlighting: the label and
/// the profile's id (the snippets panel shows that profile's snippets).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Styling {
    pub label: Option<String>,
    pub profile: Option<String>,
}

/// A question waiting for an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    HostKey {
        hop: String,
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        other_key_types: Vec<String>,
    },
    Login {
        hop: String,
        username: Option<String>,
        /// Where the login can be saved, if anywhere.
        offer: Option<SaveOffer>,
    },
    Keyboard {
        hop: String,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    },
    Telnet {
        host: String,
    },
    /// The host shows another key than the saved one.
    HostKeyChanged {
        hop: String,
        changed: ChangedKey,
    },
}

enum Reply {
    Yes(oneshot::Sender<bool>),
    Login(oneshot::Sender<Option<(String, Secret, SaveFor)>>),
    Answers(oneshot::Sender<Option<Vec<Secret>>>),
}

/// The tabs' state, shared by the page.
#[derive(Clone, Copy)]
pub struct Terms {
    /// Each tab's host, title and state, in the order they were opened.
    pub tabs: RwSignal<Vec<Tab>>,
    /// The panes and which tab each shows (the apps' layout model; its tab
    /// ids are the page's).
    pub bench: RwSignal<Workbench>,
    /// The focused tab; `None` shows the hosts instead of the sessions.
    pub active: RwSignal<Option<u32>>,
    /// Highlighting per terminal tab.
    pub styling: RwSignal<HashMap<u32, Styling>>,
    /// The Commands panel beside the sessions: when it shows, its pins.
    pub commands: crate::commands::Commands,
    /// The terminals closed on this page, the latest last, to open again.
    pub closed: RwSignal<Vec<SavedTab>>,
    /// A narrow screen (a phone): one pane at a time, and the extra-keys
    /// row under terminals.
    pub phone: RwSignal<bool>,
    /// The tab being dragged to another pane.
    pub dragging: RwSignal<Option<u32>>,
    /// Each terminal's size in columns and rows (for the status bar).
    pub sizes: RwSignal<HashMap<u32, (u16, u16)>>,
    /// Each SSH terminal's host figures ("CPU 12%  MEM 41%  Disk / 62%"),
    /// for the status bar (#115).
    pub stats: RwSignal<HashMap<u32, String>>,
    live: StoredValue<HashMap<u32, Live>, LocalStorage>,
    next: StoredValue<u32>,
    /// Questions, oldest first; the first is shown.
    questions: RwSignal<Vec<(u32, Question)>>,
    replies: StoredValue<HashMap<u32, Reply>, LocalStorage>,
    /// Tabs the server refused at the session limit: the account's
    /// sessions, listed to end one (#116).
    pub limits: RwSignal<HashMap<u32, Limit>>,
    /// "Send and save output..." picked in a snippet's menu (#17): the
    /// snippets panel asks for the file name.
    pub save_snippet: RwSignal<Option<opnterm_web_core::core::ids::SnippetId>>,
    captures: StoredValue<HashMap<u32, Capturing>, LocalStorage>,
    /// What each terminal tab does on its own (page 3, Terminal).
    behaviour: StoredValue<HashMap<u32, TabBehaviour>, LocalStorage>,
    /// The automatic reconnect try each closed tab is waiting for.
    pub retrying: RwSignal<HashMap<u32, u32>>,
    /// Terminal tabs showing the sudo fill offer (a sudo prompt is on the
    /// cursor line and a password is saved).
    pub sudo_offer: RwSignal<HashSet<u32>>,
    /// Each terminal tab's host's quick actions (the strip over it).
    pub quick: RwSignal<HashMap<u32, Vec<opnterm_web_core::core::model::QuickAction>>>,
    /// The next tab opened for this host joins this host tab (the tool
    /// strip opened it): see [`Terms::add_tab`].
    pub joining: RwSignal<Option<(HostId, u32)>>,
    /// Which tool of each host tab was shown last (host tab id -> tab id).
    pub face: RwSignal<HashMap<u32, u32>>,
    /// A server file an editor saved: the host's Files list it anew.
    pub file_saved: RwSignal<Option<(HostId, String)>>,
}

/// What a terminal tab does on its own, kept for the tab's life (so the
/// startup snippet is typed once per tab, not per connection). The logic is
/// `opnterm_core::terminal_behaviour`'s, as in the apps.
struct TabBehaviour {
    plan: TerminalPlan,
    /// "When the shell exits" and Enter reconnecting a kept tab.
    keep: KeepTab,
    /// The startup snippet is typed once, when a prompt shows.
    startup: StartupOnce,
    startup_bytes: Option<Vec<u8>>,
    /// Waiting to look at the screen for a prompt.
    checking: bool,
    /// "Reconnect on its own": the tries since the connection dropped.
    retry: AutoReconnect,
    timer: Option<TimeoutHandle>,
    /// Esc or typing by hand dismissed the sudo offer for this prompt.
    sudo_quiet: bool,
    /// Waiting to look at the screen for a sudo prompt.
    sudo_checking: bool,
}

/// A tab's session-limit banner (#116).
#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub title: String,
    pub body: String,
    /// The account's sessions; `None` when the list can't be had.
    pub sessions: Option<Vec<opnterm_web_core::proto::server_sessions::Running>>,
    /// Ending sessions: the buttons wait.
    pub busy: bool,
}

/// How many closed terminals are remembered, to open again.
const MAX_CLOSED: usize = 20;

/// Narrower than 720px is a phone: one pane at a time, and the phone's
/// own layout (no rail, title bar or pane cards). `static/style.css` uses
/// the same width.
const PHONE_QUERY: &str = "(max-width: 719px)";

/// Whether the screen is narrow, following changes (a phone turned
/// sideways, a window made narrower).
fn narrow_screen() -> RwSignal<bool> {
    let m = web_sys::window().and_then(|w| w.match_media(PHONE_QUERY).ok().flatten());
    let narrow = RwSignal::new(m.as_ref().is_some_and(|m| m.matches()));
    if let Some(m) = m {
        let mine = m.clone();
        let on_change = Closure::<dyn FnMut()>::new(move || narrow.set(mine.matches()));
        m.set_onchange(Some(on_change.as_ref().unchecked_ref()));
        // For as long as the page is open.
        on_change.forget();
    }
    narrow
}

fn tab_id(id: u32) -> TabId {
    TabId(u64::from(id))
}

impl Terms {
    pub fn new() -> Self {
        Terms {
            tabs: RwSignal::new(Vec::new()),
            bench: RwSignal::new(Workbench::new()),
            active: RwSignal::new(None),
            styling: RwSignal::new(HashMap::new()),
            commands: crate::commands::Commands::new(),
            closed: RwSignal::new(Vec::new()),
            limits: RwSignal::new(HashMap::new()),
            save_snippet: RwSignal::new(None),
            captures: StoredValue::new_local(HashMap::new()),
            phone: narrow_screen(),
            dragging: RwSignal::new(None),
            sizes: RwSignal::new(HashMap::new()),
            stats: RwSignal::new(HashMap::new()),
            live: StoredValue::new_local(HashMap::new()),
            next: StoredValue::new(1),
            questions: RwSignal::new(Vec::new()),
            replies: StoredValue::new_local(HashMap::new()),
            behaviour: StoredValue::new_local(HashMap::new()),
            retrying: RwSignal::new(HashMap::new()),
            sudo_offer: RwSignal::new(HashSet::new()),
            quick: RwSignal::new(HashMap::new()),
            joining: RwSignal::new(None),
            face: RwSignal::new(HashMap::new()),
            file_saved: RwSignal::new(None),
        }
    }

    /// Notes the Terminal settings of tab `id`'s (re)connection. What the
    /// tab did so far (the startup snippet typed, a kept tab) stays.
    fn note_plan(&self, id: u32, plan: &TerminalPlan) {
        self.behaviour.update_value(|b| match b.get_mut(&id) {
            Some(t) => t.plan = plan.clone(),
            None => {
                b.insert(
                    id,
                    TabBehaviour {
                        plan: plan.clone(),
                        keep: KeepTab::default(),
                        startup: StartupOnce::default(),
                        startup_bytes: plan.startup.clone(),
                        checking: false,
                        retry: AutoReconnect::default(),
                        timer: None,
                        sudo_quiet: false,
                        sudo_checking: false,
                    },
                );
            }
        });
        self.quick.update(|q| {
            q.insert(id, plan.quick_actions.clone());
        });
    }

    /// Whether commands typed in tab `id` are kept: the host's "Command
    /// history" and the page's own switch.
    fn history_on(&self, id: u32) -> bool {
        let host = self
            .behaviour
            .with_value(|b| b.get(&id).is_none_or(|t| t.plan.history));
        history_gate(host, crate::history::enabled())
    }

    /// Stops a tab's pending automatic try.
    fn stop_retry(&self, id: u32) {
        let timer = self
            .behaviour
            .try_update_value(|b| b.get_mut(&id).and_then(|t| t.timer.take()))
            .flatten();
        if let Some(h) = timer {
            h.clear();
        }
        self.retrying.update(|r| {
            r.remove(&id);
        });
    }

    /// The connection came back: the next drop starts from the first try.
    fn connected(&self, id: u32) {
        self.stop_retry(id);
        self.behaviour.update_value(|b| {
            if let Some(t) = b.get_mut(&id) {
                t.retry.connected();
            }
        });
    }

    /// Tab `id` ended with `reason` and is shown closed. "When the
    /// connection drops" tries again by itself, when set; a shell that
    /// exited closes the tab only when it exited cleanly and "Close the
    /// tab" is set, else the tab stays and Enter reconnects.
    fn ended(&self, ctx: Ctx, id: u32, reason: &CloseReason) {
        let plan = self
            .behaviour
            .with_value(|b| b.get(&id).map(|t| t.plan.clone()));
        let Some(plan) = plan else { return };
        if connection_lost(reason) {
            if plan.on_drop == opnterm_web_core::core::model::OnDrop::Reconnect {
                self.schedule_retry(ctx, id);
            }
            return;
        }
        let outcome = self
            .behaviour
            .try_update_value(|b| b.get_mut(&id).map(|t| t.keep.on_exit(plan.on_exit, reason)))
            .flatten();
        match outcome {
            Some(ExitOutcome::Close) => self.close(id),
            Some(ExitOutcome::Keep) => self.with_term(id, |t| t.say(SESSION_ENDED_KEEP)),
            None => {}
        }
    }

    /// Waits for the next automatic try (2, 4, 8, 16, 32, then 60 s, ten in
    /// all); the tab's Reconnect stays when they are used up. Closing the
    /// tab stops it.
    fn schedule_retry(&self, ctx: Ctx, id: u32) {
        let next = self
            .behaviour
            .try_update_value(|b| b.get_mut(&id).and_then(|t| t.retry.next_try()))
            .flatten();
        let Some((n, wait)) = next else {
            self.retrying.update(|r| {
                r.remove(&id);
            });
            return;
        };
        self.retrying.update(|r| {
            r.insert(id, n);
        });
        let terms = *self;
        let handle = set_timeout_with_handle(
            move || {
                let waiting = terms.tabs.with_untracked(|t| {
                    t.iter()
                        .any(|t| t.id == id && matches!(t.state, TabState::Closed(_)))
                });
                if waiting && terms.retrying.with_untracked(|r| r.contains_key(&id)) {
                    reconnect_as(ctx, terms, id, false);
                }
            },
            wait,
        );
        if let Ok(h) = handle {
            self.behaviour.update_value(|b| {
                if let Some(t) = b.get_mut(&id) {
                    t.timer = Some(h);
                }
            });
        }
    }

    /// An automatic try that could not even start (no plan: the vault is
    /// busy or locked, the host is gone): the next try is scheduled, or the
    /// tab shows Reconnect once they are used up. A try the user asked for
    /// has nothing pending, so only its warning shows.
    fn failed_try(&self, ctx: Ctx, id: u32) {
        if self.retrying.with_untracked(|r| r.contains_key(&id)) {
            self.schedule_retry(ctx, id);
        }
    }

    /// Keys typed in a closed, kept tab: Enter reconnects it.
    fn enter_reconnects(&self, id: u32, bytes: &[u8]) -> bool {
        bytes.contains(&b'\r')
            && self
                .behaviour
                .try_update_value(|b| b.get_mut(&id).is_some_and(|t| t.keep.enter()))
                .unwrap_or(false)
    }

    /// Whether tab `id` has a password to offer at sudo prompts.
    fn has_sudo(&self, id: u32) -> bool {
        self.behaviour
            .with_value(|b| b.get(&id).is_some_and(|t| t.plan.sudo_password.is_some()))
    }

    /// Shows or hides the sudo fill offer for tab `id`'s cursor line, a
    /// moment after output is on the screen (xterm has parsed it).
    fn check_sudo(&self, id: u32) {
        if !self.has_sudo(id) {
            return;
        }
        let wanted = self
            .behaviour
            .try_update_value(|b| {
                b.get_mut(&id).is_some_and(|t| {
                    let wanted = !t.sudo_checking;
                    t.sudo_checking |= wanted;
                    wanted
                })
            })
            .unwrap_or(false);
        if !wanted {
            return;
        }
        let terms = *self;
        set_timeout(
            move || {
                let mut line = String::new();
                terms.with_term(id, |t| line = t.cursor_line());
                let prompt = opnterm_web_core::core::sudo::is_sudo_prompt(&line);
                let quiet = terms
                    .behaviour
                    .try_update_value(|b| {
                        let t = b.get_mut(&id)?;
                        t.sudo_checking = false;
                        if !prompt {
                            t.sudo_quiet = false;
                        }
                        Some(t.sudo_quiet)
                    })
                    .flatten()
                    .unwrap_or(true);
                let on = prompt && !quiet;
                let _ = terms.sudo_offer.try_update(|s| {
                    if on {
                        s.insert(id);
                    } else {
                        s.remove(&id);
                    }
                });
            },
            std::time::Duration::from_millis(150),
        );
    }

    /// Takes the offer down; `quiet` keeps it down until the prompt is gone.
    fn drop_sudo_offer(&self, id: u32, quiet: bool) {
        let _ = self.sudo_offer.try_update(|s| {
            s.remove(&id);
        });
        if quiet {
            self.behaviour.update_value(|b| {
                if let Some(t) = b.get_mut(&id) {
                    t.sudo_quiet = true;
                }
            });
        }
    }

    /// Fills tab `id`'s sudo prompt and gives its terminal the keyboard.
    fn fill_sudo(&self, id: u32) {
        self.type_sudo_password(id);
        self.with_term(id, |t| t.focus());
    }

    /// The offer in tab `from` was answered with a key: filled with Enter,
    /// or put away. The other panes of the shared keyboard group that offer
    /// to fill their sudo password do the same, each with its own.
    fn answer_shared_sudo(&self, from: u32, fill: bool) {
        let targets = self.bench.with_untracked(|b| b.input_targets(tab_id(from)));
        for t in targets.into_iter().map(|t| t.0 as u32) {
            if t != from && self.offers_sudo(t) && self.takes_shared_input(t) {
                self.answer_sudo(t, fill);
            }
        }
    }

    fn answer_sudo(&self, id: u32, fill: bool) {
        if fill {
            self.type_sudo_password(id);
        } else {
            self.drop_sudo_offer(id, true);
        }
    }

    fn offers_sudo(&self, id: u32) -> bool {
        self.sudo_offer.with_untracked(|o| o.contains(&id))
    }

    /// Types the saved password and Enter into tab `id`'s sudo prompt. It is
    /// not kept in the command history or typed into shared panes.
    fn type_sudo_password(&self, id: u32) {
        let pw = self
            .behaviour
            .with_value(|b| b.get(&id).and_then(|t| t.plan.sudo_password.clone()));
        let s = self
            .live
            .with_value(|l| l.get(&id).and_then(|l| l.session.clone()));
        self.drop_sudo_offer(id, true);
        if let (Some(pw), Some(s)) = (pw, s) {
            let mut bytes = pw.expose().as_bytes().to_vec();
            bytes.push(b'\r');
            s.send(bytes);
        }
    }

    /// Types the startup snippet once a prompt shows (looked for a moment
    /// after output is on the screen, when xterm has parsed it).
    fn check_startup(&self, id: u32) {
        let wanted = self
            .behaviour
            .try_update_value(|b| {
                b.get_mut(&id).is_some_and(|t| {
                    let wanted = t.startup_bytes.is_some() && !t.checking;
                    t.checking |= wanted;
                    wanted
                })
            })
            .unwrap_or(false);
        if !wanted {
            return;
        }
        let terms = *self;
        set_timeout(
            move || {
                let mut line = String::new();
                terms.with_term(id, |t| line = t.cursor_line());
                let bytes = terms
                    .behaviour
                    .try_update_value(|b| {
                        let t = b.get_mut(&id)?;
                        t.checking = false;
                        let has = t.startup_bytes.is_some();
                        if t.startup.due(has, &line) {
                            t.startup_bytes.take()
                        } else {
                            None
                        }
                    })
                    .flatten();
                if let Some(bytes) = bytes {
                    terms.send_to(id, &bytes);
                }
            },
            std::time::Duration::from_millis(150),
        );
    }

    /// Asks the front terminal's host for its figures when they are due
    /// (every 3 s; nothing for a host that gives none or kept failing).
    /// Background tabs ask nothing (#115).
    pub(crate) fn poll_host_stats(&self) {
        let Some(id) = self.active.get_untracked() else {
            return;
        };
        let now = browser::unix_ms().max(0) as u64;
        let runner = self.live.try_update_value(|l| {
            let l = l.get_mut(&id)?;
            let runner = l.session.as_ref()?.runner()?;
            l.bar.start(now).then_some(runner)
        });
        let Some(Some(runner)) = runner else {
            return;
        };
        let me = *self;
        leptos::task::spawn_local(async move {
            let out = runner.run(opnterm_web_core::metrics::BAR_COMMAND).await;
            let now = browser::unix_ms().max(0) as u64;
            let label = me.live.try_update_value(|l| {
                let l = l.get_mut(&id)?;
                l.bar
                    .done(now, out.as_ref().map(|(o, _)| o.as_str()).map_err(|_| ()));
                Some(l.bar.shown().and_then(|s| s.label()))
            });
            if let Some(Some(label)) = label {
                me.stats.update(|m| match label {
                    Some(l) => {
                        m.insert(id, l);
                    }
                    None => {
                        m.remove(&id);
                    }
                });
            }
        });
    }

    /// A number for a question (tabs take theirs from the layout).
    pub(crate) fn next_id(&self) -> u32 {
        let id = self.next.get_value();
        self.next.set_value(id + 1);
        id
    }

    /// Adds a tab where `place` says and shows it. `ready` gets its id
    /// before its view is made (the view may be made at once).
    pub(crate) fn add_tab(&self, mut tab: Tab, place: Place, ready: impl FnOnce(u32)) -> u32 {
        let kind = if tab.files {
            TabKind::Files(tab.host)
        } else if tab.editor.is_some() {
            TabKind::Editor(tab.host)
        } else if tab.tmux_list.is_some() {
            TabKind::Tmux(tab.host)
        } else if tab.services {
            TabKind::Services(tab.host)
        } else if tab.docker {
            TabKind::Docker(tab.host)
        } else {
            TabKind::Host(tab.host)
        };
        let title = tab.title.clone();
        // A tool the host's strip opened joins that host tab, in its pane.
        let join = self
            .joining
            .get_untracked()
            .filter(|(h, p)| {
                *h == tab.host
                    && tab.editor.is_none()
                    && matches!(place, Place::Here)
                    && self.tabs.with_untracked(|t| t.iter().any(|t| t.id == *p))
            })
            .map(|(_, p)| p);
        self.joining.set(None);
        let id = self
            .bench
            .try_update(|b| match place {
                Place::Split(pane, dir) => b
                    .split_with(pane, dir, kind, title.clone())
                    .map(|(_, t)| t)
                    .unwrap_or_else(|| b.open(kind, title.clone())),
                Place::Here => {
                    let t = b.open(kind, title.clone());
                    if let Some(pane) = join.and_then(|p| b.pane_of(tab_id(p))) {
                        b.move_tab(t, pane, usize::MAX);
                    }
                    t
                }
            })
            .map(|t| t.0 as u32)
            .unwrap_or(0);
        tab.id = id;
        tab.parent = join;
        ready(id);
        self.tabs.update(|t| t.push(tab));
        self.show(Some(id));
        id
    }

    pub(crate) fn set_state(&self, id: u32, state: TabState) {
        let status = match &state {
            TabState::Connecting => TabStatus::Connecting,
            TabState::Open => TabStatus::Connected,
            TabState::Closed(why) => TabStatus::Disconnected(why.clone()),
        };
        self.bench.update(|b| b.set_status(tab_id(id), status));
        self.tabs.update(|t| {
            if let Some(t) = t.iter_mut().find(|t| t.id == id) {
                t.state = state;
            }
        });
    }

    fn with_term(&self, id: u32, f: impl FnOnce(&Term)) {
        self.live.with_value(|l| {
            if let Some(l) = l.get(&id) {
                f(&l.term);
            }
        });
    }

    /// Shows a tab (focusing its pane, giving its terminal the keyboard),
    /// or the hosts.
    pub fn show(&self, id: Option<u32>) {
        if let Some(id) = id {
            self.bench.update(|b| b.activate(tab_id(id)));
            let host_tab = self.host_tab(id);
            self.face.update(|f| {
                f.insert(host_tab, id);
            });
        }
        self.active.set(id);
        if let Some(id) = id {
            // After the page has made it visible.
            let me = *self;
            set_timeout(
                move || {
                    me.with_term(id, |t| {
                        t.fit();
                        t.focus();
                    })
                },
                std::time::Duration::from_millis(0),
            );
        }
    }

    /// Gives the shown tab's terminal the keyboard (a page or a Files tab
    /// has none). Not on a phone, where that opens the on-screen keyboard.
    pub fn focus_active(&self) {
        if self.phone.get_untracked() {
            return;
        }
        if let Some(id) = self.active.get_untracked() {
            self.with_term(id, |t| t.focus());
        }
    }

    /// Back to the sessions after the hosts: the focused pane's tab.
    pub fn show_sessions(&self) {
        let id = self
            .bench
            .with_untracked(|b| b.active_tab())
            .map(|t| t.0 as u32);
        self.show(id);
    }

    /// Whether tab `id` is on screen (shown in its pane, sessions shown).
    pub fn on_screen(&self, id: u32) -> bool {
        let one = self.phone.get();
        self.active.get().is_some() && self.bench.with(|b| panes::is_shown(b, tab_id(id), one))
    }

    /// Where tab `id` is drawn.
    pub fn rect(&self, id: u32) -> Rect {
        self.bench
            .with(|b| panes::rect_of(b, tab_id(id), self.phone.get()))
            .unwrap_or(Rect::FULL)
    }

    /// Ends a tab's session and removes it, and the tools of the host tab
    /// with it. A tab attached to a session on the server ends it there,
    /// keeps it or asks, as set (#116).
    /// An editor with unsaved changes asks first (#157).
    pub fn close(&self, id: u32) {
        let unsaved = self
            .tabs
            .with_untracked(|t| t.iter().any(|t| t.id == id && t.unsaved));
        if unsaved {
            crate::file_editor::ask_to_close(*self, id);
        } else {
            self.close_choosing(id, None);
        }
    }

    /// Notes whether the editor tab `id` has unsaved changes.
    pub fn set_unsaved(&self, id: u32, unsaved: bool) {
        let differs = self
            .tabs
            .with_untracked(|t| t.iter().any(|t| t.id == id && t.unsaved != unsaved));
        if differs {
            self.tabs.update(|t| {
                if let Some(t) = t.iter_mut().find(|t| t.id == id) {
                    t.unsaved = unsaved;
                }
            });
        }
    }

    /// The names of the open files with changes that are not saved.
    pub fn unsaved_files(&self) -> Vec<String> {
        self.tabs.with_untracked(|t| {
            t.iter()
                .filter(|t| t.unsaved)
                .map(|t| t.title.clone())
                .collect()
        })
    }

    /// The name tab `t` shows by: the one the user gave it, else its title,
    /// numbered when another terminal has the same one.
    pub fn label(&self, t: &Tab) -> String {
        self.bench.with(|b| match b.tab(tab_id(t.id)) {
            Some(b) if t.is_terminal() || b.given.is_some() => b.label(),
            _ => t.title.clone(),
        })
    }

    /// The name the user gave tab `id`.
    pub fn given(&self, id: u32) -> Option<String> {
        self.bench
            .with(|b| b.tab(tab_id(id)).and_then(|t| t.given.clone()))
    }

    pub fn color(&self, id: u32) -> Option<TabColor> {
        self.bench.with(|b| b.tab(tab_id(id)).and_then(|t| t.color))
    }

    /// Gives tab `id` a name; an empty one goes back to its own.
    pub fn rename(&self, id: u32, name: &str) {
        self.bench.update(|b| b.rename(tab_id(id), name));
    }

    pub fn set_color(&self, id: u32, color: Option<TabColor>) {
        self.bench.update(|b| b.set_color(tab_id(id), color));
    }

    /// Drops host tab `id` (with its tools) on the tab `on`.
    pub fn drop_on(&self, id: u32, on: u32) {
        let id = self.host_tab(id);
        let moving: Vec<TabId> = self.group_ids(id).into_iter().map(tab_id).collect();
        let shown = self.active.get_untracked();
        let from = |b: &Workbench| b.pane_of(tab_id(id));
        let before = self.bench.with_untracked(from);
        self.bench
            .update(|b| panes::drop_on(b, &moving, tab_id(on)));
        if before == self.bench.with_untracked(from) {
            self.show(shown);
        } else {
            self.show_host_tab(id);
        }
    }

    /// The host tab `id` and its tools, itself first.
    fn group_ids(&self, id: u32) -> Vec<u32> {
        let mut ids = vec![id];
        self.tabs.with_untracked(|ts| {
            ids.extend(ts.iter().filter(|t| t.parent == Some(id)).map(|t| t.id))
        });
        ids
    }

    /// The host tabs of the row `id` is in, in order.
    pub fn row_of(&self, id: u32) -> Vec<u32> {
        let one = self.phone.get_untracked();
        let ids = self.bench.with_untracked(|b| {
            b.pane_of(tab_id(id))
                .map(|p| panes::pane_tabs(b, p, one).0)
                .unwrap_or_default()
        });
        self.tabs.with_untracked(|ts| {
            ids.into_iter()
                .map(|t| t.0 as u32)
                .filter(|t| ts.iter().any(|x| x.id == *t && x.parent.is_none()))
                .collect()
        })
    }

    /// Closes the other tabs of the row `id` is in, or (`right`) only those
    /// after it. One with unsaved changes asks first.
    pub fn close_others(&self, id: u32, right: bool) {
        let row = self.row_of(id);
        let at = row.iter().position(|t| *t == id).unwrap_or(0);
        for (i, t) in row.into_iter().enumerate() {
            if i > at || (i < at && !right) {
                self.close(t);
            }
        }
        self.show_host_tab(id);
    }

    /// Moves host tab `id` into a new pane beside `pane`.
    pub fn split_moving(&self, id: u32, pane: PaneId, dir: SplitDir) {
        let new = self
            .bench
            .try_update(|b| b.split_moving(tab_id(id), pane, dir, false))
            .flatten();
        if let Some(new) = new {
            self.move_to(id, new);
        }
    }

    /// Gives tab `id` the name and color it had as `t`.
    pub fn dress(&self, id: u32, t: &SavedTab) {
        if let Some(name) = &t.given {
            self.rename(id, name);
        }
        if t.color.is_some() {
            self.set_color(id, t.color);
        }
    }

    /// Remembers a closed terminal, to open it again.
    fn note_closed(&self, id: u32) {
        let Some(t) = self
            .tabs
            .with_untracked(|t| t.iter().find(|t| t.id == id && t.is_terminal()).cloned())
        else {
            return;
        };
        let (given, color) = untrack(|| (self.given(id), self.color(id)));
        self.closed.update(|c| {
            c.push(SavedTab {
                workspace: t.workspace,
                host: t.host,
                title: t.title,
                tool: Tool::Terminal,
                tmux: t.tmux,
                run: t.run,
                server: None,
                file: None,
                parent: None,
                given,
                color,
            });
            let n = c.len();
            c.drain(..n.saturating_sub(MAX_CLOSED));
        });
    }

    /// The host tab `id` belongs to (itself when it is one).
    pub fn host_tab(&self, id: u32) -> u32 {
        self.tabs
            .with_untracked(|t| t.iter().find(|t| t.id == id).and_then(|t| t.parent))
            .unwrap_or(id)
    }

    /// Shows host tab `id`: the tool it showed last.
    pub fn show_host_tab(&self, id: u32) {
        let tool = self.face.with_untracked(|f| f.get(&id).copied());
        let there = |t: u32| self.tabs.with_untracked(|ts| ts.iter().any(|x| x.id == t));
        self.show(Some(tool.filter(|t| there(*t)).unwrap_or(id)));
    }

    /// The tabs of host tab `host_tab`: itself first, then its tools.
    pub fn group(&self, host_tab: u32) -> Vec<Tab> {
        self.tabs.with(|ts| {
            ts.iter()
                .filter(|t| t.id == host_tab || t.parent == Some(host_tab))
                .cloned()
                .collect()
        })
    }

    /// [`Self::close`]; `end`: a tab's menu chose to end its session on
    /// the server (true) or keep it (false), whatever the setting.
    pub fn close_choosing(&self, id: u32, end: Option<bool>) {
        let tools: Vec<u32> = self.tabs.with_untracked(|ts| {
            ts.iter()
                .filter(|t| t.parent == Some(id))
                .map(|t| t.id)
                .collect()
        });
        for t in tools {
            self.close_choosing(t, end);
        }
        self.face.update(|f| {
            f.remove(&id);
            f.retain(|_, v| *v != id);
        });
        let on_server = self.server_session(id);
        self.note_closed(id);
        self.remove(id);
        if let Some((sid, tmux, name)) = on_server {
            closed_on_server(sid, tmux, name, end);
        }
    }

    /// Tab `id`'s session on the server (a terminal), whether it runs tmux,
    /// and its title.
    fn server_session(&self, id: u32) -> Option<(uuid::Uuid, bool, String)> {
        self.tabs.with_untracked(|ts| {
            ts.iter()
                .find(|t| t.id == id && t.is_terminal())
                .and_then(|t| t.server.map(|s| (s, t.tmux.is_some(), t.title.clone())))
        })
    }

    /// The sessions on the server that closing the page (or signing out)
    /// ends, as set: Ask each time keeps them (the page can't ask then),
    /// and so does tmux.
    pub fn ending_with_page(&self) -> Vec<uuid::Uuid> {
        let setting = crate::look::close_server_tab();
        self.tabs.with_untracked(|ts| {
            ts.iter()
                .filter(|t| t.is_terminal())
                .filter_map(|t| {
                    let sid = t.server?;
                    (on_close(setting, t.tmux.is_some()) == OnClose::End).then_some(sid)
                })
                .collect()
        })
    }

    /// Whether closing the page loses something: changes to a file that are
    /// not saved (#157), or a connected terminal that neither the server nor
    /// tmux keeps running (#150).
    pub fn losing_with_page(&self) -> bool {
        let setting = crate::look::close_server_tab();
        self.tabs.with_untracked(|ts| {
            ts.iter().any(|t| {
                t.unsaved
                    || t.is_terminal()
                        && t.state == TabState::Open
                        && t.tmux.is_none()
                        && (t.server.is_none() || on_close(setting, false) == OnClose::End)
            })
        })
    }

    fn remove(&self, id: u32) {
        self.stop_retry(id);
        self.behaviour.update_value(|b| {
            b.remove(&id);
        });
        self.quick.update(|q| {
            q.remove(&id);
        });
        QUICK_FIRST.with(|m| m.borrow_mut().remove(&id));
        TURNS.with(|m| m.borrow_mut().remove(&id));
        crate::history::closed(id);
        crate::files::close(id);
        crate::file_editor::closed(id);
        crate::tmux::close(id);
        crate::services::close(id);
        crate::docker::close(id);
        if let Some(l) = self.live.try_update_value(|l| l.remove(&id)).flatten() {
            if let Some(s) = &l.session {
                s.close();
            }
            l.term.dispose();
        }
        self.bench.update(|b| b.close(tab_id(id)));
        self.tabs.update(|t| t.retain(|t| t.id != id));
        self.styling.update(|s| {
            s.remove(&id);
        });
        self.sizes.update(|s| {
            s.remove(&id);
        });
        self.stats.update(|s| {
            s.remove(&id);
        });
        if self.active.get_untracked().is_some() {
            self.show_sessions();
        }
    }

    /// Ends every session (sign-out): those on the server end as set, at
    /// once (the account goes next).
    pub fn close_all(&self, net: Option<&Net>) {
        if let Some(net) = net {
            server::end_on_unload(net, &self.ending_with_page());
        }
        for t in self.tabs.get_untracked() {
            self.remove(t.id);
        }
        for (_, r) in self
            .replies
            .try_update_value(std::mem::take)
            .unwrap_or_default()
        {
            drop(r);
        }
        self.questions.set(Vec::new());
        self.closed.set(Vec::new());
    }

    /// Moves a tab into `pane` (dragged onto its tab strip).
    pub fn move_to(&self, id: u32, pane: PaneId) {
        // The host tab's tools go with it.
        let ids: Vec<u32> = self.group(self.host_tab(id)).iter().map(|t| t.id).collect();
        self.bench.update(|b| {
            for t in ids {
                b.move_tab(tab_id(t), pane, usize::MAX);
            }
        });
        self.show(Some(id));
    }

    /// Keys about to go to tab `id`, for its command history (#105).
    fn record_input(&self, id: u32, bytes: &[u8]) {
        if !self.history_on(id) {
            return;
        }
        let mut kept = None;
        self.with_term(id, |t| {
            let screen = || {
                let a = t.cmd_line();
                opnterm_web_core::core::cmd_history::CursorLine {
                    before: a.get(0).as_string().unwrap_or_default(),
                    whole: a.get(1).as_string().unwrap_or_default(),
                }
            };
            kept = crate::history::input(id, bytes, screen, t.is_alt());
        });
        if let Some(line) = kept {
            self.keep_line(id, &line);
        }
    }

    /// What the host sent tab `id`, for its command history (#105).
    fn record_output(&self, id: u32, bytes: &[u8]) {
        if !self.history_on(id) {
            return;
        }
        if let Some(line) = crate::history::output(id, bytes) {
            self.keep_line(id, &line);
        }
    }

    fn keep_line(&self, id: u32, line: &str) {
        let tab = self.tabs.with_untracked(|t| {
            t.iter()
                .find(|t| t.id == id && t.is_terminal())
                .map(|t| (t.workspace, t.host))
        });
        if let Some((ws, host)) = tab {
            crate::history::keep(ws, host, line);
        }
    }

    /// Types `bytes` into terminal tab `id`; whether it had a session.
    pub fn send_to(&self, id: u32, bytes: &[u8]) -> bool {
        let s = self
            .live
            .with_value(|l| l.get(&id).and_then(|l| l.session.clone()));
        match s {
            Some(s) => {
                self.record_input(id, bytes);
                s.send(bytes.to_vec());
                true
            }
            None => false,
        }
    }

    /// Whether tab `id` takes what is typed in another pane of the shared
    /// keyboard group: a terminal whose session is open and that is not
    /// asking anything itself.
    fn takes_shared_input(&self, id: u32) -> bool {
        let live = self.bench.with_untracked(|b| {
            b.tab(tab_id(id))
                .is_some_and(opnterm_web_core::core::tabs::Tab::is_live_terminal)
        });
        let open = self.tabs.with_untracked(|t| {
            t.iter()
                .any(|t| t.id == id && t.is_terminal() && t.state == TabState::Open)
        });
        let asking = self
            .questions
            .with_untracked(|q| q.iter().any(|(t, _)| *t == id));
        live && open && !asking
    }

    /// Keys typed (or pasted) in tab `from`, already sent there: the
    /// other panes of the shared keyboard group get them too, when `from`
    /// is in it. Each gets the same bytes, but one offering to fill its
    /// sudo password only takes Enter and Esc, which answer that offer.
    fn type_shared(&self, from: u32, bytes: &[u8]) {
        let targets = self.bench.with_untracked(|b| b.input_targets(tab_id(from)));
        for t in targets.into_iter().map(|t| t.0 as u32) {
            if t == from || !self.takes_shared_input(t) {
                continue;
            }
            match bytes {
                b"\r" if self.offers_sudo(t) => self.answer_sudo(t, true),
                b"\x1b" if self.offers_sudo(t) => self.answer_sudo(t, false),
                _ if self.offers_sudo(t) => {}
                _ => {
                    self.send_to(t, bytes);
                }
            }
        }
    }

    /// Sends `command` to tab `id` and gives what it prints to `done`
    /// (#17). False when the tab has no session or is saving already.
    pub fn start_capture(
        &self,
        id: u32,
        command: &str,
        done: impl Fn(opnterm_web_core::capture::Outcome) + 'static,
    ) -> bool {
        if !self.has_session(id) || self.captures.with_value(|c| c.contains_key(&id)) {
            return false;
        }
        let mut prompt = String::new();
        self.with_term(id, |t| prompt = t.cursor_line());
        let profile = self
            .styling
            .with_untracked(|s| s.get(&id).and_then(|s| s.profile.clone()))
            .and_then(|p| opnterm_web_core::look::profile(&p));
        let mut capture = opnterm_web_core::capture::Capture::new(&prompt, command, profile, 0);
        let Some(first) = capture.start(0) else {
            return false;
        };
        let terms = *self;
        let ticker = set_interval_with_handle(
            move || terms.capture_tick(id),
            std::time::Duration::from_millis(CAPTURE_TICK_MS),
        )
        .ok();
        self.captures.update_value(|c| {
            c.insert(
                id,
                Capturing {
                    capture,
                    started: js_sys::Date::now(),
                    done: Rc::new(done),
                    ticker,
                },
            );
        });
        self.send_to(id, &first)
    }

    fn capture_now(c: &Capturing) -> u64 {
        (js_sys::Date::now() - c.started).max(0.0) as u64
    }

    fn capture_tick(&self, id: u32) {
        let step = self.captures.try_update_value(|c| {
            c.get_mut(&id).and_then(|c| {
                let now = Self::capture_now(c);
                c.capture.tick(now)
            })
        });
        self.capture_step(id, step.flatten());
    }

    fn capture_feed(&self, id: u32, data: &[u8]) {
        let step = self.captures.try_update_value(|c| {
            c.get_mut(&id).and_then(|c| {
                let now = Self::capture_now(c);
                c.capture.feed(data, now)
            })
        });
        self.capture_step(id, step.flatten());
    }

    fn capture_step(&self, id: u32, step: Option<opnterm_web_core::capture::Step>) {
        use opnterm_web_core::capture::Step;
        match step {
            Some(Step::Send(b)) => {
                self.send_to(id, &b);
            }
            Some(Step::Done(outcome)) => self.capture_finish(id, Some(outcome)),
            None => {}
        }
    }

    /// Ends tab `id`'s capture: with `outcome`, or with what came so far
    /// (the session ended).
    fn capture_finish(&self, id: u32, outcome: Option<opnterm_web_core::capture::Outcome>) {
        let Some(mut c) = self.captures.try_update_value(|c| c.remove(&id)).flatten() else {
            return;
        };
        if let Some(t) = c.ticker.take() {
            t.clear();
        }
        let outcome = outcome.unwrap_or_else(|| c.capture.stop());
        (c.done)(outcome);
    }

    /// Whether tab `id` is a terminal with a session.
    pub fn has_session(&self, id: u32) -> bool {
        self.live
            .with_value(|l| l.get(&id).is_some_and(|l| l.session.is_some()))
    }

    /// A new skin: every terminal's colours and highlighting (a host's
    /// own terminal theme stays).
    fn restyle(&self) {
        let base = palette();
        self.live.with_value(|l| {
            for live in l.values() {
                let p = base.with_terminal(live.own_theme.borrow().as_deref());
                live.term.set_theme(&term_theme(&p));
                if let Some(lines) = live.lines.borrow_mut().as_mut() {
                    lines.set_colors(p.highlight);
                }
                live.term.rehighlight();
            }
        });
    }

    fn ask(&self, q: Question, reply: Reply) {
        let id = self.next_id();
        self.replies.update_value(|r| {
            r.insert(id, reply);
        });
        self.questions.update(|qs| qs.push((id, q)));
    }

    fn answer(&self, id: u32, f: impl FnOnce(Reply)) {
        self.questions.update(|qs| qs.retain(|(q, _)| *q != id));
        if let Some(r) = self.replies.try_update_value(|r| r.remove(&id)).flatten() {
            f(r);
        }
    }

    fn yes_no(&self, q: Question) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        self.ask(q, Reply::Yes(tx));
        rx
    }
}

/// The page's answers to the questions of tab `tab`'s session.
pub(crate) fn page_ask(ctx: Ctx, terms: Terms, workspace: WorkspaceId, tab: u32) -> Rc<dyn Ask> {
    Rc::new(PageAsk {
        ctx,
        terms,
        workspace,
        tab,
        typed: Rc::default(),
    })
}

/// The page's answers to a session's questions.
struct PageAsk {
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    tab: u32,
    /// A login typed and to be saved, until it is known to work.
    typed: Rc<RefCell<Option<TypedLogin>>>,
}

impl Ask for PageAsk {
    fn host_key(&self, hop: &str, status: HostKeyStatus) -> LocalBoxFuture<'static, bool> {
        let HostKeyStatus::Unknown {
            host,
            port,
            algorithm,
            fingerprint,
            other_key_types,
        } = status
        else {
            return Box::pin(async { false });
        };
        let rx = self.terms.yes_no(Question::HostKey {
            hop: hop.to_string(),
            host,
            port,
            algorithm,
            fingerprint,
            other_key_types,
        });
        Box::pin(async move { rx.await.unwrap_or(false) })
    }

    fn host_key_changed(&self, hop: &str, changed: ChangedKey) -> LocalBoxFuture<'static, bool> {
        let rx = self.terms.yes_no(Question::HostKeyChanged {
            hop: hop.to_string(),
            changed,
        });
        Box::pin(async move { rx.await.unwrap_or(false) })
    }

    fn login(
        &self,
        host: HostId,
        hop: &str,
        username: Option<String>,
    ) -> LocalBoxFuture<'static, Option<(String, Secret)>> {
        let offer = self.ctx.with_workspace(self.workspace, |w| {
            opnterm_web_core::core::save_login::offer(host, &w.hosts, &w.folders, w.workspace_ref())
        });
        let (tx, rx) = oneshot::channel();
        self.terms.ask(
            Question::Login {
                hop: hop.to_string(),
                username,
                offer: offer.flatten(),
            },
            Reply::Login(tx),
        );
        let typed = self.typed.clone();
        Box::pin(async move {
            let (username, password, save) = rx.await.ok().flatten()?;
            *typed.borrow_mut() = (save != SaveFor::Nothing).then(|| TypedLogin {
                host,
                save,
                username: username.clone(),
                password: password.clone(),
            });
            Some((username, password))
        })
    }

    fn login_worked(&self, host: HostId) {
        let typed = self.typed.borrow_mut().take();
        let Some(login) = typed.filter(|t| t.host == host) else {
            return;
        };
        let changed = self.ctx.with_workspace(self.workspace, |w| {
            opnterm_web_core::core::save_login::with_login(&login, &w.hosts, &w.folders)
        });
        let ctx = self.ctx;
        let failed = move |why: String| {
            ctx.error.set(Some(format!(
                "Signed in, but the login was not saved: {why}"
            )));
        };
        let change = match changed.flatten() {
            Some(Changed::Host(h)) => Change::Host(h),
            Some(Changed::Folder(f)) => Change::Folder(f),
            None => return failed("the host is gone.".into()),
        };
        ctx.change(change, move |r| {
            if let Err(e) = r {
                failed(e.to_string());
            }
        });
    }

    fn keyboard_interactive(
        &self,
        hop: &str,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    ) -> LocalBoxFuture<'static, Option<Vec<Secret>>> {
        let (tx, rx) = oneshot::channel();
        self.terms.ask(
            Question::Keyboard {
                hop: hop.to_string(),
                name,
                instructions,
                prompts,
            },
            Reply::Answers(tx),
        );
        Box::pin(async move { rx.await.ok().flatten() })
    }

    fn save_trusted(&self, entry: KnownHostEntry) -> LocalBoxFuture<'static, Result<(), String>> {
        Box::pin(save_known_host(self.ctx, self.workspace, entry))
    }

    fn send_changes(&self) -> LocalBoxFuture<'static, bool> {
        let ctx = self.ctx;
        Box::pin(async move {
            // Taken: a sync is under way, and this one follows it.
            let waiting = move || {
                ctx.account
                    .with_value(|a| a.as_ref().is_none_or(|a| a.unsynced() > 0))
            };
            if waiting() {
                ctx.sync().await;
            }
            !waiting()
        })
    }

    fn trusted(&self, entry: KnownHostEntry) {
        let (ctx, terms, ws, tab) = (self.ctx, self.terms, self.workspace, self.tab);
        leptos::task::spawn_local(async move {
            if let Err(e) = save_known_host(ctx, ws, entry).await {
                let text =
                    format!("The host key is trusted for this session but was not saved: {e}");
                let shown = terms.live.with_value(|l| l.contains_key(&tab));
                if shown {
                    terms.with_term(tab, |t| t.warn(&text));
                } else {
                    // A Files tab has no terminal to say it in.
                    ctx.error.set(Some(text));
                }
            }
        });
    }
}

/// Saves a trusted host key in `ws` and syncs it.
async fn save_known_host(ctx: Ctx, ws: WorkspaceId, entry: KnownHostEntry) -> Result<(), String> {
    let Some(mut a) = ctx.take_when_free().await else {
        return Err("the vault is locked or busy".into());
    };
    let res = a.save_known_host(ws, &entry, browser::unix_ms()).await;
    // Keep the stored items current (as every other change does): a
    // reload starts from them, and would ask about the key again
    // until its first sync had pulled the known host back.
    let stored = (crate::app::cache_key(a.user().id), a.cache().to_json());
    ctx.put_back(a);
    browser::save(&stored.0, &stored.1).await;
    res
}

/// The plan for `host`: a saved host's, or a quick-connect host's.
fn plan_for(
    ctx: Ctx,
    w: &WorkspaceView,
    host: HostId,
    open_sessions: &[&str],
) -> Result<ConnectPlan, PlanError> {
    match ctx.quick.with_untracked(|q| q.get(&host).cloned()) {
        Some(h) => plan_quick(w, &h, open_sessions),
        None => plan(w, host, open_sessions),
    }
}

/// Quick connect (`user@host:port` typed in the search): a terminal on a
/// host that is not saved, in workspace `ws`; Save as host keeps it.
pub fn quick_connect(
    ctx: Ctx,
    terms: Terms,
    ws: WorkspaceId,
    t: &opnterm_web_core::core::quick::QuickTarget,
    place: Place,
) {
    let h = opnterm_web_core::core::quick::quick_host(t, ws);
    let id = h.id;
    ctx.quick.update(|q| {
        q.insert(id, h);
    });
    open_host(ctx, terms, ws, id, place);
}

/// Runs `command` (a quick action of the host) in `host`'s terminal: the
/// open one when there is, else a new one that types it once connected.
pub fn run_quick(ctx: Ctx, terms: Terms, workspace: WorkspaceId, host: HostId, command: &str) {
    let bytes = quick_action_bytes(command);
    let open = terms.tabs.with_untracked(|t| {
        t.iter()
            .filter(|t| t.host == host && t.is_terminal() && t.state == TabState::Open)
            .map(|t| t.id)
            .max()
    });
    match open {
        Some(id) => {
            terms.show(Some(id));
            terms.send_to(id, &bytes);
        }
        None => {
            QUICK_NEXT.with(|q| *q.borrow_mut() = Some((host, bytes)));
            open_host(ctx, terms, workspace, host, Place::Here);
        }
    }
}

/// Opens a terminal to `host`. With "Start in tmux" on, the host's running
/// tmux sessions are shown first (when there are any) to pick one or start
/// a new one.
pub fn open_host(ctx: Ctx, terms: Terms, workspace: WorkspaceId, host: HostId, place: Place) {
    open_host_as(ctx, terms, workspace, host, place, Start::Pick);
}

/// Opens a terminal attached to the tmux session `session`, or to a new one
/// (named apart from `existing`, the sessions already running).
pub fn open_host_in_tmux(
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    place: Place,
    session: Option<String>,
    existing: Vec<String>,
) {
    open_host_as(
        ctx,
        terms,
        workspace,
        host,
        place,
        Start::Tmux { session, existing },
    );
}

/// How a terminal starts.
enum Start {
    /// As the host's settings say; with tmux on, pick a session first.
    Pick,
    /// In this tmux session, or a new one apart from `existing`.
    Tmux {
        session: Option<String>,
        existing: Vec<String>,
    },
    /// Running `command` (titled `title`) instead of the login shell.
    Run { command: String, title: String },
}

/// Opens a terminal running `command` instead of the login shell (a
/// container's shell from the Docker tab), titled `title`.
pub fn open_host_running(
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    command: String,
    title: String,
) {
    open_host_as(
        ctx,
        terms,
        workspace,
        host,
        Place::Here,
        Start::Run { command, title },
    );
}

/// Whether connecting asks for a login (then the session list is skipped,
/// so the login is not asked twice).
fn asks_login(p: &ConnectPlan) -> bool {
    std::iter::once(&p.target)
        .chain(p.jumps.iter())
        .any(|h| matches!(h.login, opnterm_web_core::connect::Login::Ask { .. }))
}

fn open_host_as(
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    place: Place,
    start: Start,
) {
    // A quick action picked on the host's card: typed once this tab
    // connects.
    let quick_first = QUICK_NEXT
        .with(|q| q.borrow_mut().take())
        .filter(|(h, _)| *h == host)
        .map(|(_, bytes)| bytes);
    if !ctx.server.get_untracked().is_ready() {
        ctx.error.set(Some(crate::text::NOT_READY.into()));
        return;
    }
    let mut taken: Vec<String> = terms
        .tabs
        .get_untracked()
        .iter()
        .filter(|t| t.host == host)
        .filter_map(|t| t.tmux.clone())
        .collect();
    if let Start::Tmux { existing, .. } = &start {
        taken.extend(existing.iter().cloned());
    }
    let refs: Vec<&str> = taken.iter().map(String::as_str).collect();
    let planned = ctx.with_workspace(workspace, |w| plan_for(ctx, w, host, &refs));
    let mut title = None;
    let p = match planned {
        Some(Ok(mut p)) => {
            match start {
                Start::Run { command, title: t } => {
                    p.tmux_session = None;
                    p.run = Some(command);
                    title = Some(t);
                }
                Start::Pick if p.tmux_session.is_some() && !asks_login(&p) => {
                    crate::tmux::open(ctx, terms, workspace, host, crate::tmux::Mode::Pick, place);
                    return;
                }
                Start::Tmux {
                    session: Some(name),
                    ..
                } => p.tmux_session = Some(name),
                // New session, from the tmux tab: in tmux even when the
                // host does not start in it.
                Start::Tmux { session: None, .. } if p.tmux_session.is_none() => {
                    p.tmux_session = Some(opnterm_web_core::core::tmux::tmux_session_name(
                        &p.target.name,
                        &refs,
                    ));
                }
                _ => {}
            }
            p
        }
        Some(Err(e)) => {
            ctx.plan_error(workspace, &e);
            return;
        }
        None => {
            ctx.error
                .set(Some("The vault is busy. Try again in a moment.".into()));
            return;
        }
    };
    ctx.error.set(None);
    leptos::task::spawn_local(async move {
        open_planned(
            ctx,
            terms,
            (workspace, host),
            place,
            p,
            title,
            quick_first,
            None,
        )
        .await;
    });
}

/// Opens a tab connecting as `p` says (attached to `server`'s session while
/// that runs), once its questions are answered. The tab, unless one was a no.
#[allow(clippy::too_many_arguments)]
async fn open_planned(
    ctx: Ctx,
    terms: Terms,
    (workspace, host): (WorkspaceId, HostId),
    place: Place,
    p: ConnectPlan,
    title: Option<String>,
    quick_first: Option<Vec<u8>>,
    server: Option<uuid::Uuid>,
) -> Option<u32> {
    if p.unencrypted() {
        let ok = terms
            .yes_no(Question::Telnet {
                host: p.target.name.clone(),
            })
            .await
            .unwrap_or(false);
        if !ok {
            return None;
        }
    }
    // A rule may hold opening a terminal until someone approves (#110).
    let item = crate::approvals::Item::new(
        workspace,
        host,
        opnterm_web_core::proto::approvals::ActionKind::Terminal,
        "Open a terminal",
    )
    .detail(p.run.as_deref().unwrap_or_default());
    let approved = match crate::approvals::gate(ctx, vec![item]).await {
        Ok(ids) => ids,
        Err(why) => {
            ctx.error.set(Some(why));
            return None;
        }
    };
    let tab = Tab {
        id: 0,
        title: title.unwrap_or_else(|| p.target.name.clone()),
        workspace,
        host,
        state: TabState::Connecting,
        tmux: p.tmux_session.clone(),
        files: false,
        tmux_list: None,
        services: false,
        docker: false,
        editor: None,
        unsaved: false,
        run: p.run.clone(),
        server,
        parent: None,
    };
    if ctx
        .with_workspace(workspace, |w| w.host(host).is_some())
        .unwrap_or(false)
    {
        crate::palette::note_recent(host);
    }
    // The terminal view starts the connection once it is on the page.
    let id = terms.add_tab(tab, place, |id| {
        if let Some(bytes) = quick_first {
            QUICK_FIRST.with(|m| m.borrow_mut().insert(id, bytes));
        }
        PENDING.with(|m| m.borrow_mut().insert(id, p));
        if !approved.is_empty() {
            APPROVED.with(|m| m.borrow_mut().insert(id, approved));
        }
    });
    Some(id)
}

/// Opens again a terminal that was open before the page was refreshed
/// (#150): in its tmux session, with its command, or attached to its
/// session on the server.
pub(crate) async fn open_again(
    ctx: Ctx,
    terms: Terms,
    t: &opnterm_web_core::open_tabs::SavedTab,
) -> Option<u32> {
    let mut p = match ctx.with_workspace(t.workspace, |w| plan_for(ctx, w, t.host, &[])) {
        Some(Ok(p)) => p,
        Some(Err(e)) => {
            ctx.plan_error(t.workspace, &e);
            return None;
        }
        None => return None,
    };
    p.tmux_session = t.tmux.clone();
    p.run = t.run.clone();
    open_planned(
        ctx,
        terms,
        (t.workspace, t.host),
        Place::Here,
        p,
        Some(t.title.clone()),
        None,
        t.server,
    )
    .await
}

/// `[{ type, name, bytes }]` from term.js as (extension, bytes); others
/// (not an image this pastes) are left out.
fn images_from_js(list: &js_sys::Array) -> Vec<(&'static str, Vec<u8>)> {
    let get = |o: &JsValue, k: &str| js_sys::Reflect::get(o, &JsValue::from_str(k)).ok();
    list.iter()
        .filter_map(|o| {
            let mime = get(&o, "type")?.as_string().unwrap_or_default();
            let name = get(&o, "name")?.as_string();
            let ext = opnterm_web_core::core::paste::extension(&mime, name.as_deref())?;
            let bytes = js_sys::Uint8Array::new(&get(&o, "bytes")?).to_vec();
            Some((ext, bytes))
        })
        .collect()
}

/// Pastes images into terminal tab `id` (#94): copies them to the host
/// over SFTP (on its own connection, or through the server when the host
/// runs there) and types their paths at the cursor.
fn paste_images(ctx: Ctx, terms: Terms, look: Look, id: u32, images: Vec<(&'static str, Vec<u8>)>) {
    use opnterm_web_core::core::paste::{pasted_note, typed};
    let say = move |text: &str| terms.with_term(id, |t| t.notice(text));
    let prefs = look.term.get_untracked();
    if images.is_empty() {
        return;
    }
    if !prefs.paste_images {
        return say("Pasting images is off (Settings, Terminal).");
    }
    let Some(tab) = terms.tabs.get_untracked().into_iter().find(|t| t.id == id) else {
        return;
    };
    if !terms.has_session(id) {
        return say("Connect first: the image is copied to the host.");
    }
    let planned = ctx.with_workspace(tab.workspace, |w| plan_for(ctx, w, tab.host, &[]));
    let p = match planned {
        Some(Ok(p)) => p,
        Some(Err(e)) => return say(&e.to_string()),
        None => return say("The vault is busy. Try again in a moment."),
    };
    if p.protocol != opnterm_web_core::proto::RelayProtocol::Ssh {
        return say("Pasting images needs SSH: the image is copied to the host over SFTP.");
    }
    let Some(shared) = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared())) else {
        return say("The vault is busy. Try again in a moment.");
    };
    let net = Net {
        client: Rc::new(crate::app::client()),
        shared,
    };
    let ask = page_ask(ctx, terms, tab.workspace, id);
    let n = images.len();
    say(if n == 1 {
        "Copying the image to the host\u{2026}"
    } else {
        "Copying the images to the host\u{2026}"
    });
    leptos::task::spawn_local(async move {
        let opened = if p.on_server {
            match server::open_sftp(&net, &p, ask.clone(), None).await {
                Ok(Ok(c)) => Ok(c),
                Ok(Err(Some(why))) if p.server_only => Err(why),
                Ok(Err(_)) => session::open_sftp(&net, &p, ask).await,
                Err(e) => Err(e),
            }
        } else {
            session::open_sftp(&net, &p, ask).await
        };
        let c = match opened {
            Ok(c) => c,
            Err(e) => return say(&format!("The image wasn't pasted: {e}")),
        };
        let list: Vec<(&str, &[u8])> = images.iter().map(|(e, b)| (*e, b.as_slice())).collect();
        let now = u64::try_from(browser::unix_ms() / 1000).unwrap_or(0);
        let r = c.remote.paste_images(&prefs.paste_folder, &list, now).await;
        c.close().await;
        match r {
            Ok(paths) => {
                terms.send_to(id, typed(&paths).as_bytes());
                say(&pasted_note(&paths));
            }
            Err(e) => say(&format!("The image wasn't pasted: {e}")),
        }
    });
}

thread_local! {
    /// Counts connections; each tab's current one is in [`TURNS`].
    static TURN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static TURNS: RefCell<HashMap<u32, u32>> = RefCell::new(HashMap::new());
    /// Plans of tabs whose terminal is not on the page yet.
    static PENDING: std::cell::RefCell<HashMap<u32, ConnectPlan>> =
        std::cell::RefCell::new(HashMap::new());
    /// Approved requests (#110) of tabs not connected yet: used by their
    /// first connection only.
    static APPROVED: std::cell::RefCell<HashMap<u32, Vec<uuid::Uuid>>> =
        std::cell::RefCell::new(HashMap::new());
    /// A quick action to type once the tab connects (one picked on a host
    /// card whose terminal was not open): by tab.
    static QUICK_FIRST: std::cell::RefCell<HashMap<u32, Vec<u8>>> =
        std::cell::RefCell::new(HashMap::new());
    /// The quick action the next terminal opened for a host types.
    static QUICK_NEXT: std::cell::RefCell<Option<(HostId, Vec<u8>)>> =
        const { std::cell::RefCell::new(None) };
}

/// Connects tab `id` (again, for Reconnect) with `p`.
fn connect(ctx: Ctx, terms: Terms, id: u32, p: ConnectPlan) {
    let Some(shared) = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared())) else {
        // A sync has the account (after an edit, say): connect once it is
        // back, as other actions wait for it.
        leptos::task::spawn_local(async move {
            match ctx.take_when_free().await {
                Some(a) => {
                    ctx.put_back(a);
                    connect(ctx, terms, id, p);
                }
                None => {
                    terms.with_term(id, |t| t.warn("The vault is busy. Try again in a moment."));
                    terms.set_state(id, TabState::Closed("busy".into()));
                }
            }
        });
        return;
    };
    let workspace = terms
        .tabs
        .get_untracked()
        .iter()
        .find(|t| t.id == id)
        .map(|t| t.workspace);
    let Some(workspace) = workspace else { return };
    terms.note_plan(id, &p.terminal);
    terms.set_state(id, TabState::Connecting);
    let colours = palette().with_terminal(p.terminal_theme.as_deref());
    let lines = Lines::new(&p.device_profile, colours.highlight);
    terms.styling.update(|s| {
        s.insert(
            id,
            Styling {
                label: lines.label(),
                profile: lines.profile_id().map(str::to_string),
            },
        );
    });
    terms.live.with_value(|l| {
        if let Some(l) = l.get(&id) {
            *l.lines.borrow_mut() = Some(lines);
            *l.own_theme.borrow_mut() = p.terminal_theme.clone();
            l.term.set_theme(&term_theme(&colours));
            l.term.rehighlight();
        }
    });
    let via: Vec<String> = p.jumps.iter().map(|h| h.name.clone()).collect();
    let size = terms
        .live
        .with_value(|l| l.get(&id).map(|l| l.term.size()))
        .unwrap_or(TermSize {
            cols: 80,
            rows: 24,
            px_width: 0,
            px_height: 0,
        });
    terms.with_term(id, |t| {
        t.say(&connecting_line(
            &p.target.name,
            &p.target.address,
            p.target.port,
            &via,
        ));
        for n in &p.notes {
            t.say(n);
        }
    });
    let net = Net {
        client: Rc::new(crate::app::client()),
        shared,
    };
    let ask = page_ask(ctx, terms, workspace, id);
    // Connected again meanwhile: what the old session still says is not
    // for the new one.
    let turn = TURN.with(|t| {
        t.set(t.get() + 1);
        t.get()
    });
    TURNS.with(|m| m.borrow_mut().insert(id, turn));
    let events: Rc<dyn Fn(Event)> = Rc::new(move |e| match e {
        _ if TURNS.with(|m| m.borrow().get(&id) != Some(&turn)) => {}
        Event::Data(d) => {
            terms.with_term(id, |t| t.print(&d));
            terms.record_output(id, &d);
            terms.capture_feed(id, &d);
        }
        Event::Closed(why, reason) => {
            terms.capture_finish(id, None);
            // The modes a full-screen program left on are undone, so the
            // reason shows on the main screen (#62).
            terms.with_term(id, |t| {
                t.print(opnterm_web_core::core::reconnect::RESET_MODES);
                t.print(b"\r\n");
                t.say(&format!("{why} {}", browser::clock()));
            });
            terms.live.update_value(|l| {
                if let Some(l) = l.get_mut(&id) {
                    l.session = None;
                }
            });
            terms.stats.update(|m| {
                m.remove(&id);
            });
            terms.drop_sudo_offer(id, false);
            terms.set_state(id, TabState::Closed(why));
            terms.ended(ctx, id, &reason);
        }
    });
    let server = terms
        .tabs
        .get_untracked()
        .iter()
        .find(|t| t.id == id)
        .and_then(|t| t.server);
    let approved = APPROVED
        .with(|m| m.borrow_mut().remove(&id))
        .unwrap_or_default();
    leptos::task::spawn_local(async move {
        let approval = approved.first().copied();
        let r = open_somewhere(&net, &p, size, ask, events, terms, id, server, approval).await;
        if r.is_ok() {
            crate::approvals::ran(ctx, approved);
        }
        match r {
            Ok(s) => {
                let still_open = terms
                    .live
                    .try_update_value(|l| match l.get_mut(&id) {
                        Some(l) => {
                            l.session = Some(s.clone());
                            l.bar = Default::default();
                            // Resized while connecting (a text size, the
                            // font arriving, a hidden tab shown): the
                            // session started with the old size, and
                            // resizes before now had no session to go to.
                            let now = l.term.size();
                            if (now.cols, now.rows) != (size.cols, size.rows) {
                                s.resize(now);
                            }
                            true
                        }
                        None => false,
                    })
                    .unwrap_or(false);
                if still_open {
                    // Closed meanwhile by the host? Then `Closed` came first.
                    let closed = terms
                        .tabs
                        .get_untracked()
                        .iter()
                        .any(|t| t.id == id && matches!(t.state, TabState::Closed(_)));
                    if !closed {
                        terms.set_state(id, TabState::Open);
                        terms.connected(id);
                        // A quick action picked on a host card.
                        if let Some(bytes) = QUICK_FIRST.with(|m| m.borrow_mut().remove(&id)) {
                            terms.send_to(id, &bytes);
                        }
                    }
                } else {
                    // The tab was closed while connecting.
                    s.close();
                }
            }
            Err(e) => {
                terms.with_term(id, |t| t.warn(&e));
                terms.set_state(id, TabState::Closed(e.clone()));
                // A try of "Reconnect on its own" that failed: the next
                // one follows. A first connection that fails does not
                // retry (its cause needs the user).
                let trying = terms
                    .behaviour
                    .with_value(|b| b.get(&id).is_some_and(|t| t.retry.active()));
                if trying {
                    terms.ended(ctx, id, &CloseReason::Error(e));
                }
            }
        }
    });
}

/// A closed tab's session `sid` on the server: ends it, keeps it, or asks,
/// as set (`end`: chosen from the tab's menu). One that runs tmux keeps
/// running, with a note offering to end it.
fn closed_on_server(sid: uuid::Uuid, tmux: bool, name: String, end: Option<bool>) {
    let Some(ctx) = use_context::<Ctx>() else {
        return;
    };
    let look = use_context::<Look>();
    let end_it = move || {
        // Opening the host again must not offer the session as it ends.
        crate::ending::closing(sid, true);
        leptos::task::spawn_local(async move {
            let done = match crate::server_page::net_when_free(ctx).await {
                Some(net) => server::end(&net, sid).await,
                None => Err(crate::server_page::BUSY.to_string()),
            };
            if let Err(e) = done {
                crate::ending::closing(sid, false);
                crate::toast::show(format!("The session couldn’t be ended: {e}"), None);
            }
            crate::server_page::load_running(ctx);
        });
    };
    let what = match end {
        Some(true) => OnClose::End,
        Some(false) => OnClose::Keep,
        None => on_close(crate::look::close_server_tab(), tmux),
    };
    match what {
        OnClose::End => end_it(),
        OnClose::Keep => crate::server_page::load_running(ctx),
        OnClose::KeepTmux => {
            crate::server_page::load_running(ctx);
            crate::toast::show(kept_tmux_text(&name), Some(("End it", Rc::new(end_it))));
        }
        OnClose::Ask => {
            let (title, body) = ask_text(&name);
            let q = crate::modal::Ask::new(&title, &body, "End session", true).no("Keep running");
            leptos::task::spawn_local(async move {
                let (yes, remember) = crate::modal::ask_remembering(q).await;
                if yes {
                    end_it();
                } else {
                    crate::server_page::load_running(ctx);
                }
                if remember && let Some(look) = look {
                    look.set_term(|t| {
                        t.close_server_tab = if yes {
                            CloseServerTab::End
                        } else {
                            CloseServerTab::Keep
                        }
                    });
                }
            });
        }
    }
}

fn set_server(terms: Terms, id: u32, server: Option<uuid::Uuid>) {
    // Called after awaiting the server: the tabs may be gone by then.
    let _ = terms.tabs.try_update(|ts| {
        if let Some(t) = ts.iter_mut().find(|t| t.id == id) {
            t.server = server;
        }
    });
}

/// Opens tab `id`: attaches to its session on the server if it has one
/// that still runs, starts one there for a host that connects from it,
/// or connects from the tab (also when the server can't run it, saying
/// why). Nothing is printed into a terminal attached to the server: what
/// it shows is the server's screen.
#[allow(clippy::too_many_arguments)]
async fn open_somewhere(
    net: &Net,
    p: &ConnectPlan,
    size: TermSize,
    ask: Rc<dyn session::Ask>,
    events: Rc<dyn Fn(Event)>,
    terms: Terms,
    id: u32,
    server: Option<uuid::Uuid>,
    approval: Option<uuid::Uuid>,
) -> Result<session::Session, String> {
    // Its session has ended: a new one, without asking for the old.
    let gone = match server {
        Some(sid) if p.on_server => server::running(net)
            .await
            .is_ok_and(|l| l.sessions.iter().all(|r| r.id != sid)),
        _ => false,
    };
    if gone {
        set_server(terms, id, None);
    }
    if let Some(sid) = server.filter(|_| !gone) {
        match server::attach(net, sid, size, events.clone()).await {
            Ok((s, _)) => return Ok(s),
            Err(e) => {
                set_server(terms, id, None);
                if !p.on_server {
                    return Err(format!(
                        "The session on the server can\u{2019}t be attached to: {e}"
                    ));
                }
                terms.with_term(id, |t| {
                    t.say(&format!(
                        "The session on the server can\u{2019}t be attached to ({e}). Starting \
                         a new one."
                    ))
                });
            }
        }
    }
    // A new tab for a host with a terminal on the server nobody is
    // attached to: offer that one first (#116).
    if server.is_none()
        && p.on_server
        && p.tmux_session.is_none()
        && let Ok(mut list) = server::running(net).await
        && {
            // Nor one that another tab of this page is just attaching to.
            let ours = |sid| {
                terms
                    .tabs
                    .with_untracked(|t| t.iter().any(|t| t.server == Some(sid)))
            };
            list.sessions
                .retain(|r| !crate::ending::is_ending(r.id) && !ours(r.id));
            true
        }
        && let Some(r) = detached_for(&list, p.host.0)
    {
        let since = opnterm_web_core::browser::local_time(r.started * 1000);
        let (title, body) = reattach_text(&p.target.name, &since);
        let q = crate::modal::Ask::new(&title, &body, REATTACH, false).no(START_NEW);
        if crate::modal::ask(q).await {
            set_server(terms, id, Some(r.id));
            match server::attach(net, r.id, size, events.clone()).await {
                Ok((s, _)) => return Ok(s),
                Err(e) => {
                    set_server(terms, id, None);
                    terms.with_term(id, |t| {
                        t.say(&format!(
                            "The session on the server can\u{2019}t be attached to ({e}). \
                             Starting a new one."
                        ))
                    });
                }
            }
        }
    }
    if p.on_server {
        match server::start(net, p, Kind::Terminal, Some(size), &ask, approval).await? {
            StartOutcome::Running(r) => {
                set_server(terms, id, Some(r.id));
                return server::attach(net, r.id, size, events)
                    .await
                    .map(|(s, _)| s);
            }
            StartOutcome::Unavailable(why) if p.server_only => return Err(why),
            StartOutcome::Unavailable(why) => {
                terms.with_term(id, |t| t.say(&fallback_note(&why)));
            }
            StartOutcome::Off => {}
            // The tab stops and lists the sessions to end one (#116).
            StartOutcome::AtLimit(why) => {
                let list = server::running(net).await.ok();
                let title = list.as_ref().map_or_else(|| why.clone(), limit_title);
                let body = if list.is_some() {
                    limit_body(&p.target.name)
                } else {
                    LIMIT_NO_LIST.to_string()
                };
                terms.limits.update(|l| {
                    l.insert(
                        id,
                        Limit {
                            title,
                            body,
                            sessions: list.map(|l| l.sessions),
                            busy: false,
                        },
                    );
                });
                return Err(why);
            }
        }
    }
    session::open(net, p, size, ask, events).await
}

/// Opens a tab attached to `session`, running on the server for `host`.
pub fn attach_running(
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    session: uuid::Uuid,
) {
    let planned = ctx.with_workspace(workspace, |w| plan_for(ctx, w, host, &[]));
    let p = match planned {
        Some(Ok(p)) => p,
        Some(Err(e)) => {
            ctx.plan_error(workspace, &e);
            return;
        }
        None => {
            ctx.error
                .set(Some("The vault is busy. Try again in a moment.".into()));
            return;
        }
    };
    // Already open here: show that tab.
    let open = terms
        .tabs
        .get_untracked()
        .iter()
        .find(|t| t.server == Some(session) && !matches!(t.state, TabState::Closed(_)))
        .map(|t| t.id);
    if let Some(id) = open {
        terms.show(Some(id));
        return;
    }
    ctx.error.set(None);
    let tab = Tab {
        id: 0,
        title: p.target.name.clone(),
        workspace,
        host,
        state: TabState::Connecting,
        tmux: None,
        files: false,
        tmux_list: None,
        services: false,
        docker: false,
        editor: None,
        unsaved: false,
        run: None,
        server: Some(session),
        parent: None,
    };
    terms.add_tab(tab, Place::Here, |id| {
        PENDING.with(|m| m.borrow_mut().insert(id, p));
    });
}

/// Reconnects a closed tab, with the vault as it is now.
/// Reconnect from a tab's menu, connected or not.
pub(crate) fn connect_again(ctx: Ctx, terms: Terms, id: u32) {
    TURNS.with(|m| m.borrow_mut().remove(&id));
    let old = terms
        .live
        .try_update_value(|l| l.get_mut(&id).and_then(|l| l.session.take()))
        .flatten();
    terms.set_state(id, TabState::Closed(String::new()));
    if let Some(s) = old {
        terms.capture_finish(id, None);
        s.close();
    }
    reconnect(ctx, terms, id);
    terms.show(Some(id));
}

/// Opens the terminal closed last again, with its name and color.
pub(crate) fn reopen_closed(ctx: Ctx, terms: Terms) {
    let Some(t) = terms.closed.try_update(Vec::pop).flatten() else {
        return;
    };
    leptos::task::spawn_local(async move {
        if let Some(id) = open_again(ctx, terms, &t).await {
            terms.dress(id, &t);
        }
    });
}

fn reconnect(ctx: Ctx, terms: Terms, id: u32) {
    // Asked for by the user: the automatic tries start over.
    terms.stop_retry(id);
    terms.behaviour.update_value(|b| {
        if let Some(t) = b.get_mut(&id) {
            t.retry = AutoReconnect::default();
            t.keep.enter();
        }
    });
    reconnect_as(ctx, terms, id, false);
}

/// The limit banner's End: ends `ids` on the server, then connects the
/// tab again (which shows the banner again if still at the limit).
fn end_then_reconnect(ctx: Ctx, terms: Terms, id: u32, ids: Vec<uuid::Uuid>) {
    terms.limits.update(|l| {
        if let Some(l) = l.get_mut(&id) {
            l.busy = true;
        }
    });
    leptos::task::spawn_local(async move {
        let Some(net) = crate::server_page::net_when_free(ctx).await else {
            crate::toast::show(crate::server_page::BUSY.to_string(), None);
            return reconnect(ctx, terms, id);
        };
        for sid in ids {
            if let Err(e) =
                opnterm_web_core::sync::end_server_session(&net.client, &net.shared, sid).await
            {
                crate::toast::show(e.user_message(), None);
            }
        }
        reconnect(ctx, terms, id);
    });
}

/// Connects tab `id` again; `direct`: from this browser, not the server
/// ("Connect from this device" at the session limit).
fn reconnect_as(ctx: Ctx, terms: Terms, id: u32, direct: bool) {
    terms.limits.update(|l| {
        l.remove(&id);
    });
    let Some(tab) = terms.tabs.get_untracked().into_iter().find(|t| t.id == id) else {
        return;
    };
    let mine: Vec<String> = tab.tmux.iter().cloned().collect();
    let others: Vec<String> = terms
        .tabs
        .get_untracked()
        .iter()
        .filter(|t| t.id != id && t.host == tab.host)
        .filter_map(|t| t.tmux.clone())
        .collect();
    let refs: Vec<&str> = others.iter().map(String::as_str).collect();
    let planned = ctx.with_workspace(tab.workspace, |w| plan_for(ctx, w, tab.host, &refs));
    match planned {
        Some(Ok(mut p)) => {
            if direct {
                p.on_server = false;
            }
            // Back to the same tmux session, or the same command.
            if p.tmux_session.is_some() && !mine.is_empty() {
                p.tmux_session = mine.into_iter().next();
            }
            if tab.run.is_some() {
                p.tmux_session = None;
                p.run = tab.run.clone();
            }
            // Where the new session begins, in the scrollback (#62).
            terms.with_term(id, |t| {
                let line = opnterm_web_core::core::reconnect::rule(
                    &format!("Reconnected {}", browser::clock()),
                    t.cols(),
                );
                t.print(&opnterm_web_core::core::reconnect::reconnect_bytes(Some(
                    &line,
                )));
            });
            connect(ctx, terms, id, p);
        }
        Some(Err(e)) => {
            terms.with_term(id, |t| t.warn(&e.to_string()));
            terms.failed_try(ctx, id);
        }
        None => {
            terms.with_term(id, |t| t.warn("The vault is busy. Try again in a moment."));
            terms.failed_try(ctx, id);
        }
    }
}

/// Places a box at `r` (percent of the area); panes side by side are
/// parted by a 1 px line, as in the apps.
/// The tabs whose terminal is live (connected or connecting).
fn live_terminals(b: &Workbench) -> HashSet<TabId> {
    b.tabs()
        .filter(|t| t.is_live_terminal())
        .map(|t| t.id)
        .collect()
}

/// Keeps the shared keyboard honest: off on a phone (one pane), and off
/// once fewer than two of its panes hold a live terminal.
pub(crate) fn watch_sharing(terms: Terms) {
    Effect::new(move |_| {
        let phone = terms.phone.get();
        let stale = terms
            .bench
            .with(|b| b.shared_on() && (phone || b.sharing_is_over()));
        if stale {
            terms.bench.update(|b| b.set_shared(false, &|_| false));
        }
    });
}

/// Turns the shared keyboard on (every pane showing a live terminal) or
/// off.
fn toggle_shared(terms: Terms) {
    terms.bench.update(|b| {
        if b.shared_on() {
            b.set_shared(false, &|_| false);
        } else {
            let live = live_terminals(b);
            b.set_shared(true, &|t| live.contains(&t));
        }
    });
}

/// The tab row's Shared keyboard button: shown when two or more panes show
/// a terminal, and while it is on (to turn it off).
#[component]
pub fn SharedButton() -> impl IntoView {
    let terms = expect_context::<Terms>();
    // Not over a page: there are no panes to act on (#151).
    let shown = move || {
        !terms.phone.get()
            && terms.active.get().is_some()
            && terms.bench.with(|b| {
                b.shared_on() || {
                    let live = live_terminals(b);
                    b.shared_available(&|t| live.contains(&t))
                }
            })
    };
    let on = move || terms.bench.with(Workbench::shared_on);
    let label = move || {
        let n = terms.bench.with(Workbench::shared_live_count);
        if on() {
            format!("Shared keyboard \u{b7} {n}")
        } else {
            "Shared keyboard".to_string()
        }
    };
    view! {
        <Show when=shown>
            <button
                type="button"
                class="row-btn shared-toggle"
                class:on=on
                aria-pressed=move || on().to_string()
                title=move || {
                    if on() {
                        "Typing goes to every pane in the group: click to turn off"
                    } else {
                        "Type into every terminal pane at once"
                    }
                }
                on:click=move |_| toggle_shared(terms)
            >
                <span class="mask-ico i-keyboard" aria-hidden="true"></span>
                {label}
            </button>
        </Show>
    }
}

/// The Split control, as the app's: right and down. Each asks what goes in
/// the new pane.
#[component]
pub fn SplitButton() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let shown = move || {
        !terms.phone.get() && terms.active.get().is_some() && terms.bench.with(Workbench::can_split)
    };
    let button =
        move |dir: SplitDir, icon: &'static str, tip: &'static str, label: &'static str| {
            view! {
                <button
                    type="button"
                    class="layout-btn"
                    title=tip
                    aria-label=label
                    on:click=move |_| crate::palette::open_split(ctx, dir)
                >
                    <span class=icon aria-hidden="true"></span>
                </button>
            }
        };
    view! {
        <Show when=shown>
            <div class="layout-picker split-picker" role="group" aria-label="Split">
                <span class="split-label">"Split"</span>
                {button(
                    SplitDir::Horizontal,
                    "mask-ico i-side-by-side",
                    "Split right: pick what goes in the new pane",
                    "Split right",
                )}
                {button(
                    SplitDir::Vertical,
                    "mask-ico i-stacked",
                    "Split down: pick what goes in the new pane",
                    "Split down",
                )}
            </div>
        </Show>
    }
}

/// The layout picker: Side by side, Stacked, Grid and One big with the
/// rest stacked; only with two or more panes.
#[component]
pub fn LayoutPicker() -> impl IntoView {
    let terms = expect_context::<Terms>();
    let panes = move || terms.bench.with(Workbench::pane_count);
    let shown = move || !terms.phone.get() && terms.active.get().is_some() && panes() > 1;
    let current = move || terms.bench.with(Workbench::current_preset);
    view! {
        <Show when=shown>
            <div class="layout-picker" role="group" aria-label="Layout">
                {LayoutPreset::ALL
                    .into_iter()
                    .map(|p| {
                        let icon = match p {
                            LayoutPreset::SideBySide => "mask-ico i-side-by-side",
                            LayoutPreset::Stacked => "mask-ico i-stacked",
                            LayoutPreset::Grid => "mask-ico i-grid",
                            LayoutPreset::OneBigRest => "mask-ico i-one-big",
                        };
                        view! {
                            <button
                                type="button"
                                class="layout-btn"
                                class:current=move || current() == Some(p)
                                aria-pressed=move || (current() == Some(p)).to_string()
                                class:off=move || !p.fits(panes())
                                aria-disabled=move || (!p.fits(panes())).to_string()
                                title=move || if p.fits(panes()) { p.label() } else { GRID_NEEDS }
                                aria-label=p.label()
                                on:click=move |_| {
                                    if !p.fits(untrack(panes)) {
                                        return;
                                    }
                                    terms.bench.update(|b| b.apply_preset(p));
                                    terms.show_sessions();
                                }
                            >
                                <span class=icon aria-hidden="true"></span>
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
        </Show>
    }
}

/// The reminder over the panes while the shared keyboard is on; in a pane
/// that is left out it says so, with Share this pane.
#[component]
pub fn SharedStrip() -> impl IntoView {
    let terms = expect_context::<Terms>();
    let on = move || !terms.phone.get() && terms.bench.with(Workbench::shared_on);
    let note = move || terms.bench.with(Workbench::shared_note);
    view! {
        <Show when=on>
            <div class="shared-strip" role="status">
                <span class="mask-ico i-keyboard" aria-hidden="true"></span>
                <span>{move || note().map(SharedNote::text)}</span>
                <span class="spacer"></span>
                <Show when=move || note() == Some(SharedNote::NotThisPane)>
                    <button
                        type="button"
                        class="link include"
                        on:click=move |_| {
                            terms.bench.update(|b| {
                                let pane = b.focused();
                                b.toggle_shared_pane(pane);
                            })
                        }
                    >
                        "Share this pane"
                    </button>
                </Show>
                <button
                    type="button"
                    class="link"
                    on:click=move |_| terms.bench.update(|b| b.set_shared(false, &|_| false))
                >
                    "Turn off"
                </button>
            </div>
        </Show>
    }
}

/// A pane's card frame (several panes): its border and its header, with
/// the shared keyboard badge and the pane's tabs. The shown tab's view sits inside it ([`panes::body_box`]).
fn pane_card(ctx: Ctx, pane: PaneId) -> impl IntoView {
    let terms = ctx.terms;
    let place = move || {
        terms.bench.with(|b| {
            panes::rects(b.layout())
                .into_iter()
                .find(|(p, _)| *p == pane)
                .map_or(Rect::FULL, |(_, r)| r)
        })
    };
    let boxed = move || panes::card_box(place());
    let shown = move || {
        terms
            .bench
            .with(|b| b.pane(pane).and_then(|(_, a)| a))
            .map(|t| t.0 as u32)
    };
    let focused = move || terms.bench.with(|b| b.focused() == pane);
    let in_group = move || terms.bench.with(|b| b.shared_panes().contains(&pane));
    // The badge: sharing is on, more than two panes show a terminal, and
    // this one shows a live one.
    let badge = move || {
        terms.bench.with(|b| {
            let live = live_terminals(b);
            b.shared_on()
                && b.terminal_panes_shown(&|t| live.contains(&t)).len() > 2
                && b.pane(pane)
                    .and_then(|(_, a)| a)
                    .is_some_and(|t| live.contains(&t))
        })
    };
    view! {
        <div
            class="pane-card"
            class:focused=focused
            class:shared=in_group
            style:left=move || boxed()[0].clone()
            style:top=move || boxed()[1].clone()
            style:width=move || boxed()[2].clone()
            style:height=move || boxed()[3].clone()
        >
            <div
                class="pane-head"
                on:mousedown=move |_| {
                    if let Some(id) = shown() {
                        terms.show(Some(id));
                    }
                }
            >
                <Show when=badge>
                    <button
                        type="button"
                        class="pane-kbd"
                        class:on=in_group
                        title=move || {
                            if in_group() {
                                "Receiving shared keyboard (click to leave out)"
                            } else {
                                "Left out of shared keyboard (click to include)"
                            }
                        }
                        aria-pressed=move || in_group().to_string()
                        on:click=move |_| terms.bench.update(|b| b.toggle_shared_pane(pane))
                    >
                        <span class="mask-ico i-keyboard" aria-hidden="true"></span>
                    </button>
                </Show>
                {crate::frame::pane_tabs(ctx, pane)}
            </div>
        </div>
    }
}

/// The sessions: every tab's view placed in its pane (all stay mounted,
/// so sessions and scrollback survive; only the tab a pane shows is
/// visible). With several panes each is a card with its tabs in a header;
/// one pane's are in the tab row.
#[component]
pub fn Bench() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let cards = move || terms.bench.with(|b| panes::cards(b, terms.phone.get()));
    let card_panes = move || {
        if !cards() {
            return Vec::new();
        }
        terms.bench.with(|b| {
            panes::rects(b.layout())
                .into_iter()
                .map(|(p, _)| p.0)
                .collect::<Vec<_>>()
        })
    };
    // A new skin: every terminal's colours.
    let look = expect_context::<Look>();
    Effect::new(move |first: Option<()>| {
        look.changed.track();
        if first.is_some() {
            terms.restyle();
        }
    });
    view! {
        <div class="bench" class:multi=cards>
            <div class="bench-area">
            <For each=card_panes key=|p| *p children=move |p| pane_card(ctx, PaneId(p)) />
            <For
                each=move || terms.tabs.get()
                key=|t| t.id
                children=move |t| {
                    let id = t.id;
                    let style = move || panes::body_box(terms.rect(id), cards());
                    let focused = move || {
                        terms.bench.with(|b| b.pane_of(tab_id(id)) == Some(b.focused()))
                    };
                    view! {
                        <div
                            class="tabview"
                            class:hidden=move || !terms.on_screen(id)
                            class:focused=focused
                            style:left=move || style()[0].clone()
                            style:top=move || style()[1].clone()
                            style:width=move || style()[2].clone()
                            style:height=move || style()[3].clone()
                            on:mousedown=move |_| {
                                if terms.active.get_untracked() != Some(id) {
                                    terms.show(Some(id));
                                }
                            }
                        >
                            {if t.files {
                                view! { <FilesView id=id workspace=t.workspace host=t.host /> }.into_any()
                            } else if let Some(path) = t.editor {
                                view! { <crate::file_editor::EditorView id=id workspace=t.workspace host=t.host path=path /> }.into_any()
                            } else if let Some(mode) = t.tmux_list {
                                view! { <crate::tmux::TmuxView id=id workspace=t.workspace host=t.host mode=mode /> }.into_any()
                            } else if t.services {
                                view! { <crate::services::ServicesView id=id workspace=t.workspace host=t.host /> }.into_any()
                            } else if t.docker {
                                view! { <crate::docker::DockerView id=id workspace=t.workspace host=t.host /> }.into_any()
                            } else {
                                view! { <TerminalView id=id /> }.into_any()
                            }}
                        </div>
                    }
                }
            />
            <crate::frame::PaneDrops />
            </div>
        </div>
    }
}

#[component]
fn TerminalView(id: u32) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let look = expect_context::<Look>();
    let el: NodeRef<leptos::html::Div> = NodeRef::new();
    // Ctrl and Alt from the extra-keys row, for what is typed next.
    let mods = RwSignal::new(Mods::default());
    el.on_load(move |div| {
        let on_data = OnData::new(move |d: js_sys::Uint8Array| {
            let s = terms
                .live
                .with_value(|l| l.get(&id).and_then(|l| l.session.clone()));
            if terms.offers_sudo(id) {
                // The offer: Enter fills, Esc lets you type, any other key is
                // typing the password by hand.
                match d.to_vec().as_slice() {
                    b"\r" => {
                        terms.fill_sudo(id);
                        return terms.answer_shared_sudo(id, true);
                    }
                    b"\x1b" => {
                        terms.drop_sudo_offer(id, true);
                        return terms.answer_shared_sudo(id, false);
                    }
                    _ => {
                        terms.drop_sudo_offer(id, true);
                        terms.answer_shared_sudo(id, false);
                    }
                }
            }
            if let Some(s) = s {
                let m = mods.get_untracked();
                let bytes = keys::with_mods(&d.to_vec(), m);
                terms.record_input(id, &bytes);
                s.send(bytes.clone());
                if m.any() {
                    mods.set(m.used());
                }
                terms.type_shared(id, &bytes);
            } else if terms.enter_reconnects(id, &d.to_vec()) {
                // "Keep the tab (Enter reconnects)".
                reconnect(ctx, terms, id);
            }
        });
        let on_resize = OnResize::new(move |cols: u16, rows: u16| {
            terms.sizes.update(|s| {
                s.insert(id, (cols, rows));
            });
            let s = terms
                .live
                .with_value(|l| l.get(&id).and_then(|l| l.session.clone()));
            if let Some(s) = s {
                s.resize(TermSize {
                    cols,
                    rows,
                    px_width: 0,
                    px_height: 0,
                });
            }
        });
        let lines: Rc<RefCell<Option<Lines>>> = Rc::new(RefCell::new(None));
        let mine = lines.clone();
        let on_style = OnStyle::new(move |row: f64, text: String| {
            let mut guard = mine.borrow_mut();
            let Some(l) = guard.as_mut() else {
                return js_sys::Float64Array::new_with_length(0);
            };
            let (spans, detected) = l.line(row as u64, &text);
            if detected {
                let styling = Styling {
                    label: l.label(),
                    profile: l.profile_id().map(str::to_string),
                };
                terms.styling.update(|s| {
                    s.insert(id, styling);
                });
                // Not while xterm.js is in the middle of a pass.
                set_timeout(
                    move || terms.with_term(id, |t| t.rehighlight()),
                    std::time::Duration::from_millis(0),
                );
            }
            let flat: Vec<f64> = spans.iter().flatten().map(|v| *v as f64).collect();
            js_sys::Float64Array::from(flat.as_slice())
        });
        let term = term_open(
            &div,
            on_data.as_ref().unchecked_ref(),
            on_resize.as_ref().unchecked_ref(),
            &term_theme(&palette()),
        );
        term.set_highlighter(on_style.as_ref().unchecked_ref());
        let on_images = OnImages::new(move |list: js_sys::Array| {
            paste_images(ctx, terms, look, id, images_from_js(&list));
        });
        term.set_image_handler(on_images.as_ref());
        let on_written = OnWritten::new(move || {
            terms.check_startup(id);
            terms.check_sudo(id);
        });
        term.set_written_handler(on_written.as_ref());
        term.focus();
        terms.live.update_value(|l| {
            l.insert(
                id,
                Live {
                    term,
                    session: None,
                    bar: Default::default(),
                    lines,
                    own_theme: Rc::default(),
                    _callbacks: (on_data, on_resize, on_style, on_images, on_written),
                },
            );
        });
        if let Some(p) = PENDING.with(|m| m.borrow_mut().remove(&id)) {
            connect(ctx, terms, id, p);
        }
    });
    let state = move || {
        terms
            .tabs
            .get()
            .into_iter()
            .find(|t| t.id == id)
            .map(|t| t.state)
    };
    view! {
        <div class="term-wrap">
            <Show when=move || {
                matches!(state(), Some(TabState::Closed(_)))
                    && terms.limits.with(|l| l.contains_key(&id))
            }>
                <LimitBar id=id />
            </Show>
            <Show when=move || {
                matches!(state(), Some(TabState::Closed(_)))
                    && !terms.limits.with(|l| l.contains_key(&id))
            }>
                <div class="term-bar" role="status">
                    <span class="muted small">
                        {move || match terms.retrying.with(|r| r.get(&id).copied()) {
                            Some(n) => format!("Reconnecting by itself (try {n})"),
                            None => "Disconnected.".to_string(),
                        }}
                    </span>
                    <button on:click=move |_| reconnect(ctx, terms, id)>"Reconnect"</button>
                    <button class="secondary" on:click=move |_| terms.close(id)>"Close"</button>
                </div>
            </Show>
            <Show when=move || {
                state() == Some(TabState::Open)
                    && terms.quick.with(|q| q.get(&id).is_some_and(|q| !q.is_empty()))
            }>
                <div class="term-quick" role="toolbar" aria-label="Quick actions">
                    {move || {
                        terms
                            .quick
                            .with(|q| q.get(&id).cloned().unwrap_or_default())
                            .into_iter()
                            .map(|a| {
                                let command = a.command.clone();
                                view! {
                                    <button
                                        type="button"
                                        class="quick-chip"
                                        title=a.command.clone()
                                        on:click=move |_| {
                                            terms.send_to(id, &quick_action_bytes(&command));
                                            terms.with_term(id, |t| t.focus());
                                        }
                                    >
                                        {a.label}
                                    </button>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </Show>
            <Show when=move || terms.sudo_offer.with(|o| o.contains(&id))>
                <button
                    type="button"
                    class="term-sudo-offer"
                    on:click=move |_| terms.fill_sudo(id)
                >
                    <b>"Enter"</b>
                    " fills the sudo password"
                    <span class="muted">" \u{00b7} Esc to type it"</span>
                </button>
            </Show>
            <div class="term" node_ref=el></div>
            <Show when=move || terms.phone.get()>
                <ExtraKeys id=id mods=mods />
            </Show>
        </div>
    }
}

/// The session-limit banner (#116): the account's sessions on the server
/// with End, End all detached, Connect from this device and Close.
#[component]
fn LimitBar(id: u32) -> impl IntoView {
    let terms = expect_context::<Terms>();
    let ctx = expect_context::<Ctx>();
    let limit = move || terms.limits.with(|l| l.get(&id).cloned());
    let name = move |r: &opnterm_web_core::proto::server_sessions::Running| {
        let h = HostId(r.host);
        ctx.with_vault(|v| {
            v.workspaces
                .iter()
                .find_map(|w| w.host(h).map(|h| h.name.clone()))
        })
        .flatten()
        .unwrap_or_else(|| r.address.clone())
    };
    view! {
        <div class="term-limit" role="status">
            {move || {
                let Some(l) = limit() else { return ().into_any() };
                let busy = l.busy;
                let sessions = l.sessions.clone().unwrap_or_default();
                let detached: Vec<uuid::Uuid> = sessions
                    .iter()
                    .filter(|r| r.viewers == 0)
                    .map(|r| r.id)
                    .collect();
                let n = detached.len();
                let mut rows: Vec<_> = sessions.iter().map(|r| (name(r), r.clone())).collect();
                rows.sort_by(|(a, x), (b, y)| (x.viewers != 0, a).cmp(&(y.viewers != 0, b)));
                let rows = rows
                    .into_iter()
                    .map(|(host, r)| {
                        let sid = r.id;
                        let cls = if r.viewers == 0 { "muted" } else { "ok" };
                        let started = format!(
                            "Started {}",
                            opnterm_web_core::browser::local_time(r.started * 1000),
                        );
                        view! {
                            <li>
                                <span class="limit-host">{host}</span>
                                <span class=cls>{viewers_text(r.viewers)}</span>
                                <span class="muted">{started}</span>
                                <button
                                    class="secondary"
                                    disabled=busy
                                    on:click=move |_| end_then_reconnect(ctx, terms, id, vec![sid])
                                >
                                    "End"
                                </button>
                            </li>
                        }
                    })
                    .collect_view();
                let end_all = (n > 0)
                    .then(|| {
                        view! {
                            <button
                                disabled=busy
                                on:click=move |_| end_then_reconnect(ctx, terms, id, detached.clone())
                            >
                                {end_all_detached_label(n)}
                            </button>
                        }
                    });
                view! {
                    <strong>{l.title.clone()}</strong>
                    <p class="muted small">{l.body.clone()}</p>
                    <ul class="limit-rows">{rows}</ul>
                    <div class="limit-actions">
                        {end_all}
                        <span class="grow"></span>
                        <button
                            class="secondary"
                            disabled=busy
                            on:click=move |_| reconnect_as(ctx, terms, id, true)
                        >
                            {CONNECT_HERE}
                        </button>
                        <button class="secondary" on:click=move |_| terms.close(id)>
                            "Close"
                        </button>
                    </div>
                }
                    .into_any()
            }}
        </div>
    }
}

/// Keys a phone's keyboard does not have (`keys::ROW`). Pressing one does
/// not take the keyboard away from the terminal.
#[component]
fn ExtraKeys(id: u32, mods: RwSignal<Mods>) -> impl IntoView {
    let terms = expect_context::<Terms>();
    let press = move |b: Button| {
        let m = mods.get_untracked();
        match b {
            Button::Ctrl => mods.set(m.tap_ctrl()),
            Button::Alt => mods.set(m.tap_alt()),
            Button::Key(k) => {
                let mut app = false;
                terms.with_term(id, |t| app = t.app_cursor());
                terms.send_to(id, &keys::key_bytes(k, app, m));
                mods.set(m.used());
            }
            Button::Text(t) => {
                terms.send_to(id, &keys::with_mods(t.as_bytes(), m));
                mods.set(m.used());
            }
        }
    };
    view! {
        <div class="extra-keys" role="toolbar" aria-label="Extra keys">
            {keys::ROW
                .iter()
                .map(|(label, b)| {
                    let b = *b;
                    let on = move || {
                        let m = mods.get();
                        match b {
                            Button::Ctrl => m.ctrl,
                            Button::Alt => m.alt,
                            _ => false,
                        }
                    };
                    let held = move || on() && mods.get().locked;
                    view! {
                        <button
                            type="button"
                            class="key"
                            class:on=on
                            class:held=held
                            aria-pressed=move || matches!(b, Button::Ctrl | Button::Alt).then(|| on().to_string())
                            on:pointerdown=|ev: web_sys::PointerEvent| ev.prevent_default()
                            on:mousedown=|ev: web_sys::MouseEvent| ev.prevent_default()
                            on:click=move |_| press(b)
                        >
                            {*label}
                        </button>
                    }
                })
                .collect_view()}
        </div>
    }
}

/// The first open question, as a dialog.
#[component]
pub fn Questions() -> impl IntoView {
    let terms = expect_context::<Terms>();
    move || {
        let (id, q) = terms.questions.get().into_iter().next()?;
        Some(view! { <Dialog id=id q=q /> })
    }
}

#[component]
fn Dialog(id: u32, q: Question) -> impl IntoView {
    let terms = expect_context::<Terms>();
    let say_yes = move |yes: bool| {
        terms.answer(id, |r| {
            if let Reply::Yes(tx) = r {
                let _ = tx.send(yes);
            }
        })
    };
    let cancel = move || {
        terms.answer(id, |r| match r {
            Reply::Yes(tx) => {
                let _ = tx.send(false);
            }
            Reply::Login(tx) => {
                let _ = tx.send(None);
            }
            Reply::Answers(tx) => {
                let _ = tx.send(None);
            }
        })
    };
    let lines = |lines: Vec<String>| {
        lines
            .into_iter()
            .enumerate()
            .map(|(i, l)| {
                // The key itself (second line of the host key text) in monospace.
                view! { <p class:mono=i == 1>{l}</p> }
            })
            .collect_view()
    };
    let body = match q {
        Question::HostKey {
            hop,
            host,
            port,
            algorithm,
            fingerprint,
            other_key_types,
        } => {
            let warn = !other_key_types.is_empty();
            let (title, text) = host_key_text(
                &hop,
                &host,
                port,
                &algorithm,
                &fingerprint,
                &other_key_types,
            );
            view! {
                <h2 class:warn=warn>{title}</h2>
                {lines(text)}
                <div class="actions">
                    <button on:click=move |_| say_yes(true)>"Trust and connect"</button>
                    <button class="secondary" on:click=move |_| say_yes(false)>"Cancel"</button>
                </div>
            }
            .into_any()
        }
        Question::HostKeyChanged { hop, changed } => {
            // Replacing takes a second, deliberate click (as in the apps).
            let confirming = RwSignal::new(false);
            let (title, text) = host_key_changed_text(
                &hop,
                &changed.host,
                changed.port,
                &changed.algorithm,
                &changed.expected,
                &changed.got,
            );
            view! {
                <h2 class="warn">{title}</h2>
                {text
                    .into_iter()
                    .map(|(l, mono)| view! { <p class:mono=mono>{l}</p> })
                    .collect_view()}
                <Show when=move || confirming.get()>
                    <p><strong>
                        "Replace the saved key only if you know why it changed. OpnTerm will \
                         trust the new key from now on, on all your devices, and connect."
                    </strong></p>
                </Show>
                <div class="actions">
                    <button on:click=move |_| say_yes(false)>"Keep saved key"</button>
                    <Show
                        when=move || confirming.get()
                        fallback=move || view! {
                            <button class="secondary" on:click=move |_| confirming.set(true)>
                                "Replace saved key\u{2026}"
                            </button>
                        }
                    >
                        <button class="danger" on:click=move |_| say_yes(true)>"Replace and connect"</button>
                    </Show>
                </div>
            }
            .into_any()
        }
        Question::Telnet { host } => {
            let (title, text) = telnet_warning(&host);
            view! {
                <h2 class="warn">{title}</h2>
                {lines(text)}
                <div class="actions">
                    <button on:click=move |_| say_yes(true)>"Connect anyway"</button>
                    <button class="secondary" on:click=move |_| say_yes(false)>"Cancel"</button>
                </div>
            }
            .into_any()
        }
        Question::Login {
            hop,
            username,
            offer,
        } => {
            let save = RwSignal::new(offer.as_ref().map_or(SaveFor::Nothing, |o| o.start));
            let choices = offer.map(|o| {
                let segs = o
                    .choices()
                    .into_iter()
                    .map(|(to, label)| {
                        view! {
                            <button
                                type="button"
                                class="seg"
                                class:on=move || save.get() == to
                                aria-pressed=move || (save.get() == to).to_string()
                                on:click=move |_| save.set(to)
                            >
                                {label}
                            </button>
                        }
                    })
                    .collect_view();
                view! {
                    <div class="save-login">
                        <span class="muted small">"Save this login for"</span>
                        <div class="segs" role="group" aria-label="Save this login for">{segs}</div>
                    </div>
                }
            });
            let note = choices
                .is_none()
                .then(|| view! { <p class="muted small">"Used for this connection only; nothing is saved."</p> });
            let user: NodeRef<leptos::html::Input> = NodeRef::new();
            let pw: NodeRef<leptos::html::Input> = NodeRef::new();
            let has_user = username.is_some();
            let submit = move |ev: leptos::ev::SubmitEvent| {
                ev.prevent_default();
                let (Some(u), Some(p)) = (user.get(), pw.get()) else {
                    return;
                };
                let answer = (u.value(), Secret::from(p.value()), save.get_untracked());
                p.set_value("");
                terms.answer(id, |r| {
                    if let Reply::Login(tx) = r {
                        let _ = tx.send(Some(answer));
                    }
                });
            };
            view! {
                <h2>{format!("Sign in to {hop}")}</h2>
                {note}
                <form on:submit=submit>
                    <label>
                        "Username"
                        <input
                            type="text"
                            autocomplete="off"
                            required
                            node_ref=user
                            prop:value=username.unwrap_or_default()
                            autofocus=!has_user
                        />
                    </label>
                    <label>
                        "Password"
                        <input
                            type="password"
                            autocomplete="off"
                            node_ref=pw
                            autofocus=has_user
                        />
                    </label>
                    {choices}
                    <div class="actions">
                        <button type="submit">"Sign in"</button>
                        <button type="button" class="secondary" on:click=move |_| cancel()>
                            "Cancel"
                        </button>
                    </div>
                </form>
            }
            .into_any()
        }
        Question::Keyboard {
            hop,
            name,
            instructions,
            prompts,
        } => {
            let inputs: Vec<(String, bool, NodeRef<leptos::html::Input>)> = prompts
                .into_iter()
                .map(|(p, echo)| (p, echo, NodeRef::new()))
                .collect();
            let refs: Vec<NodeRef<leptos::html::Input>> = inputs.iter().map(|i| i.2).collect();
            let submit = move |ev: leptos::ev::SubmitEvent| {
                ev.prevent_default();
                let answers: Vec<Secret> = refs
                    .iter()
                    .map(|r| {
                        r.get()
                            .map(|i| {
                                let v = i.value();
                                i.set_value("");
                                Secret::from(v)
                            })
                            .unwrap_or_else(|| Secret::from(""))
                    })
                    .collect();
                terms.answer(id, |r| {
                    if let Reply::Answers(tx) = r {
                        let _ = tx.send(Some(answers));
                    }
                });
            };
            let title = if name.trim().is_empty() {
                format!("{hop} asks")
            } else {
                format!("{hop}: {}", opnterm_web_core::sync::server_text(&name))
            };
            let instructions = opnterm_web_core::sync::server_text(&instructions);
            view! {
                <h2>{title}</h2>
                {(!instructions.is_empty()).then(|| view! { <p>{instructions}</p> })}
                <form on:submit=submit>
                    {inputs
                        .into_iter()
                        .enumerate()
                        .map(|(i, (p, echo, r))| {
                            view! {
                                <label>
                                    {opnterm_web_core::sync::server_text(&p)}
                                    <input
                                        type=if echo { "text" } else { "password" }
                                        autocomplete="off"
                                        node_ref=r
                                        autofocus=i == 0
                                    />
                                </label>
                            }
                        })
                        .collect_view()}
                    <div class="actions">
                        <button type="submit">"Continue"</button>
                        <button type="button" class="secondary" on:click=move |_| cancel()>
                            "Cancel"
                        </button>
                    </div>
                </form>
            }
            .into_any()
        }
    };
    view! {
        <div class="overlay">
            <section class="card dialog" role="dialog" aria-modal="true">
                {body}
            </section>
        </div>
    }
}
