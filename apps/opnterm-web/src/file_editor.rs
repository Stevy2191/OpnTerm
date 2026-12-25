// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor tab (#157): one file of a host, opened from Files and saved
//! back over the same connection. The text itself (undo, find, line ends)
//! is `opnterm_core::code_text`, as in the app. The browser's own text area
//! takes the typing, with its text see-through; the lines in view are drawn
//! in colour at the same places.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::code_lang::CodeLang;
use opnterm_web_core::core::code_text::{
    CodeText, EDITOR_MAX_BYTES, NotEditable, Pos, TAB_COLUMNS, next_match, plain_line,
};
use opnterm_web_core::core::files::{
    FileEntry, FileStamp, mode_text, remote_changed, remote_parent, stamp_of,
};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::root_file::{NEEDS_SUDO_TEXT, WRONG_SUDO_TEXT, is_denied};
use opnterm_web_core::core::scripts::ScriptEncoding;
use opnterm_web_core::session::SftpConn;
use opnterm_web_core::transfer::{self, Edited};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;

use crate::app::Ctx;
use crate::look::Look;
use crate::modal::{Answer, Ask, ask, ask_three};
use crate::terminal::{Place, Tab, TabState, Terms};

/// Space above the first line.
const PAD: f64 = 8.0;
/// Lines drawn above and below those in view, for fast scrolling.
const SPARE: usize = 24;
/// Around the line numbers (px), as in the CSS.
const GUTTER_PX: f64 = 34.0;
/// A browser can't show a taller text.
const MAX_LINES: usize = 300_000;

/// A file already read, for its new tab.
struct Start {
    conn: Rc<SftpConn>,
    file: Edited,
    text: CodeText,
}

thread_local! {
    static STARTS: RefCell<HashMap<u32, Start>> = RefCell::new(HashMap::new());
    /// Approved requests (#110) of tabs not connected yet.
    static APPROVED: RefCell<HashMap<u32, Vec<uuid::Uuid>>> = RefCell::new(HashMap::new());
    static OPEN: RefCell<HashMap<u32, Ed>> = RefCell::new(HashMap::new());
}

/// The text of a file, if it can be edited here.
pub(crate) fn editable(bytes: &[u8]) -> Result<CodeText, NotEditable> {
    let text = CodeText::from_bytes(bytes)?;
    if text.lines().len() > MAX_LINES {
        return Err(NotEditable::TooLarge);
    }
    Ok(text)
}

/// The host's saved sudo password (its own, else its folder's).
pub(crate) fn sudo(ctx: Ctx, workspace: WorkspaceId, host: HostId) -> Option<String> {
    ctx.with_workspace(workspace, |w| {
        w.host(host).and_then(|h| {
            opnterm_web_core::core::inherit::sudo_password_in(h, &w.folders)
                .map(|p| p.expose().to_string())
        })
    })
    .flatten()
}

/// Shows the tab that edits `path`, if there is one.
pub(crate) fn show_open(terms: Terms, workspace: WorkspaceId, host: HostId, path: &str) -> bool {
    let id = terms.tabs.with_untracked(|t| {
        t.iter()
            .find(|t| {
                t.workspace == workspace && t.host == host && t.editor.as_deref() == Some(path)
            })
            .map(|t| t.id)
    });
    if id.is_some() {
        terms.show(id);
    }
    id.is_some()
}

fn add_tab(
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    path: String,
    ready: impl FnOnce(u32),
) -> u32 {
    terms.add_tab(
        Tab {
            id: 0,
            title: name_of(&path).to_string(),
            workspace,
            host,
            state: TabState::Connecting,
            tmux: None,
            files: false,
            tmux_list: None,
            services: false,
            docker: false,
            editor: Some(path),
            unsaved: false,
            run: None,
            server: None,
            parent: None,
        },
        Place::Here,
        ready,
    )
}

/// Opens a file the Files tab has read, on that tab's connection.
pub(crate) fn open_read(
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    path: String,
    conn: Rc<SftpConn>,
    file: Edited,
    text: CodeText,
) {
    add_tab(terms, workspace, host, path, |id| {
        STARTS.with(|s| s.borrow_mut().insert(id, Start { conn, file, text }));
    });
}

/// Opens the server file `path` (the Scheduled jobs tool's Edit).
pub(crate) fn open_path(ctx: Ctx, workspace: WorkspaceId, host: HostId, path: String) {
    leptos::task::spawn_local(async move {
        open_now(ctx, ctx.terms, workspace, host, path).await;
    });
}

/// [`open_path`]: the tab, unless it could not be opened. It signs in when
/// no tab is connected to the host's files.
pub(crate) async fn open_now(
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    path: String,
) -> Option<u32> {
    if show_open(terms, workspace, host, &path) {
        return terms.active.get_untracked();
    }
    let mut approved = Vec::new();
    if crate::files::shared(terms, workspace, host).is_none() {
        if !ctx.server.get_untracked().is_ready() {
            ctx.error.set(Some(crate::text::NOT_READY.into()));
            return None;
        }
        ctx.error.set(None);
        // A rule may hold opening Files until someone approves (#110).
        let item = crate::approvals::Item::new(
            workspace,
            host,
            opnterm_web_core::proto::approvals::ActionKind::Files,
            "Open Files",
        );
        match crate::approvals::gate(ctx, vec![item]).await {
            Ok(ids) => approved = ids,
            Err(why) => {
                ctx.error.set(Some(why));
                return None;
            }
        }
    }
    Some(add_tab(terms, workspace, host, path, |id| {
        APPROVED.with(|a| a.borrow_mut().insert(id, approved));
    }))
}

/// Asks what to do with the unsaved changes of tab `id`, then closes it.
pub(crate) fn ask_to_close(terms: Terms, id: u32) {
    let Some(ed) = OPEN.with(|o| o.borrow().get(&id).copied()) else {
        return terms.close_choosing(id, None);
    };
    leptos::task::spawn_local(async move {
        let q = Ask::new(
            &format!("Save changes to \u{201c}{}\u{201d}?", ed.name()),
            "Without saving, your changes are lost.",
            "Save",
            false,
        )
        .other("Don\u{2019}t save");
        match ask_three(q).await {
            Answer::Yes if ed.alive() => {
                ed.close_when_saved.set_value(true);
                ed.save(false);
            }
            Answer::Other if ed.alive() => terms.close_choosing(id, None),
            _ => ed.focus_soon(),
        }
    });
}

