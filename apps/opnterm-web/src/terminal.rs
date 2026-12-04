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
use opnterm_web_core::connect::{ConnectPlan, plan};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::repo::KnownHostEntry;
use opnterm_web_core::core::secret::Secret;
use opnterm_web_core::core::session::TermSize;
use opnterm_web_core::core::tabs::{PaneId, SplitDir, TabId, TabKind, TabStatus, Workbench};
use opnterm_web_core::keys::{self, Button, Mods};
use opnterm_web_core::look::Lines;
use opnterm_web_core::panes::{self, Rect};
use opnterm_web_core::proto::server_sessions::Kind;
use opnterm_web_core::server::{self, StartOutcome};
use opnterm_web_core::session::{self, Ask, ChangedKey, Event, Net, Session};
use opnterm_web_core::ssh::known_hosts::HostKeyStatus;
use opnterm_web_core::sync::server_run::fallback_note;
use std::cell::RefCell;
use std::collections::HashMap;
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
    /// The session on the server this tab is attached to (server
    /// sessions). Closing the tab leaves it running there.
    pub server: Option<uuid::Uuid>,
}

type OnData = Closure<dyn FnMut(js_sys::Uint8Array)>;
type OnResize = Closure<dyn FnMut(u16, u16)>;
type OnStyle = Closure<dyn FnMut(f64, String) -> js_sys::Float64Array>;

/// What a tab holds besides what the page shows.
struct Live {
    term: Term,
    session: Option<Session>,
    /// The session's highlighting (set when it connects).
    lines: Rc<RefCell<Option<Lines>>>,
    /// The terminal's callbacks: kept as long as it is.
    _callbacks: (OnData, OnResize, OnStyle),
}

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
    Login(oneshot::Sender<Option<(String, Secret)>>),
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
    /// The snippets panel beside the sessions.
    pub snippets_open: RwSignal<bool>,
    /// A narrow screen (a phone): one pane at a time, and the extra-keys
    /// row under terminals.
    pub phone: RwSignal<bool>,
    live: StoredValue<HashMap<u32, Live>, LocalStorage>,
    next: StoredValue<u32>,
    /// Questions, oldest first; the first is shown.
    questions: RwSignal<Vec<(u32, Question)>>,
    replies: StoredValue<HashMap<u32, Reply>, LocalStorage>,
}