/// Tab `id` closed.
pub(crate) fn closed(id: u32) {
    STARTS.with(|s| s.borrow_mut().remove(&id));
    APPROVED.with(|a| a.borrow_mut().remove(&id));
    OPEN.with(|o| o.borrow_mut().remove(&id));
}

/// What to do once connected.
#[derive(Clone, Copy)]
enum Then {
    Load,
    Save,
}

/// A line as drawn: its parts with their CSS classes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Row {
    n: usize,
    here: bool,
    parts: Vec<(String, String)>,
}

/// One editor's state. Every field is a handle, so this is `Copy`.
#[derive(Clone, Copy)]
struct Ed {
    id: u32,
    workspace: WorkspaceId,
    host: HostId,
    ctx: Ctx,
    terms: Terms,
    path: StoredValue<String>,
    text: StoredValue<CodeText>,
    lang: RwSignal<CodeLang>,
    /// The text's version, and a count that moves with the cursor too.
    version: RwSignal<u64>,
    moved: RwSignal<u32>,
    /// The file on the host when opened or last saved.
    entry: RwSignal<Option<FileEntry>>,
    stamp: StoredValue<Option<FileStamp>>,
    loaded: RwSignal<bool>,
    /// Saving or loading, as shown.
    busy: RwSignal<Option<&'static str>>,
    /// "Saved 14:02".
    saved: RwSignal<Option<String>>,
    error: RwSignal<Option<String>>,
    close_when_saved: StoredValue<bool>,
    /// The last save broke off, so the file on the host may be cut short by
    /// it: that is no one else's change.
    broke_off: StoredValue<bool>,
    finding: RwSignal<bool>,
    query: RwSignal<String>,
    found: Memo<Vec<(Pos, Pos)>>,
    menu: RwSignal<Option<(f64, f64)>>,
    /// Text is being composed (an accent, Chinese): the text's version
    /// before it.
    composing: StoredValue<Option<u64>>,
    /// Esc was pressed: Tab leaves the text now.
    leaving: StoredValue<bool>,
    /// The scrolled distance and the size of the view, a line's height and a
    /// character's width (px).
    top: RwSignal<f64>,
    view: RwSignal<(f64, f64)>,
    cell: RwSignal<(f64, f64)>,
    area: NodeRef<leptos::html::Textarea>,
    scroll: NodeRef<leptos::html::Div>,
    field: NodeRef<leptos::html::Input>,
}

impl Ed {
    fn new(ctx: Ctx, id: u32, workspace: WorkspaceId, host: HostId, path: String) -> Ed {
        let text = StoredValue::new(CodeText::new(""));
        let version = RwSignal::new(0);
        let (finding, query) = (RwSignal::new(false), RwSignal::new(String::new()));
        Ed {
            id,
            workspace,
            host,
            ctx,
            terms: ctx.terms,
            path: StoredValue::new(path),
            text,
            lang: RwSignal::new(CodeLang::detect("", "")),
            version,
            moved: RwSignal::new(0),
            entry: RwSignal::new(None),
            stamp: StoredValue::new(None),
            loaded: RwSignal::new(false),
            busy: RwSignal::new(None),
            saved: RwSignal::new(None),
            error: RwSignal::new(None),
            close_when_saved: StoredValue::new(false),
            broke_off: StoredValue::new(false),
            finding,
            query,
            found: Memo::new(move |_| {
                version.track();
                if !finding.get() {
                    return Vec::new();
                }
                text.with_value(|t| query.with(|q| t.find(q)))
            }),
            menu: RwSignal::new(None),
            composing: StoredValue::new(None),
            leaving: StoredValue::new(false),
            top: RwSignal::new(0.0),
            view: RwSignal::new((0.0, 0.0)),
            cell: RwSignal::new((20.0, 8.0)),
            area: NodeRef::new(),
            scroll: NodeRef::new(),
            field: NodeRef::new(),
        }
    }

    /// Whether the tab is still open (its state is dropped with it).
    fn alive(&self) -> bool {
        self.moved.try_get_untracked().is_some()
    }

    fn name(&self) -> String {
        self.path.with_value(|p| name_of(p).to_string())
    }

    fn host_name(&self) -> String {
        self.ctx
            .with_workspace(self.workspace, |w| {
                w.host(self.host).map(|h| h.name.clone())
            })
            .flatten()
            .unwrap_or_else(|| "the host".into())
    }

    fn conn(&self) -> Option<Rc<SftpConn>> {
        crate::files::conn(self.id).filter(|c| c.closed().is_none())
    }

    fn unsaved(&self) -> bool {
        self.text.with_value(CodeText::is_unsaved)
    }

    // ----- connecting, saving and loading -----

    /// Signs in, or goes along on a connection another tab has.
    fn connect(self, then: Then) {
        self.busy.set(Some(match then {
            Then::Load => "Connecting\u{2026}",
            Then::Save => "Reconnecting\u{2026}",
        }));
        self.error.set(None);
        self.terms.set_state(self.id, TabState::Connecting);
        let approved = APPROVED
            .with(|a| a.borrow_mut().remove(&self.id))
            .unwrap_or_default();
        leptos::task::spawn_local(async move {
            // Another tab signing in to the same host: use its connection.
            while self.alive()
                && crate::files::shared(self.terms, self.workspace, self.host).is_none()
                && self.other_connects()
            {
                browser::sleep_ms(150).await;
            }
            if !self.alive() {
                return;
            }
            let conn = match crate::files::shared(self.terms, self.workspace, self.host) {
                Some(c) => c,
                None => {
                    let approval = approved.first().copied();
                    let opened = crate::files::sign_in(
                        self.ctx,
                        self.workspace,
                        self.host,
                        self.id,
                        approval,
                    )
                    .await;
                    if !self.alive() {
                        if let Ok((c, _)) = opened {
                            c.close().await;
                        }
                        return;
                    }
                    match opened {
                        Ok((c, _)) => {
                            crate::approvals::ran(self.ctx, approved);
                            Rc::new(c)
                        }
                        Err(why) => {
                            self.terms.set_state(self.id, TabState::Closed(why.clone()));
                            return self.fail(why);
                        }
                    }
                }
            };
            self.busy.set(None);
            self.connected(conn);
            match then {
                Then::Load => self.load(),
                Then::Save => self.save(false),
            }
        });
    }

    /// Whether a tab opened before this one signs in to the same host.
    fn other_connects(&self) -> bool {
        self.terms.tabs.with_untracked(|t| {
            t.iter().any(|t| {
                t.id < self.id
                    && t.workspace == self.workspace
                    && t.host == self.host
                    && (t.files || t.editor.is_some())
                    && t.state == TabState::Connecting
            })
        })
    }

    fn connected(&self, c: Rc<SftpConn>) {
        crate::files::share(self.id, c);
        self.terms.set_state(self.id, TabState::Open);
    }

    fn fail(self, why: String) {
        self.busy.set(None);
        self.close_when_saved.set_value(false);
        self.error.set(Some(why));
    }

    /// The connection, or `None` with the reason shown.
    fn need_conn(self) -> Option<Rc<SftpConn>> {
        let c = self.conn();
        if c.is_none() {
            self.lost();
        }
        c
    }

    fn lost(self) {
        crate::files::close(self.id);
        let host = self.host_name();
        self.terms
            .set_state(self.id, TabState::Closed("Disconnected.".into()));
        self.fail(if self.unsaved() {
            format!("Not saved: the connection to {host} was lost. Your changes are still here.")
        } else {
            format!("The connection to {host} was lost.")
        });
    }

    /// Saves; asks first when the file changed on the host, unless `force`.
    fn save(self, force: bool) {
        if self.busy.get_untracked().is_some() || !self.loaded.get_untracked() {
            return;
        }
        if !self.unsaved() {
            if self.close_when_saved.get_value() {
                self.terms.close_choosing(self.id, None);
            }
            return;
        }
        let Some(c) = self.need_conn() else { return };
        self.busy.set(Some("Saving\u{2026}"));
        self.error.set(None);
        let path = self.path.get_value();
        leptos::task::spawn_local(async move {
            let now = c.remote.stat(&path).await;
            if !self.alive() {
                return;
            }
            // Deleted on the host: saving puts it back. Any other error
            // shows again when writing.
            if let Ok(e) = now
                && !force
                && !self.broke_off.get_value()
                && self
                    .stamp
                    .get_value()
                    .is_some_and(|s| remote_changed(s, stamp_of(&e)))
            {
                self.busy.set(None);
                return self.ask_changed().await;
            }
            self.write(&c, &path).await;
        });
    }

    async fn write(self, c: &SftpConn, path: &str) {
        let (version, bytes) = self.text.with_value(|t| (t.version(), t.to_bytes()));
        let password = sudo(self.ctx, self.workspace, self.host);
        let done = transfer::write_file(c, path, &bytes, password.as_deref()).await;
        if !self.alive() {
            return;
        }
        match done {
            Ok(f) => {
                self.busy.set(None);
                self.broke_off.set_value(false);
                self.stamp.set_value(Some(stamp_of(&f.entry)));
                self.entry.set(Some(f.entry));
                self.text.update_value(|t| t.set_saved(version));
                let how = if f.sudo { " with sudo" } else { "" };
                self.saved.set(Some(format!("Saved{how} {}", now())));
                self.changed();
                self.terms
                    .file_saved
                    .set(Some((self.host, path.to_string())));
                if self.close_when_saved.get_value() {
                    // What was typed meanwhile is saved too.
                    self.save(false);
                }
            }
            Err(e) => {
                let started = !is_denied(&e)
                    && !e.starts_with("Could not create")
                    && e != NEEDS_SUDO_TEXT
                    && e != WRONG_SUDO_TEXT;
                if started {
                    self.broke_off.set_value(true);
                }
                if c.closed().is_some() {
                    self.lost();
                } else {
                    self.fail(format!("Not saved. {e}"));
                }
            }
        }
    }

    /// The user saves: the tab stays open.
    fn save_only(self) {
        if self.busy.get_untracked().is_none() {
            self.close_when_saved.set_value(false);
            self.save(false);
        }
    }

    async fn ask_changed(self) {
        let q = Ask::new(
            &format!(
                "\u{201c}{}\u{201d} changed on {}",
                self.name(),
                self.host_name()
            ),
            "Someone changed this file since you opened it. Saving replaces their change.",
            "Save mine",
            true,
        )
        .other("Load theirs");
        let answer = ask_three(q).await;
        if !self.alive() {
            return;
        }
        self.focus_soon();
        match answer {
            Answer::Yes => self.save(true),
            Answer::Other => {
                self.close_when_saved.set_value(false);
                self.load();
            }
            Answer::No => self.close_when_saved.set_value(false),
        }
    }

    /// "Reload from the host": asks first when changes would be lost.
    fn reload(self) {
        leptos::task::spawn_local(async move {
            if self.unsaved() {
                let q = Ask::new(
                    &format!("Reload \u{201c}{}\u{201d}?", self.name()),
                    "Your unsaved changes are lost.",
                    "Reload",
                    true,
                );
                let yes = ask(q).await;
                self.focus_soon();
                if !yes || !self.alive() {
                    return;
                }
            }
            self.load();
        });
    }

    /// Reads the file (again), in place of the text here.
    fn load(self) {
        if self.busy.get_untracked().is_some() {
            return;
        }
        let Some(c) = self.need_conn() else { return };
        self.busy.set(Some("Loading\u{2026}"));
        self.error.set(None);
        // Typed while it loads: those changes were not meant to go.
        let version = self.text.with_value(CodeText::version);
        let path = self.path.get_value();
        leptos::task::spawn_local(async move {
            let password = sudo(self.ctx, self.workspace, self.host);
            let read = transfer::read_file(&c, &path, EDITOR_MAX_BYTES, password.as_deref()).await;
            if !self.alive() {
                return;
            }
            self.busy.set(None);
            if self.text.with_value(CodeText::version) != version {
                return self.fail("Not reloaded: the text was changed meanwhile.".into());
            }
            match read {
                Ok(f) => match editable(&f.bytes) {
                    Ok(t) => self.show(f, t),
                    Err(why) => self.fail(format!("{}.", why.text(&self.name()).0)),
                },
                Err(_) if c.closed().is_some() => self.lost(),
                Err(e) => self.fail(format!("Could not load the file: {e}")),
            }
        });
    }