/// Narrower than this is a phone: one pane at a time.
const PHONE_QUERY: &str = "(max-width: 700px)";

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
            snippets_open: RwSignal::new(false),
            phone: narrow_screen(),
            live: StoredValue::new_local(HashMap::new()),
            next: StoredValue::new(1),
            questions: RwSignal::new(Vec::new()),
            replies: StoredValue::new_local(HashMap::new()),
        }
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
        } else {
            TabKind::Host(tab.host)
        };
        let title = tab.title.clone();
        let id = self
            .bench
            .try_update(|b| match place {
                Place::Split(pane, dir) => b
                    .split_with(pane, dir, kind, title.clone())
                    .map(|(_, t)| t)
                    .unwrap_or_else(|| b.open(kind, title.clone())),
                Place::Here => b.open(kind, title.clone()),
            })
            .map(|t| t.0 as u32)
            .unwrap_or(0);
        tab.id = id;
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

    /// Ends a tab's session and removes it.
    pub fn close(&self, id: u32) {
        crate::files::close(id);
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
        if self.active.get_untracked().is_some() {
            self.show_sessions();
        }
    }

    /// Ends every session (sign-out).
    pub fn close_all(&self) {
        for t in self.tabs.get_untracked() {
            self.close(t.id);
        }
        for (_, r) in self
            .replies
            .try_update_value(std::mem::take)
            .unwrap_or_default()
        {
            drop(r);
        }
        self.questions.set(Vec::new());
    }

    /// Picks a tab for "Send to: selected tabs", or drops it.
    pub fn toggle_selected(&self, id: u32) {
        self.bench.update(|b| b.toggle_selected(tab_id(id)));
    }

    /// Moves a tab into `pane` (dragged onto its tab strip).
    pub fn move_to(&self, id: u32, pane: PaneId) {
        self.bench
            .update(|b| b.move_tab(tab_id(id), pane, usize::MAX));
        self.show(Some(id));
    }

    /// Types `bytes` into terminal tab `id`; whether it had a session.
    pub fn send_to(&self, id: u32, bytes: &[u8]) -> bool {
        let s = self
            .live
            .with_value(|l| l.get(&id).and_then(|l| l.session.clone()));
        match s {
            Some(s) => {
                s.send(bytes.to_vec());
                true
            }
            None => false,
        }
    }

    /// Whether tab `id` is a terminal with a session.
    pub fn has_session(&self, id: u32) -> bool {
        self.live
            .with_value(|l| l.get(&id).is_some_and(|l| l.session.is_some()))
    }

    /// A new skin: every terminal's colours and highlighting.
    fn restyle(&self) {
        let p = palette();
        let theme = term_theme(&p);
        self.live.with_value(|l| {
            for live in l.values() {
                live.term.set_theme(&theme);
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
    })
}

/// The page's answers to a session's questions.
struct PageAsk {
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    tab: u32,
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
        hop: &str,
        username: Option<String>,
    ) -> LocalBoxFuture<'static, Option<(String, Secret)>> {
        let (tx, rx) = oneshot::channel();
        self.terms.ask(
            Question::Login {
                hop: hop.to_string(),
                username,
            },
            Reply::Login(tx),
        );
        Box::pin(async move { rx.await.ok().flatten() })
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

    fn trusted(&self, entry: KnownHostEntry) {
        let (ctx, terms, ws, tab) = (self.ctx, self.terms, self.workspace, self.tab);
        leptos::task::spawn_local(async move {
            let Some(mut a) = ctx.take_when_free().await else {
                return;
            };
            let res = a.save_known_host(ws, &entry, browser::unix_ms()).await;
            ctx.put_back(a);
            if let Err(e) = res {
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

/// Opens `host` of `workspace` in a new tab, where `place` says.
pub fn open_host(ctx: Ctx, terms: Terms, workspace: WorkspaceId, host: HostId, place: Place) {
    if !ctx.server.get_untracked().browser_terminals() {
        ctx.error.set(Some(crate::text::TERMINALS_OFF.into()));
        return;
    }
    let taken: Vec<String> = terms
        .tabs
        .get_untracked()
        .iter()
        .filter(|t| t.host == host)
        .filter_map(|t| t.tmux.clone())
        .collect();
    let refs: Vec<&str> = taken.iter().map(String::as_str).collect();
    let planned = ctx.with_workspace(workspace, |w| plan(w, host, &refs));
    let p = match planned {
        Some(Ok(p)) => p,
        Some(Err(e)) => {
            ctx.error.set(Some(e.to_string()));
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
        if p.unencrypted() {
            let ok = terms
                .yes_no(Question::Telnet {
                    host: p.target.name.clone(),
                })
                .await
                .unwrap_or(false);
            if !ok {
                return;
            }
        }
        let tab = Tab {
            id: 0,
            title: p.target.name.clone(),
            workspace,
            host,
            state: TabState::Connecting,
            tmux: p.tmux_session.clone(),
            files: false,
            server: None,
        };
        // The terminal view starts the connection once it is on the page.
        terms.add_tab(tab, place, |id| {
            PENDING.with(|m| m.borrow_mut().insert(id, p));
        });
    });
}

thread_local! {
    /// Plans of tabs whose terminal is not on the page yet.
    static PENDING: std::cell::RefCell<HashMap<u32, ConnectPlan>> =
        std::cell::RefCell::new(HashMap::new());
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
    terms.set_state(id, TabState::Connecting);
    let lines = Lines::new(&p.device_profile, palette().highlight);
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
    let events: Rc<dyn Fn(Event)> = Rc::new(move |e| match e {
        Event::Data(d) => terms.with_term(id, |t| t.print(&d)),
        Event::Closed(why) => {
            terms.with_term(id, |t| {
                t.print(b"\r\n");
                t.say(&why);
            });
            terms.live.update_value(|l| {
                if let Some(l) = l.get_mut(&id) {
                    l.session = None;
                }
            });
            terms.set_state(id, TabState::Closed(why));
        }
    });
    let server = terms
        .tabs
        .get_untracked()
        .iter()
        .find(|t| t.id == id)
        .and_then(|t| t.server);
    leptos::task::spawn_local(async move {
        match open_somewhere(&net, &p, size, ask, events, terms, id, server).await {
            Ok(s) => {
                let still_open = terms
                    .live
                    .try_update_value(|l| match l.get_mut(&id) {
                        Some(l) => {
                            l.session = Some(s.clone());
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
                    }
                } else {
                    // The tab was closed while connecting.
                    s.close();
                }
            }
            Err(e) => {
                terms.with_term(id, |t| t.warn(&e));
                terms.set_state(id, TabState::Closed(e));
            }
        }
    });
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
/// that still runs, starts one there for a host set to server sessions,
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
) -> Result<session::Session, String> {
    if let Some(sid) = server {
        match server::attach(net, sid, size, events.clone()).await {
            Ok((s, _)) => return Ok(s),
            Err(e) => {
                set_server(terms, id, None);
                if !p.server_sessions.is_on() {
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
    if p.server_sessions.is_on() {
        match server::start(net, p, Kind::Terminal, Some(size), &ask).await? {
            StartOutcome::Running(r) => {
                set_server(terms, id, Some(r.id));
                return server::attach(net, r.id, size, events)
                    .await
                    .map(|(s, _)| s);
            }
            StartOutcome::Unavailable(why) => {
                terms.with_term(id, |t| t.say(&fallback_note(&why)));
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
    let planned = ctx.with_workspace(workspace, |w| plan(w, host, &[]));
    let p = match planned {
        Some(Ok(p)) => p,
        Some(Err(e)) => {
            ctx.error.set(Some(e.to_string()));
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
        server: Some(session),
    };
    terms.add_tab(tab, Place::Here, |id| {
        PENDING.with(|m| m.borrow_mut().insert(id, p));
    });
}

/// Reconnects a closed tab, with the vault as it is now.
fn reconnect(ctx: Ctx, terms: Terms, id: u32) {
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
    let planned = ctx.with_workspace(tab.workspace, |w| plan(w, tab.host, &refs));
    match planned {
        Some(Ok(mut p)) => {
            // Back to the same tmux session.
            if p.tmux_session.is_some() && !mine.is_empty() {
                p.tmux_session = mine.into_iter().next();
            }
            terms.with_term(id, |t| t.print(b"\r\n"));
            connect(ctx, terms, id, p);
        }
        Some(Err(e)) => terms.with_term(id, |t| t.warn(&e.to_string())),
        None => terms.with_term(id, |t| t.warn("The vault is busy. Try again in a moment.")),
    }
}

/// The bar above the sessions: the hosts, the sessions, the snippets panel.
#[component]
pub fn TabBar() -> impl IntoView {
    let terms = expect_context::<Terms>();
    let ctx = expect_context::<Ctx>();
    let count = move || terms.tabs.with(|t| t.len());
    view! {
        <nav class="tabs" aria-label="Views">
            <button
                class="tab"
                class:current=move || terms.active.get().is_none()
                on:click=move |_| {
                    // The hosts, not the admin area that may have been open.
                    ctx.admin_open.set(false);
                    terms.show(None);
                }
            >
                "Hosts"
            </button>
            <button
                class="tab"
                class:current=move || terms.active.get().is_some()
                on:click=move |_| terms.show_sessions()
            >
                {move || format!("Sessions ({})", count())}
            </button>
            <span class="spacer"></span>
            <Show when=move || terms.active.get().is_some()>
                <button
                    class="tab"
                    class:current=move || terms.snippets_open.get()
                    aria-pressed=move || terms.snippets_open.get().to_string()
                    on:click=move |_| terms.snippets_open.update(|o| *o = !*o)
                >
                    "Snippets"
                </button>
            </Show>
        </nav>
    }
}

/// Places a box at `r` (percent of the area), less a small gap; `top`
/// leaves room for the pane's tab strip.
fn place_style(r: Rect, top: bool) -> (String, String, String, String) {
    let strip = if top { 34.0 } else { 0.0 };
    (
        format!("calc({}% + 2px)", r.x),
        format!("calc({}% + {}px)", r.y, 2.0 + strip),
        format!("calc({}% - 4px)", r.w),
        format!("calc({}% - {}px)", r.h, 4.0 + strip),
    )
}

/// The sessions: each pane's tab strip, and every tab's view placed in
/// its pane (all stay mounted, so sessions and scrollback survive; only
/// the tab a pane shows is visible).
#[component]
pub fn Bench() -> impl IntoView {
    let terms = expect_context::<Terms>();
    let panes = move || {
        let one = terms.phone.get();
        terms
            .bench
            .with(|b| panes::shown_rects(b, one))
            .into_iter()
            .map(|(p, r)| (p.0, r.key(), r))
            .collect::<Vec<_>>()
    };
    let multi =
        move || !terms.phone.get() && terms.bench.with(|b| panes::rects(b.layout()).len() > 1);
    // A new skin: every terminal's colours.
    let look = expect_context::<Look>();
    Effect::new(move |first: Option<()>| {
        look.changed.track();
        if first.is_some() {
            terms.restyle();
        }
    });
    view! {
        <div class="bench" class:multi=multi>
            <For
                each=panes
                key=|(p, k, _)| (*p, *k)
                children=move |(p, _, r)| view! { <PaneStrip pane=PaneId(p) rect=r /> }
            />
            <For
                each=move || terms.tabs.get()
                key=|t| t.id
                children=move |t| {
                    let id = t.id;
                    let style = move || place_style(terms.rect(id), true);
                    view! {
                        <div
                            class="tabview"
                            class:hidden=move || !terms.on_screen(id)
                            style:left=move || style().0
                            style:top=move || style().1
                            style:width=move || style().2
                            style:height=move || style().3
                            on:mousedown=move |_| {
                                if terms.active.get_untracked() != Some(id) {
                                    terms.show(Some(id));
                                }
                            }
                        >
                            {if t.files {
                                view! { <FilesView id=id workspace=t.workspace host=t.host /> }.into_any()
                            } else {
                                view! { <TerminalView id=id /> }.into_any()
                            }}
                        </div>
                    }
                }
            />
        </div>
    }
}

/// A pane's tab strip: its tabs (click shows, Ctrl or Cmd-click picks for
/// "Send to: selected tabs", drag to another pane moves), and splitting.
#[component]
fn PaneStrip(pane: PaneId, rect: Rect) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let (left, top, width, _) = place_style(rect, false);
    let tabs = move || {
        let one = terms.phone.get();
        let (ids, active) = terms.bench.with(|b| panes::pane_tabs(b, pane, one));
        let selected = terms.bench.with(|b| b.selected());
        let focused = terms.bench.with(|b| b.focused()) == pane;
        let all = terms.tabs.get();
        ids.into_iter()
            .filter_map(|t| {
                all.iter()
                    .find(|x| tab_id(x.id) == t)
                    .map(|x| (x.clone(), active == Some(t), selected.contains(&t), focused))
            })
            .collect::<Vec<_>>()
    };
    let focused = move || terms.bench.with(|b| b.focused()) == pane;
    let split = move |dir: SplitDir| {
        let Some(t) = terms
            .bench
            .with_untracked(|b| b.pane(pane).and_then(|(_, a)| a))
            .and_then(|a| {
                terms
                    .tabs
                    .get_untracked()
                    .into_iter()
                    .find(|x| tab_id(x.id) == a)
            })
        else {
            return;
        };
        if t.files {
            crate::files::open_files(ctx, terms, t.workspace, t.host, Place::Split(pane, dir));
        } else {
            open_host(ctx, terms, t.workspace, t.host, Place::Split(pane, dir));
        }
    };
    let dragging = RwSignal::new(false);
    view! {
        <div
            class="strip"
            class:focused=focused
            class:dropping=move || dragging.get()
            style:left=left
            style:top=top
            style:width=width
            on:dragover=move |ev: web_sys::DragEvent| {
                ev.prevent_default();
                dragging.set(true);
            }
            on:dragleave=move |_| dragging.set(false)
            on:drop=move |ev: web_sys::DragEvent| {
                ev.prevent_default();
                dragging.set(false);
                let id = ev
                    .data_transfer()
                    .and_then(|d| d.get_data("application/x-opnterm-tab").ok())
                    .and_then(|v| v.parse::<u32>().ok());
                if let Some(id) = id {
                    terms.move_to(id, pane);
                }
            }
        >
            <For
                each=tabs
                key=|(t, a, s, f)| (t.id, t.title.clone(), t.state.clone(), *a, *s, *f)
                children=move |(t, active, picked, focused)| {
                    let id = t.id;
                    let title = if t.files {
                        format!("{} \u{b7} Files", t.title)
                    } else {
                        t.title.clone()
                    };
                    let on_server = t.server.is_some();
                    let dot = match t.state {
                        TabState::Connecting => "dot busy",
                        TabState::Open => "dot ok",
                        TabState::Closed(_) => "dot off",
                    };
                    view! {
                        <span
                            class="tab"
                            class:current=active
                            class:focused=active && focused
                            class:picked=picked
                            draggable="true"
                            on:dragstart=move |ev: web_sys::DragEvent| {
                                if let Some(d) = ev.data_transfer() {
                                    let _ = d.set_data("application/x-opnterm-tab", &id.to_string());
                                }
                            }
                        >
                            <button
                                class="tab-name"
                                title="Ctrl-click (Cmd-click) to pick it for snippets"
                                on:click=move |ev: web_sys::MouseEvent| {
                                    if ev.ctrl_key() || ev.meta_key() {
                                        terms.toggle_selected(id);
                                    } else {
                                        terms.show(Some(id));
                                    }
                                }
                            >
                                <span class=dot></span>
                                {title.clone()}
                                {on_server.then(|| view! {
                                    <span
                                        class="tag-server"
                                        title="Runs on the server: closing this tab leaves it running"
                                    >
                                        "Server"
                                    </span>
                                })}
                            </button>
                            <button
                                class="tab-close"
                                aria-label=format!("Close {title}")
                                title="Close"
                                on:click=move |_| terms.close(id)
                            >
                                "\u{d7}"
                            </button>
                        </span>
                    }
                }
            />
            <span class="spacer"></span>
            <button
                class="icon split"
                class:hidden=move || terms.phone.get()
                title="Split right: the same host again, beside"
                aria-label="Split right"
                on:click=move |_| split(SplitDir::Horizontal)
            >
                "\u{25eb}"
            </button>
            <button
                class="icon split"
                class:hidden=move || terms.phone.get()
                title="Split down: the same host again, below"
                aria-label="Split down"
                on:click=move |_| split(SplitDir::Vertical)
            >
                "\u{2b13}"
            </button>
        </div>
    }
}

#[component]
fn TerminalView(id: u32) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let el: NodeRef<leptos::html::Div> = NodeRef::new();
    // Ctrl and Alt from the extra-keys row, for what is typed next.
    let mods = RwSignal::new(Mods::default());
    el.on_load(move |div| {
        let on_data = OnData::new(move |d: js_sys::Uint8Array| {
            let s = terms
                .live
                .with_value(|l| l.get(&id).and_then(|l| l.session.clone()));
            if let Some(s) = s {
                let m = mods.get_untracked();
                s.send(keys::with_mods(&d.to_vec(), m));
                if m.any() {
                    mods.set(m.used());
                }
            }
        });
        let on_resize = OnResize::new(move |cols: u16, rows: u16| {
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
        term.focus();
        terms.live.update_value(|l| {
            l.insert(
                id,
                Live {
                    term,
                    session: None,
                    lines,
                    _callbacks: (on_data, on_resize, on_style),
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
    let label = move || {
        terms
            .styling
            .with(|s| s.get(&id).and_then(|s| s.label.clone()))
    };
    view! {
        <div class="term-wrap">
            <Show when=move || matches!(state(), Some(TabState::Closed(_)))>
                <div class="term-bar" role="status">
                    <span class="muted small">"Disconnected."</span>
                    <button on:click=move |_| reconnect(ctx, terms, id)>"Reconnect"</button>
                    <button class="secondary" on:click=move |_| terms.close(id)>"Close"</button>
                </div>
            </Show>
            <div class="term" node_ref=el></div>
            <Show when=move || label().is_some()>
                <div class="term-status small muted">{label}</div>
            </Show>
            <Show when=move || terms.phone.get()>
                <ExtraKeys id=id mods=mods />
            </Show>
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
        Question::Login { hop, username } => {
            let user: NodeRef<leptos::html::Input> = NodeRef::new();
            let pw: NodeRef<leptos::html::Input> = NodeRef::new();
            let has_user = username.is_some();
            let submit = move |ev: leptos::ev::SubmitEvent| {
                ev.prevent_default();
                let (Some(u), Some(p)) = (user.get(), pw.get()) else {
                    return;
                };
                let answer = (u.value(), Secret::from(p.value()));
                p.set_value("");
                terms.answer(id, |r| {
                    if let Reply::Login(tx) = r {
                        let _ = tx.send(Some(answer));
                    }
                });
            };
            view! {
                <h2>{format!("Sign in to {hop}")}</h2>
                <p class="muted small">"Used for this connection only; nothing is saved."</p>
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