    /// Shows a file that was read.
    fn show(self, f: Edited, mut text: CodeText) {
        let again = self.loaded.get_untracked();
        if again {
            text.move_to(self.text.with_value(CodeText::cursor), false);
        }
        let head = text.lines()[..text.lines().len().min(200)].join("\n");
        self.lang
            .set(self.path.with_value(|p| CodeLang::detect(p, &head)));
        self.text.set_value(text);
        self.broke_off.set_value(false);
        self.stamp.set_value(Some(stamp_of(&f.entry)));
        self.entry.set(Some(f.entry));
        self.saved.set(if again {
            Some(format!("Loaded {}", now()))
        } else {
            f.sudo.then(|| "Opened with sudo".into())
        });
        self.loaded.set(true);
        // Versions start over with a new text.
        self.version.update(|v| *v = v.wrapping_add(1 << 32));
        self.fill();
        self.changed();
    }

    // ----- the text area -----

    /// After a change or a move: the drawing and the tab's mark follow.
    fn changed(self) {
        let (version, unsaved) = self.text.with_value(|t| (t.version(), t.is_unsaved()));
        let base = self.version.get_untracked() & !0xffff_ffff;
        let version = base | (version & 0xffff_ffff);
        if self.version.get_untracked() != version {
            self.version.set(version);
        }
        self.moved.update(|m| *m = m.wrapping_add(1));
        self.terms.set_unsaved(self.id, unsaved);
    }

    /// Gives the text area the text and the selection.
    fn fill(self) {
        if let Some(a) = self.area.get_untracked() {
            a.set_value(&self.text.with_value(CodeText::plain_text));
            self.select();
        }
    }

    /// Gives the text area the selection.
    fn select(self) {
        let Some(a) = self.area.get_untracked() else {
            return;
        };
        let (from, to, back) = self.text.with_value(|t| {
            let (a, b) = t.selection().unwrap_or((t.cursor(), t.cursor()));
            (t.plain_offset(a), t.plain_offset(b), t.cursor() == a)
        });
        let dir = if back && from != to {
            "backward"
        } else {
            "forward"
        };
        let _ = a.set_selection_range_with_direction(from as u32, to as u32, dir);
    }

    /// A change made here rather than by the text area (indenting, undo).
    fn edit(self, f: impl FnOnce(&mut CodeText)) {
        // The browser tells of a moved cursor a little later.
        self.selected();
        self.composing.set_value(None);
        let before = self.text.with_value(CodeText::version);
        self.text.update_value(f);
        if self.text.with_value(CodeText::version) != before {
            self.fill();
        } else {
            self.select();
        }
        self.changed();
        self.reveal();
    }

    /// The text area changed.
    fn typed(self) {
        let Some(a) = self.area.get_untracked() else {
            return;
        };
        let value = a.value();
        let cursor = a.selection_end().ok().flatten().unwrap_or(0) as usize;
        let going_on = self
            .composing
            .get_value()
            .is_some_and(|v| v != self.text.with_value(CodeText::version));
        let again = self
            .text
            .try_update_value(|t| t.take_plain(&value, cursor, going_on))
            .unwrap_or(false);
        if again {
            self.fill();
        }
        self.changed();
        self.reveal();
    }

    /// The text area's selection moved.
    fn selected(self) {
        if self.composing.get_value().is_some() {
            return;
        }
        let Some(a) = self.area.get_untracked() else {
            return;
        };
        let (Ok(Some(from)), Ok(Some(to))) = (a.selection_start(), a.selection_end()) else {
            return;
        };
        let back = a.selection_direction().ok().flatten().as_deref() == Some("backward");
        let (anchor, cursor) = if back { (to, from) } else { (from, to) };
        let state = |t: &CodeText| (t.selection(), t.cursor());
        let before = self.text.with_value(state);
        self.text
            .update_value(|t| t.set_plain_selection(anchor as usize, cursor as usize));
        if self.text.with_value(state) != before {
            self.changed();
        }
    }

    fn focus(self) {
        if let Some(a) = self.area.get_untracked() {
            let o = web_sys::FocusOptions::new();
            o.set_prevent_scroll(true);
            let _ = a.focus_with_options(&o);
        }
    }

    /// Typing goes to the text again, once a question is off the page.
    fn focus_soon(self) {
        request_animation_frame(move || {
            if self.alive()
                && self.terms.active.get_untracked() == Some(self.id)
                && !self.terms.phone.get_untracked()
                && !self.finding.get_untracked()
                && !crate::modal::is_open()
            {
                self.focus();
            }
        });
    }

    fn gutter(&self) -> f64 {
        let n = self.text.with_value(|t| t.lines().len());
        digits(n) as f64 * self.cell.get_untracked().1 + GUTTER_PX
    }

    /// Scrolls the cursor into view.
    fn reveal(self) {
        let Some(s) = self.scroll.get_untracked() else {
            return;
        };
        let (line_h, cell) = self.cell.get_untracked();
        let (w, h) = self.view.get_untracked();
        if h <= 0.0 {
            return;
        }
        let (line, col) = self.text.with_value(|t| {
            let c = t.cursor();
            (c.line, columns(&t.lines()[c.line][..c.byte]))
        });
        let y = PAD + line as f64 * line_h;
        let top = f64::from(s.scroll_top());
        if y < top + 2.0 {
            s.set_scroll_top((y - PAD).floor() as i32);
        } else if y + line_h > top + h {
            s.set_scroll_top((y + line_h - h + 4.0).ceil() as i32);
        }
        let room = (w - self.gutter()).max(cell);
        let margin = (cell * 4.0).min(room / 3.0);
        let x = col as f64 * cell;
        let left = f64::from(s.scroll_left());
        if x < left + margin {
            s.set_scroll_left((x - margin).max(0.0) as i32);
        } else if x > left + room - margin {
            s.set_scroll_left((x - room + margin).ceil() as i32);
        }
    }

    // ----- keys -----

    /// Keys that work in the text and in the find field.
    fn command_key(self, ev: &web_sys::KeyboardEvent) {
        let mac = browser::is_mac();
        let held = if mac { ev.meta_key() } else { ev.ctrl_key() };
        if !held || ev.alt_key() || !self.loaded.get_untracked() {
            return;
        }
        let in_text = self.in_text(ev);
        let shift = ev.shift_key();
        match ev.key().to_ascii_lowercase().as_str() {
            "s" if !shift => self.save_only(),
            "f" if !shift => self.open_find(),
            "g" => self.go_to_match(shift),
            "z" if in_text && shift => self.edit(CodeText::redo),
            "z" if in_text => self.edit(CodeText::undo),
            "y" if in_text && !mac => self.edit(CodeText::redo),
            _ => return,
        }
        ev.prevent_default();
        ev.stop_propagation();
    }

    fn in_text(&self, ev: &web_sys::KeyboardEvent) -> bool {
        let target = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
        let area = self.area.get_untracked();
        area.is_some_and(|a| {
            let a: &web_sys::Element = a.as_ref();
            target.as_ref() == Some(a)
        })
    }

    fn text_key(self, ev: &web_sys::KeyboardEvent) {
        if ev.is_composing() || ev.ctrl_key() || ev.alt_key() || ev.meta_key() {
            return;
        }
        let shift = ev.shift_key();
        let leaving = self.leaving.get_value();
        if ev.key() != "Shift" {
            self.leaving.set_value(false);
        }
        match ev.key().as_str() {
            // After Esc, Tab goes to the next button as elsewhere.
            "Tab" if leaving => return,
            "Tab" if shift => self.edit(CodeText::outdent),
            "Tab" => self.edit(CodeText::indent),
            "Escape" => {
                if self.finding.get_untracked() {
                    self.close_find();
                } else {
                    self.leaving.set_value(true);
                }
            }
            // The text area is as tall as the text: its page is all of it.
            k @ ("PageUp" | "PageDown") => {
                let page = (self.view.get_untracked().1 / self.cell.get_untracked().0) as isize;
                let page = (page - 1).max(1);
                let by = if k == "PageUp" { -page } else { page };
                self.edit(|t| t.move_lines(by, shift));
            }
            _ => return,
        }
        ev.prevent_default();
    }

    /// What the browser is about to do to the text area.
    fn before_input(self, ev: &web_sys::InputEvent) {
        match ev.input_type().as_str() {
            "insertLineBreak" | "insertParagraph" if !ev.is_composing() => {
                self.edit(CodeText::new_line)
            }
            "historyUndo" => self.edit(CodeText::undo),
            "historyRedo" => self.edit(CodeText::redo),
            _ => return,
        }
        ev.prevent_default();
    }

    // ----- find -----

    fn open_find(self) {
        let selected = Some(self.text.with_value(CodeText::selected_text))
            .filter(|t| !t.is_empty() && t.len() < 200 && !t.contains('\n'));
        if let Some(t) = selected {
            self.query.set(t);
        }
        self.finding.set(true);
        request_animation_frame(move || {
            if let Some(f) = self.field.try_get_untracked().flatten() {
                let _ = f.focus();
                f.select();
            }
        });
    }

    fn close_find(self) {
        self.finding.set(false);
        self.focus();
    }

    /// Goes to the first match from the start of the selection, so typing
    /// on keeps the same one.
    fn query_changed(self) {
        let from = self
            .text
            .with_value(|t| t.selection().map_or(t.cursor(), |(a, _)| a));
        self.select_match(from, false);
    }

    fn go_to_match(self, back: bool) {
        if !self.finding.get_untracked() {
            return self.open_find();
        }
        let from = self.text.with_value(|t| match t.selection() {
            Some((a, _)) if back => a,
            Some((_, b)) => b,
            None => t.cursor(),
        });
        self.select_match(from, back);
    }

    fn select_match(self, from: Pos, back: bool) {
        let to = self
            .found
            .with_untracked(|f| next_match(f, from, back).map(|i| f[i]));
        if let Some((a, b)) = to {
            self.edit(|t| t.select(a, b));
        }
    }

    fn found_text(&self) -> String {
        self.moved.track();
        let n = self.found.with(Vec::len);
        let now = self.text.with_value(CodeText::selection);
        let at = now.and_then(|s| self.found.with(|f| f.binary_search(&s).ok()));
        match (n, at) {
            _ if self.query.with(String::is_empty) => String::new(),
            (0, _) => "Not found".into(),
            (n, Some(i)) => format!("{} of {n}", i + 1),
            (n, None) => format!("{n} found"),
        }
    }

    // ----- drawing -----

    /// The first line drawn, and how many.
    fn window(&self) -> (usize, usize) {
        let line_h = self.cell.get().0;
        let first = ((self.top.get() - PAD) / line_h).floor().max(0.0) as usize;
        // By steps, so not every pixel scrolled draws anew.
        let first = (first / 8 * 8).saturating_sub(SPARE);
        let count = (self.view.get().1 / line_h).ceil() as usize + 2 * SPARE + 8;
        (first, count)
    }

    fn rows(&self, first: usize, count: usize) -> Vec<Row> {
        self.version.track();
        self.moved.track();
        let lang = self.lang.get();
        self.text.with_value(|t| {
            let (cursor, selection) = (t.cursor(), t.selection());
            let last = (first + count).min(t.lines().len());
            self.found.with(|found| {
                (first.min(last)..last)
                    .map(|n| {
                        let from = found.partition_point(|(a, _)| a.line < n);
                        let marks: Vec<(usize, usize, bool)> = found[from..]
                            .iter()
                            .take_while(|(a, _)| a.line == n)
                            .map(|(a, b)| (a.byte, b.byte, selection == Some((*a, *b))))
                            .collect();
                        Row {
                            n,
                            here: n == cursor.line && selection.is_none(),
                            parts: parts(lang, &t.lines()[n], &marks),
                        }
                    })
                    .collect()
            })
        })
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The time here now, as `14:02`.
fn now() -> String {
    browser::clock().chars().take(5).collect()
}

fn digits(lines: usize) -> usize {
    lines.to_string().len().max(3)
}

/// How many characters wide `s` is drawn, from the start of a line.
fn columns(s: &str) -> usize {
    if s.is_ascii() && !s.contains('\t') {
        return s.len();
    }
    s.chars().fold(0, |n, c| match c {
        '\t' => n + TAB_COLUMNS - n % TAB_COLUMNS,
        // Chinese, Japanese and Korean signs, and pictures.
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe6f}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{1f300}'..='\u{1faff}'
        | '\u{20000}'..='\u{3fffd}' => n + 2,
        _ => n + 1,
    })
}

/// A line cut where its colour or a match (`from, to, current`) begins or
/// ends, with the CSS classes of each part.
fn parts(lang: CodeLang, line: &str, marks: &[(usize, usize, bool)]) -> Vec<(String, String)> {
    let plain = plain_line(line);
    // Signs stand in for odd characters: the places of matches moved.
    let marks = if matches!(plain, std::borrow::Cow::Owned(_)) {
        &[]
    } else {
        marks
    };
    let colours = lang.colour(&plain);
    let mut cuts: Vec<usize> = vec![0, plain.len()];
    cuts.extend(colours.iter().flat_map(|(r, _)| [r.start, r.end]));
    cuts.extend(marks.iter().flat_map(|(a, b, _)| [*a, *b]));
    cuts.retain(|c| *c <= plain.len() && plain.is_char_boundary(*c));
    cuts.sort_unstable();
    cuts.dedup();
    let (mut c, mut m) = (0, 0);
    cuts.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            while colours.get(c).is_some_and(|(r, _)| r.end <= a) {
                c += 1;
            }
            while marks.get(m).is_some_and(|(_, end, _)| *end <= a) {
                m += 1;
            }
            let mut class = String::new();
            if let Some((_, t)) = colours.get(c).filter(|(r, _)| r.start <= a) {
                class = format!("tok-{}", t.class());
            }
            if let Some((_, _, now)) = marks.get(m).filter(|(start, ..)| *start <= a) {
                class.push_str(if *now { " hit now" } else { " hit" });
            }
            (class, plain[a..b].to_string())
        })
        .collect()
}

/// Keeps a file that is dropped here from opening in place of the page.
fn no_files(ev: &web_sys::DragEvent) {
    let files = ev
        .data_transfer()
        .is_some_and(|d| d.types().includes(&"Files".into(), 0));
    if files {
        ev.prevent_default();
    }
}

type Watch = (web_sys::ResizeObserver, Closure<dyn FnMut()>);
type OnSelect = (web_sys::Document, Closure<dyn FnMut()>);

/// An editor tab, as the app's: the bar (path, state, undo, redo, Find,
/// Save, ⋮), find, what went wrong, the text and the line under it.
#[component]
pub(crate) fn EditorView(
    id: u32,
    workspace: WorkspaceId,
    host: HostId,
    path: String,
) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<Look>();
    let terms = ctx.terms;
    let folder = match remote_parent(&path) {
        f if f.ends_with('/') => f,
        f => format!("{f}/"),
    };
    let name = name_of(&path).to_string();
    let label = format!("Text of {name}");
    let tip = path.clone();
    let ed = Ed::new(ctx, id, workspace, host, path);
    OPEN.with(|o| o.borrow_mut().insert(id, ed));
    match STARTS.with(|s| s.borrow_mut().remove(&id)) {
        Some(Start { conn, file, text }) => {
            ed.connected(conn);
            ed.show(file, text);
        }
        None => ed.connect(Then::Load),
    }

    // The sizes the drawing goes by.
    let probe: NodeRef<leptos::html::Span> = NodeRef::new();
    let watching = StoredValue::new_local(None::<Watch>);
    Effect::new(move || {
        let (Some(s), Some(p)) = (ed.scroll.get(), probe.get()) else {
            return;
        };
        let measure = move || {
            let (Some(s), Some(p)) = (
                ed.scroll.try_get_untracked().flatten(),
                probe.try_get_untracked().flatten(),
            ) else {
                return;
            };
            let size = (f64::from(s.client_width()), f64::from(s.client_height()));
            // 0 while another tab is in front.
            if size.1 <= 0.0 {
                return;
            }
            let shown_again = ed.view.get_untracked() != size;
            if shown_again {
                ed.view.set(size);
            }
            let r = p.get_bounding_client_rect();
            let cell = (r.height().round().max(8.0), (r.width() / 100.0).max(1.0));
            if ed.cell.get_untracked() != cell {
                ed.cell.set(cell);
            }
        };
        measure();
        let on_size = Closure::<dyn FnMut()>::new(measure);
        if let Ok(o) = web_sys::ResizeObserver::new(on_size.as_ref().unchecked_ref()) {
            o.observe(&s);
            o.observe(&p);
            watching.set_value(Some((o, on_size)));
        }
    });
    // The text area and its first text.
    ed.area.on_load(move |a| {
        let _ = a.set_attribute("autocorrect", "off");
        ed.fill();
    });
    // Every move of the cursor, by any means.
    let document = web_sys::window().and_then(|w| w.document());
    let selecting = document.map(|d| {
        let f = Closure::<dyn FnMut()>::new(move || {
            let here = ed.area.try_get_untracked().flatten().is_some_and(|a| {
                let a: &web_sys::Element = a.as_ref();
                web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.active_element())
                    .as_ref()
                    == Some(a)
            });
            if here {
                ed.selected();
            }
        });
        let _ = d.add_event_listener_with_callback("selectionchange", f.as_ref().unchecked_ref());
        (d, f)
    });
    let selecting: StoredValue<Option<OnSelect>, LocalStorage> = StoredValue::new_local(selecting);
    on_cleanup(move || {
        if let Some((o, _)) = watching.try_update_value(Option::take).flatten() {
            o.disconnect();
        }
        if let Some((d, f)) = selecting.try_update_value(Option::take).flatten() {
            let _ = d
                .remove_event_listener_with_callback("selectionchange", f.as_ref().unchecked_ref());
        }
    });
    // Typing goes to the text when the tab comes to the front (on a phone
    // that would open the keyboard).
    Effect::new(move || {
        if terms.active.get() == Some(id) && ed.loaded.get() && !terms.phone.get_untracked() {
            ed.focus_soon();
        }
    });

    let font = move || {
        look.changed.track();
        look.term.track();
        look.term_size.track();
        crate::look::code_font()
    };
    let family = Memo::new(move |_| font().0);
    let size = Memo::new(move |_| format!("{}px", font().1));
    let count = Memo::new(move |_| {
        ed.version.track();
        ed.text.with_value(|t| t.lines().len())
    });
    let widest = Memo::new(move |_| {
        ed.version.track();
        ed.text
            .with_value(|t| t.lines().iter().map(|l| columns(l)).max().unwrap_or(0))
    });
    let height = move || {
        let (line_h, view_h) = (ed.cell.get().0, ed.view.get().1);
        let text = count.get() as f64 * line_h + 2.0 * PAD;
        // The last line can go up to the middle of the view.
        let after = if text > view_h { view_h / 2.0 } else { 0.0 };
        format!("{}px", (text + after).max(view_h).floor())
    };
    let window = Memo::new(move |_| ed.window());
    let rows = Memo::new(move |_| {
        let (first, n) = window.get();
        ed.rows(first, n)
    });
    let unsaved = Memo::new(move |_| {
        ed.moved.track();
        ed.unsaved()
    });
    let can = move |f: fn(&CodeText) -> bool| {
        ed.moved.track();
        ed.text.with_value(f)
    };
    let state = move || match (ed.busy.get(), unsaved.get(), ed.saved.get()) {
        (Some(b), ..) => b.to_string(),
        (None, true, _) => "Not saved".into(),
        (None, false, s) => s.unwrap_or_default(),
    };
    let key = |k: &str| {
        if browser::is_mac() {
            format!("\u{2318}{k}")
        } else {
            format!("Ctrl+{k}")
        }
    };
    let (undo_tip, redo_tip) = (
        format!("Undo ({})", key("Z")),
        format!(
            "Redo ({})",
            if browser::is_mac() {
                "\u{21e7}\u{2318}Z".into()
            } else {
                key("Y")
            }
        ),
    );
    let (find_tip, save_tip) = (
        format!("Find ({})", key("F")),
        format!("Save ({})", key("S")),
    );

    let error = move || {
        let why = ed.error.get()?;
        // Signing in again does not help against missing permission.
        let denied = is_denied(&why) || why.contains("sudo");
        Some(view! {
            <div class="ed-error" role="alert">
                <span class="ed-why">{why}</span>
                {(!denied).then(|| view! {
                    <button type="button" class="secondary" on:click=move |_| {
                        let then = if ed.loaded.get_untracked() { Then::Save } else { Then::Load };
                        ed.connect(then);
                    }>"Reconnect"</button>
                })}
                {move || (unsaved.get() || (denied && !ed.loaded.get())).then(|| view! {
                    <button type="button" class="secondary" on:click=move |_| {
                        if ed.loaded.get_untracked() { ed.save_only() } else { ed.load() }
                    }>"Try again"</button>
                })}
                <button type="button" class="icon-btn" aria-label="Dismiss" on:click=move |_| ed.error.set(None)>
                    "\u{d7}"
                </button>
            </div>
        })
    };
    let find = move || {
        ed.finding.get().then(|| view! {
            <div class="ed-find" role="search">
                <input
                    type="text"
                    class="mono"
                    placeholder="Find"
                    aria-label="Find in the file"
                    autocomplete="off"
                    autocapitalize="off"
                    spellcheck="false"
                    node_ref=ed.field
                    prop:value=move || ed.query.get()
                    on:input=move |ev| {
                        ed.query.set(event_target_value(&ev));
                        ed.query_changed();
                    }
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if ev.is_composing() {
                            return;
                        }
                        match ev.key().as_str() {
                            "Enter" => ed.go_to_match(ev.shift_key()),
                            "ArrowUp" => ed.go_to_match(true),
                            "ArrowDown" => ed.go_to_match(false),
                            "Escape" => ed.close_find(),
                            _ => return,
                        }
                        ev.prevent_default();
                    }
                />
                <span class="ed-found" role="status">{move || ed.found_text()}</span>
                <button type="button" class="secondary" title="Previous (Shift+Enter)" aria-label="Previous"
                    on:click=move |_| ed.go_to_match(true)>"\u{2191}"</button>
                <button type="button" class="secondary" title="Next (Enter)" aria-label="Next"
                    on:click=move |_| ed.go_to_match(false)>"\u{2193}"</button>
                <button type="button" class="secondary" title="Close (Esc)" aria-label="Close find"
                    on:click=move |_| ed.close_find()>"\u{d7}"</button>
            </div>
        })
    };
    let menu = move || {
        ed.menu.get().map(|(right, top)| view! {
            <div class="menu-backdrop" on:click=move |_| ed.menu.set(None) on:contextmenu=move |ev| {
                ev.prevent_default();
                ed.menu.set(None);
            }></div>
            <div class="menu ed-menu" role="menu" style:right=format!("{right}px") style:top=format!("{top}px")>
                <button type="button" role="menuitem" class="menu-item" disabled=move || ed.busy.get().is_some()
                    on:click=move |_| {
                        ed.menu.set(None);
                        ed.reload();
                    }>"Reload from the host"</button>
                <button type="button" role="menuitem" class="menu-item" on:click=move |_| {
                    ed.menu.set(None);
                    let path = ed.path.get_value();
                    leptos::task::spawn_local(async move {
                        match browser::copy(&path).await {
                            Ok(()) => { let _ = ctx.note.try_set(Some("Path copied".into())); }
                            Err(e) => { let _ = ed.error.try_set(Some(e)); }
                        }
                    });
                }>"Copy path"</button>
            </div>
        })
    };
    let open_menu = move |ev: web_sys::MouseEvent| {
        let el: web_sys::Element = event_target(&ev);
        let r = el.get_bounding_client_rect();
        let width = web_sys::window()
            .and_then(|w| w.inner_width().ok())
            .and_then(|w| w.as_f64())
            .unwrap_or(0.0);
        ed.menu
            .set(Some(((width - r.right()).max(4.0), r.bottom() + 4.0)));
    };
    let place = move || {
        ed.moved.track();
        let (line, col) = ed.text.with_value(CodeText::line_and_column);
        format!("Line {line}, column {col}")
    };
    let chosen = move || {
        ed.moved.track();
        let n = ed
            .text
            .with_value(|t| t.selection().map(|_| t.selected_text().chars().count()))?;
        Some(view! { <span>{format!("{n} selected")}</span> })
    };
    let kind = move || {
        ed.version.track();
        ed.text.with_value(|t| {
            let encoding = match t.encoding() {
                ScriptEncoding::Utf8 => "UTF-8",
                ScriptEncoding::Utf8Bom => "UTF-8 with BOM",
                ScriptEncoding::Utf16Le | ScriptEncoding::Utf16Be => "UTF-16",
            };
            view! { <span>{encoding}</span><span>{t.line_ends().label()}</span> }
        })
    };
    let mode = move || {
        let m = mode_text(&ed.entry.get()?);
        // Without the letter that says it is a file.
        let m = m.get(1..).filter(|m| !m.is_empty())?.to_string();
        Some(view! { <span class="ed-mode">{m}</span> })
    };

    view! {
        <div
            class="ed-wrap"
            style:--ed-font=family
            style:--ed-size=size
            style:--ed-line=move || format!("{}px", ed.cell.get().0)
            style:--ed-gutter=move || format!("calc({}ch + {GUTTER_PX}px)", digits(count.get()))
            on:keydown=move |ev: web_sys::KeyboardEvent| ed.command_key(&ev)
            on:dragover=move |ev| no_files(&ev)
            on:drop=move |ev| no_files(&ev)
        >
            <div class="ed-bar">
                <span class="ed-unsaved" class:on=move || unsaved.get() aria-hidden="true"></span>
                <span class="ed-path" title=tip><span class="muted">{folder}</span><b>{name}</b></span>
                <span class="ed-state muted small" role="status">{state}</span>
                <button type="button" class="secondary ed-undo" title=undo_tip aria-label="Undo"
                    disabled=move || !can(CodeText::can_undo)
                    on:click=move |_| { ed.edit(CodeText::undo); ed.focus(); }>"\u{21b6}"</button>
                <button type="button" class="secondary ed-undo" title=redo_tip aria-label="Redo"
                    disabled=move || !can(CodeText::can_redo)
                    on:click=move |_| { ed.edit(CodeText::redo); ed.focus(); }>"\u{21b7}"</button>
                <button type="button" class="secondary" title=find_tip
                    disabled=move || !ed.loaded.get()
                    on:click=move |_| if ed.finding.get_untracked() { ed.close_find() } else { ed.open_find() }
                >"Find"</button>
                <button type="button" class="primary ed-save" title=save_tip
                    disabled=move || !unsaved.get() || ed.busy.get().is_some()
                    on:click=move |_| ed.save_only()>"Save"</button>
                <button type="button" class="secondary" title="More" aria-label="More" aria-haspopup="menu"
                    disabled=move || !ed.loaded.get()
                    on:click=open_menu>"\u{22ee}"</button>
            </div>
            {find}
            {error}
            <div class="ed-scroll" node_ref=ed.scroll
                on:scroll=move |_| if let Some(s) = ed.scroll.get_untracked() {
                    ed.top.set(f64::from(s.scroll_top()));
                }
            >
                <span class="ed-probe" node_ref=probe aria-hidden="true">{"m".repeat(100)}</span>
                <Show when=move || ed.loaded.get()>
                    <div
                        class="ed-page"
                        style:height=height
                        style:width=move || format!("calc(var(--ed-gutter) + {}ch)", widest.get() + 6)
                    >
                        <textarea
                            class="ed-area"
                            node_ref=ed.area
                            aria-label=label.clone()
                            wrap="off"
                            spellcheck="false"
                            autocapitalize="off"
                            autocomplete="off"
                            data-gramm="false"
                            on:keydown=move |ev: web_sys::KeyboardEvent| ed.text_key(&ev)
                            on:beforeinput=move |ev: web_sys::InputEvent| ed.before_input(&ev)
                            on:input=move |_| ed.typed()
                            on:select=move |_| ed.selected()
                            on:compositionstart=move |_| {
                                ed.composing.set_value(Some(ed.text.with_value(CodeText::version)));
                            }
                            on:compositionend=move |_| ed.composing.set_value(None)
                            on:scroll=move |_| if let Some(a) = ed.area.get_untracked() {
                                // The page scrolls, never the text in it.
                                a.set_scroll_left(0);
                                a.set_scroll_top(0);
                            }
                        ></textarea>
                        <div class="ed-lines" aria-hidden="true"
                            style:top=move || format!("{}px", PAD + window.get().0 as f64 * ed.cell.get().0)
                        >
                            <For each=move || rows.get() key=Row::clone children=|r: Row| view! {
                                <div class="ed-line" class:here=r.here>
                                    <span class="ed-num">{r.n + 1}</span>
                                    <span class="ed-code">
                                        {r.parts.into_iter().map(|(class, t)| if class.is_empty() {
                                            t.into_any()
                                        } else {
                                            view! { <span class=class>{t}</span> }.into_any()
                                        }).collect_view()}
                                    </span>
                                </div>
                            } />
                        </div>
                    </div>
                </Show>
            </div>
            <Show when=move || ed.loaded.get()>
                <div class="ed-foot">
                    <span>{place}</span>
                    {chosen}
                    <span class="spacer"></span>
                    <span>{move || ed.lang.get().label()}</span>
                    {kind}
                    {mode}
                </div>
            </Show>
            {menu}
        </div>
    }
}
