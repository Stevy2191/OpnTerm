// SPDX-License-Identifier: GPL-3.0-or-later
//! Files tabs (phase W5): a server's files over SFTP, on an SSH connection
//! of the tab's own through the relay (so they work without a terminal
//! open, as in the apps). A folder tree, the folder's listing, folder and
//! file operations, uploads from the file picker or by dropping files, and
//! downloads, one transfer at a time, with progress and cancel.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::modal::{Ask, ask_then};
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::connect::plan;
use opnterm_web_core::core::archive::{self, Dest, Format};
use opnterm_web_core::core::files::{
    ClickMode, Direction, FileEntry, FileKind, History, SortBy, TransferRow, TransferState,
    all_chosen, breadcrumbs, click_selection, delete_question, download_name, items_text,
    mode_text, remote_join, remote_parent, remote_resolve, selection_summary, shown_entries,
    size_text, toggle_all, transfers_summary,
};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::filetree::{FolderTree, check_name, replace_question, replaced};
use opnterm_web_core::server;
use opnterm_web_core::session::{self, Net, SftpConn};
use opnterm_web_core::sync::server_run::fallback_note;
use opnterm_web_core::transfer::{self, Saver};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;

use crate::app::Ctx;
use crate::terminal::{Place, Tab, TabState, Terms, page_ask};

thread_local! {
    /// The SFTP connection of each Files tab that has one.
    static CONNS: RefCell<HashMap<u32, Rc<SftpConn>>> = RefCell::new(HashMap::new());
    /// Approved requests (#110) of Files tabs not connected yet.
    static APPROVED: RefCell<HashMap<u32, Vec<uuid::Uuid>>> = RefCell::new(HashMap::new());
}

fn conn(id: u32) -> Option<Rc<SftpConn>> {
    CONNS.with(|c| c.borrow().get(&id).cloned())
}

/// Ends tab `id`'s connection, if it is a Files tab with one.
pub fn close(id: u32) {
    if let Some(c) = CONNS.with(|c| c.borrow_mut().remove(&id)) {
        leptos::task::spawn_local(async move { c.close().await });
    }
}

/// Shows the host's Files and opens the server file `path` in its editor
/// (the Scheduled jobs tool's Edit of a cron.d file or a timer).
pub(crate) fn edit_file(ctx: Ctx, workspace: WorkspaceId, host: HostId, path: String) {
    ctx.terms.edit_file.set(Some((host, path)));
    crate::frame::show_tool(
        ctx,
        workspace,
        host,
        opnterm_web_core::core::main_layout::ToolKind::Files,
    );
}

/// The biggest file the editor opens.
const EDIT_MAX: u64 = 1_000_000;

/// Opens the files of `host` in a new tab, where `place` says.
pub fn open_files(ctx: Ctx, terms: Terms, workspace: WorkspaceId, host: HostId, place: Place) {
    leptos::task::spawn_local(async move {
        open_files_now(ctx, terms, workspace, host, place).await;
    });
}

/// A pane narrower than this (px) shows the server's list only.
const NARROW: i32 = 820;

/// [`open_files`]: the tab, unless it could not be opened.
pub(crate) async fn open_files_now(
    ctx: Ctx,
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    place: Place,
) -> Option<u32> {
    if !ctx.server.get_untracked().is_ready() {
        ctx.error.set(Some(crate::text::NOT_READY.into()));
        return None;
    }
    let name = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten();
    let Some(name) = name else {
        ctx.error
            .set(Some("The vault is busy. Try again in a moment.".into()));
        return None;
    };
    ctx.error.set(None);
    // A rule may hold opening Files until someone approves (#110).
    let item = crate::approvals::Item::new(
        workspace,
        host,
        opnterm_web_core::proto::approvals::ActionKind::Files,
        "Open Files",
    );
    match crate::approvals::gate(ctx, vec![item]).await {
        Ok(ids) => Some(add_files_tab(terms, workspace, host, name, place, ids)),
        Err(why) => {
            ctx.error.set(Some(why));
            None
        }
    }
}

fn add_files_tab(
    terms: Terms,
    workspace: WorkspaceId,
    host: HostId,
    name: String,
    place: Place,
    approved: Vec<uuid::Uuid>,
) -> u32 {
    terms.add_tab(
        Tab {
            id: 0,
            title: name,
            workspace,
            host,
            state: TabState::Connecting,
            tmux: None,
            files: true,
            tmux_list: None,
            services: false,
            docker: false,
            run: None,
            server: None,
            parent: None,
        },
        place,
        move |id| {
            if !approved.is_empty() {
                APPROVED.with(|m| m.borrow_mut().insert(id, approved));
            }
        },
    )
}

/// What the tab's connection is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Connecting,
    Ready,
    Closed(String),
}

/// A name being typed: for a new folder, or a new name for an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Naming {
    NewFolder,
    Rename(String),
    /// The name of the archive to make of these entries.
    Compress(Vec<String>),
}

/// A copy waiting for its turn.
enum Job {
    Up {
        file: web_sys::File,
        path: String,
        dir: String,
    },
    Down {
        path: String,
        saver: Saver,
    },
    /// Several items (or a folder) of `dir`, as one .zip.
    DownZip {
        dir: String,
        items: Vec<FileEntry>,
        saver: Saver,
    },
}

/// One Files tab's state. Every field is a handle, so this is `Copy`.
#[derive(Clone, Copy)]
struct Fx {
    id: u32,
    workspace: WorkspaceId,
    host: HostId,
    ctx: Ctx,
    terms: Terms,
    phase: RwSignal<Phase>,
    /// Where the connection runs, when it is not plain: on the server, or
    /// from the tab because the server couldn't.
    note: RwSignal<Option<String>>,
    home: RwSignal<String>,
    cwd: RwSignal<String>,
    entries: RwSignal<Vec<FileEntry>>,
    loading: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    tree: RwSignal<FolderTree>,
    hidden: RwSignal<bool>,
    sort: RwSignal<(SortBy, bool)>,
    history: RwSignal<History>,
    naming: RwSignal<Option<Naming>>,
    name_text: RwSignal<String>,
    path_text: RwSignal<String>,
    transfers: RwSignal<Vec<TransferRow>>,
    waiting: RwSignal<HashSet<u64>>,
    jobs: StoredValue<VecDeque<(u64, Job)>, LocalStorage>,
    cancels: StoredValue<HashMap<u64, Rc<Cell<bool>>>, LocalStorage>,
    pumping: StoredValue<bool>,
    next_job: StoredValue<u64>,
    dropping: RwSignal<bool>,
    /// The chosen entries (by name), as the app's selection, and the one a
    /// Shift-click chooses from.
    selected: RwSignal<Vec<String>>,
    anchor: RwSignal<Option<String>>,
    /// The search field's text.
    query: RwSignal<String>,
    /// The person's choice; else the tree shows where there is room.
    show_tree: RwSignal<Option<bool>>,
    /// The path is being typed instead of shown as breadcrumbs.
    editing_path: RwSignal<bool>,
    /// The right-click menu: where, and for which entry.
    menu: RwSignal<Option<(f64, f64, FileEntry)>>,
    /// Compress's format.
    archive_format: RwSignal<Format>,
    /// "Compressing\u{2026}" while a Compress or Extract runs.
    busy: RwSignal<Option<String>>,
    /// The file open in the editor, its text and the text last saved.
    edit_path: RwSignal<Option<String>>,
    edit_text: RwSignal<String>,
    edit_saved: RwSignal<String>,
    edit_note: RwSignal<Option<(String, bool)>>,
    /// Both sides (this computer's picked files and the server's) or the
    /// server only.
    side_by_side: RwSignal<bool>,
    /// The pane is too narrow for more than the server's list (#148).
    narrow: RwSignal<bool>,
    /// Files picked or dropped on this computer's side, not yet sent.
    local: RwSignal<Vec<web_sys::File>>,
}

impl Fx {
    fn new(ctx: Ctx, terms: Terms, id: u32, workspace: WorkspaceId, host: HostId) -> Fx {
        Fx {
            id,
            workspace,
            host,
            ctx,
            terms,
            phase: RwSignal::new(Phase::Connecting),
            note: RwSignal::new(None),
            home: RwSignal::new(String::new()),
            cwd: RwSignal::new(String::new()),
            entries: RwSignal::new(Vec::new()),
            loading: RwSignal::new(false),
            error: RwSignal::new(None),
            tree: RwSignal::new(FolderTree::default()),
            hidden: RwSignal::new(false),
            sort: RwSignal::new((SortBy::Name, true)),
            history: RwSignal::new(History::default()),
            naming: RwSignal::new(None),
            name_text: RwSignal::new(String::new()),
            path_text: RwSignal::new(String::new()),
            transfers: RwSignal::new(Vec::new()),
            waiting: RwSignal::new(HashSet::new()),
            jobs: StoredValue::new_local(VecDeque::new()),
            cancels: StoredValue::new_local(HashMap::new()),
            pumping: StoredValue::new(false),
            next_job: StoredValue::new(1),
            dropping: RwSignal::new(false),
            selected: RwSignal::new(Vec::new()),
            anchor: RwSignal::new(None),
            query: RwSignal::new(String::new()),
            show_tree: RwSignal::new(None),
            narrow: RwSignal::new(false),
            editing_path: RwSignal::new(false),
            menu: RwSignal::new(None),
            archive_format: RwSignal::new(archive::COMPRESS[0]),
            busy: RwSignal::new(None),
            edit_path: RwSignal::new(None),
            edit_text: RwSignal::new(String::new()),
            edit_saved: RwSignal::new(String::new()),
            edit_note: RwSignal::new(None),
            side_by_side: RwSignal::new(crate::look::files_side_by_side()),
            local: RwSignal::new(Vec::new()),
        }
    }

    /// Whether the tab is still on the page (its state is dropped with it).
    fn alive(&self) -> bool {
        self.cwd.try_get_untracked().is_some()
    }

    fn set_phase(&self, p: Phase) {
        let state = match &p {
            Phase::Connecting => TabState::Connecting,
            Phase::Ready => TabState::Open,
            Phase::Closed(why) => TabState::Closed(why.clone()),
        };
        self.phase.set(p);
        self.terms.set_state(self.id, state);
    }

    /// The connection, or `None` with the tab marked disconnected.
    fn conn(&self) -> Option<Rc<SftpConn>> {
        let c = conn(self.id);
        if c.is_none() && matches!(self.phase.get_untracked(), Phase::Ready) {
            self.set_phase(Phase::Closed("Disconnected.".into()));
        }
        c
    }

    /// After a failed operation: is the connection gone? Then the tab says
    /// so (and offers Reconnect).
    fn check_lost(&self, c: &SftpConn) -> bool {
        match c.closed() {
            Some(why) => {
                CONNS.with(|m| m.borrow_mut().remove(&self.id));
                self.set_phase(Phase::Closed(why));
                true
            }
            None => false,
        }
    }

    fn connect(self) {
        self.set_phase(Phase::Connecting);
        self.error.set(None);
        let planned = self
            .ctx
            .with_workspace(self.workspace, |w| plan(w, self.host, &[]));
        let p = match planned {
            Some(Ok(p)) => p,
            Some(Err(e)) => return self.set_phase(Phase::Closed(e.to_string())),
            None => {
                return self.set_phase(Phase::Closed(
                    "The vault is busy. Try again in a moment.".into(),
                ));
            }
        };
        let Some(shared) = self
            .ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.shared()))
        else {
            return self.set_phase(Phase::Closed(
                "The vault is busy. Try again in a moment.".into(),
            ));
        };
        let net = Net {
            client: Rc::new(crate::app::client()),
            shared,
        };
        let ask = page_ask(self.ctx, self.terms, self.workspace, self.id);
        let approved = APPROVED
            .with(|m| m.borrow_mut().remove(&self.id))
            .unwrap_or_default();
        let approval = approved.first().copied();
        leptos::task::spawn_local(async move {
            let opened = if p.on_server {
                match server::open_sftp(&net, &p, ask.clone(), approval).await {
                    Ok(Ok(c)) => {
                        self.note.set(None);
                        Ok(c)
                    }
                    Ok(Err(why)) => {
                        self.note.set(why.map(|w| fallback_note(&w)));
                        session::open_sftp(&net, &p, ask).await
                    }
                    Err(e) => Err(e),
                }
            } else {
                self.note.set(None);
                session::open_sftp(&net, &p, ask).await
            };
            if !self.alive() {
                if let Ok(c) = opened {
                    c.close().await;
                }
                return;
            }
            if opened.is_ok() {
                crate::approvals::ran(self.ctx, approved);
            }
            let c = match opened {
                Ok(c) => Rc::new(c),
                Err(e) => return self.set_phase(Phase::Closed(e)),
            };
            let home = c.remote.home().await;
            if !self.alive() {
                c.close().await;
                return;
            }
            CONNS.with(|m| m.borrow_mut().insert(self.id, c.clone()));
            self.set_phase(Phase::Ready);
            // Back to the folder that was open, after a reconnect.
            let home = home.unwrap_or_else(|_| "/".into());
            self.home.set(home.clone());
            // Else the host's "Files open in" folder (#103), else home.
            let cwd = self.cwd.get_untracked();
            let own = self
                .ctx
                .with_workspace(self.workspace, |w| {
                    w.host(self.host)
                        .and_then(|h| h.settings.about.files_path.clone())
                })
                .flatten();
            let start = match (cwd.is_empty(), own) {
                (false, _) => cwd,
                (true, Some(p)) => remote_resolve(&p, &home, &home),
                (true, None) => home,
            };
            self.go(start, false);
        });
    }

    /// Lists `path` and shows it (`visit`: Back returns from it).
    fn go(self, path: String, visit: bool) {
        let Some(c) = self.conn() else { return };
        self.loading.set(true);
        leptos::task::spawn_local(async move {
            let listed = c.remote.list(&path).await;
            if !self.alive() {
                return;
            }
            self.loading.set(false);
            match listed {
                Ok(entries) => {
                    if visit {
                        let from = self.cwd.get_untracked();
                        self.history.update(|h| h.visit(&from, &path));
                    }
                    self.tree.update(|t| t.listed(&path, &entries));
                    self.entries.set(entries);
                    self.cwd.set(path.clone());
                    self.path_text.set(path.clone());
                    self.error.set(None);
                    self.naming.set(None);
                    self.clear_selection();
                    self.editing_path.set(false);
                    let missing = self
                        .tree
                        .try_update(|t| t.reveal(&path))
                        .unwrap_or_default();
                    for m in missing {
                        self.list_tree(&c, &m).await;
                    }
                }
                Err(e) => {
                    if !self.check_lost(&c) {
                        self.error.set(Some(e.0));
                    }
                }
            }
        });
    }

    /// Lists `path` for the tree only (an unreadable folder stays empty).
    async fn list_tree(self, c: &SftpConn, path: &str) {
        let entries = c.remote.list(path).await.unwrap_or_default();
        if self.alive() {
            self.tree.update(|t| t.listed(path, &entries));
        }
    }

    fn open_in_tree(self, path: String) {
        let needs = self.tree.try_update(|t| t.toggle(&path)).unwrap_or(false);
        if needs && let Some(c) = self.conn() {
            leptos::task::spawn_local(async move { self.list_tree(&c, &path).await });
        }
    }

    fn refresh(self) {
        let cwd = self.cwd.get_untracked();
        if !cwd.is_empty() {
            self.go(cwd, false);
        }
    }

    /// Runs `op` on the connection, then refreshes the listing; an error
    /// is shown above it.
    fn op<F, Fut>(self, op: F)
    where
        F: FnOnce(Rc<SftpConn>) -> Fut + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + 'static,
    {
        let Some(c) = self.conn() else { return };
        leptos::task::spawn_local(async move {
            let done = op(c.clone()).await;
            if !self.alive() {
                return;
            }
            match done {
                Ok(()) => self.refresh(),
                Err(e) => {
                    if !self.check_lost(&c) {
                        self.error.set(Some(e));
                    }
                }
            }
        });
    }

    fn submit_name(self) {
        let name = match check_name(&self.name_text.get_untracked()) {
            Ok(n) => n,
            Err(e) => return self.error.set(Some(e)),
        };
        let cwd = self.cwd.get_untracked();
        let taken = self
            .entries
            .with_untracked(|e| e.iter().any(|e| e.name == name));
        match self.naming.get_untracked() {
            Some(Naming::NewFolder) => {
                if taken {
                    return self
                        .error
                        .set(Some(format!("\u{201c}{name}\u{201d} already exists here.")));
                }
                let path = remote_join(&cwd, &name);
                self.op(move |c| async move { c.remote.mkdir(&path).await.map_err(|e| e.0) });
            }
            Some(Naming::Rename(old)) => {
                if old == name {
                    self.naming.set(None);
                    return;
                }
                if taken {
                    return self
                        .error
                        .set(Some(format!("\u{201c}{name}\u{201d} already exists here.")));
                }
                let (from, to) = (remote_join(&cwd, &old), remote_join(&cwd, &name));
                self.tree.update(|t| t.forget(&from));
                self.op(move |c| async move { c.remote.rename(&from, &to).await.map_err(|e| e.0) });
            }
            Some(Naming::Compress(item)) => {
                match archive::compress_command(
                    &cwd,
                    &item,
                    &name,
                    self.archive_format.get_untracked(),
                ) {
                    Ok(cmd) => self.run_archive(cmd, "Compressing\u{2026}", Some(name)),
                    Err(e) => self.error.set(Some(e.into())),
                }
            }
            None => {}
        }
    }

    fn start_compress(self, items: &[FileEntry]) {
        let f = self.archive_format.get_untracked();
        let names: Vec<String> = items.iter().map(|e| e.name.clone()).collect();
        self.name_text.set(archive::archive_name(&names, f));
        self.error.set(None);
        self.naming.set(Some(Naming::Compress(names)));
    }

    /// Another format chosen: the suggested name follows it, unless typed.
    fn set_format(self, f: Format) {
        let old = self.archive_format.get_untracked();
        if let Some(Naming::Compress(item)) = self.naming.get_untracked()
            && self.name_text.get_untracked() == archive::archive_name(&item, old)
        {
            self.name_text.set(archive::archive_name(&item, f));
        }
        self.archive_format.set(f);
    }

    fn extract(self, e: &FileEntry, dest: Dest) {
        let select = match &dest {
            Dest::Folder(f) => Some(f.clone()),
            Dest::Here => None,
        };
        match archive::extract_command(&self.cwd.get_untracked(), &e.name, &dest) {
            Ok(cmd) => self.run_archive(cmd, "Extracting\u{2026}", select),
            Err(e) => self.error.set(Some(e.into())),
        }
    }

    /// Runs a Compress or Extract command, then refreshes the listing and
    /// selects `select`; what went wrong is shown above the list.
    fn run_archive(self, cmd: String, busy: &str, select: Option<String>) {
        let Some(c) = self.conn() else { return };
        self.error.set(None);
        self.busy.set(Some(busy.to_string()));
        leptos::task::spawn_local(async move {
            let ended = c.archive(&cmd).await;
            if !self.alive() {
                return;
            }
            self.busy.set(None);
            let why = ended.message();
            if why.is_some() && self.check_lost(&c) {
                return;
            }
            // Extracting may have written some files even when it failed.
            self.relist(&c).await;
            if !self.alive() {
                return;
            }
            match why {
                None => {
                    self.naming.set(None);
                    if let Some(name) = select {
                        self.select_one(name);
                    }
                }
                // The name form stays open, to choose another name.
                Some(why) => self.error.set(Some(why)),
            }
        });
    }

    /// Lists the open folder again, keeping the selection, the name form
    /// and any error (unlike [`Self::go`]).
    async fn relist(self, c: &SftpConn) {
        let path = self.cwd.get_untracked();
        if let Ok(entries) = c.remote.list(&path).await
            && self.alive()
        {
            self.tree.update(|t| t.listed(&path, &entries));
            self.entries.set(entries);
        }
    }

    /// Whether the folder tree shows: as chosen, else where there is room.
    fn tree_open(self) -> bool {
        self.show_tree.get().unwrap_or(!self.narrow.get())
    }

    /// The entries shown: without hidden ones (unless asked for) and those
    /// the search leaves out, in the order chosen.
    fn shown(&self) -> Vec<FileEntry> {
        let (by, asc) = self.sort.get();
        let q = self.query.get();
        self.entries
            .with(|e| shown_entries(e, self.hidden.get(), &q, by, asc))
    }

    /// The chosen entries. Only what the list shows counts, so nothing out
    /// of sight is deleted.
    fn chosen(&self) -> Vec<FileEntry> {
        let mut shown = self.shown();
        self.selected
            .with(|s| shown.retain(|e| s.contains(&e.name)));
        shown
    }

    /// The chosen entry, when it is the only one.
    fn chosen_one(&self) -> Option<FileEntry> {
        let mut c = self.chosen();
        if c.len() == 1 { c.pop() } else { None }
    }

    fn select_one(&self, name: String) {
        self.anchor.set(Some(name.clone()));
        self.selected.set(vec![name]);
    }

    fn clear_selection(&self) {
        self.anchor.set(None);
        self.selected.set(Vec::new());
    }

    /// A click on `name`: alone, added or removed, or everything from the
    /// last click to it.
    fn click(&self, name: &str, mode: ClickMode) {
        let names = |v: Vec<FileEntry>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
        let (chosen, order) = (names(self.chosen()), names(self.shown()));
        let anchor = self.anchor.get_untracked();
        let (chosen, anchor) = click_selection(&chosen, anchor.as_deref(), &order, name, mode);
        self.selected.set(chosen);
        self.anchor.set(anchor);
    }

    /// Opens the server file `path` in the editor.
    fn edit(self, path: String) {
        let Some(c) = self.conn() else { return };
        self.edit_text.set(String::new());
        self.edit_saved.set(String::new());
        self.edit_note.set(Some(("Reading\u{2026}".into(), false)));
        self.edit_path.set(Some(path.clone()));
        leptos::task::spawn_local(async move {
            let r = transfer::read_text(&c.remote, &path, EDIT_MAX).await;
            if !self.alive() || self.edit_path.get_untracked().as_deref() != Some(path.as_str()) {
                return;
            }
            match r {
                Ok(t) => {
                    self.edit_saved.set(t.clone());
                    self.edit_text.set(t);
                    self.edit_note.set(None);
                }
                Err(e) => self.edit_note.set(Some((e, true))),
            }
        });
    }

    fn edit_dirty(self) -> bool {
        self.edit_text.get() != self.edit_saved.get()
    }

    fn save_edit(self) {
        let (Some(path), Some(c)) = (self.edit_path.get_untracked(), self.conn()) else {
            return;
        };
        let text = self.edit_text.get_untracked();
        self.edit_note.set(Some(("Saving\u{2026}".into(), false)));
        leptos::task::spawn_local(async move {
            let r = transfer::write_text(&c.remote, &path, &text).await;
            if !self.alive() {
                return;
            }
            match r {
                Ok(()) => {
                    self.edit_saved.set(text);
                    self.edit_note.set(Some((format!("Saved {path}."), false)));
                    self.refresh();
                }
                Err(e) => self.edit_note.set(Some((e, true))),
            }
        });
    }

    fn close_edit(self) {
        let leave = move || {
            self.edit_path.set(None);
            self.edit_note.set(None);
        };
        if self.edit_dirty() {
            ask_then(
                Ask::new(
                    "Discard your changes?",
                    "The file has changes that were not saved.",
                    "Discard",
                    true,
                ),
                leave,
            );
        } else {
            leave();
        }
    }

    fn start_rename(self, e: &FileEntry) {
        self.name_text.set(e.name.clone());
        self.naming.set(Some(Naming::Rename(e.name.clone())));
    }

    /// Opens a folder, or downloads a file (a double click, Open).
    fn open(self, e: FileEntry) {
        if e.kind == FileKind::Folder {
            self.go(remote_join(&self.cwd.get_untracked(), &e.name), true);
        } else {
            self.download(e);
        }
    }

    /// Deletes `items` after asking once. One that can't be deleted doesn't
    /// stop the others; what went wrong is shown.
    fn delete(self, items: Vec<FileEntry>) {
        if items.is_empty() {
            return;
        }
        let names: Vec<String> = items.iter().map(|e| e.name.clone()).collect();
        let is_folder = |e: &FileEntry| e.kind == FileKind::Folder && e.link_target.is_none();
        let folders = items.iter().filter(|e| is_folder(e)).count();
        let (title, body) = delete_question(&names, folders);
        let cwd = self.cwd.get_untracked();
        let targets: Vec<(String, bool)> = items
            .iter()
            .map(|e| (remote_join(&cwd, &e.name), is_folder(e)))
            .collect();
        ask_then(Ask::new(&title, &body, "Delete", true), move || {
            let Some(c) = self.alive().then(|| self.conn()).flatten() else {
                return;
            };
            self.error.set(None);
            self.busy.set(Some("Deleting\u{2026}".into()));
            leptos::task::spawn_local(async move {
                let mut failed: Vec<String> = Vec::new();
                for (path, folder) in &targets {
                    let done = c.remote.remove(path, *folder).await;
                    if !self.alive() {
                        return;
                    }
                    match done {
                        Ok(()) => self.tree.update(|t| t.forget(path)),
                        Err(e) => {
                            if self.check_lost(&c) {
                                self.busy.set(None);
                                return;
                            }
                            failed.push(e.0);
                        }
                    }
                }
                self.busy.set(None);
                self.relist(&c).await;
                if !self.alive() {
                    return;
                }
                if let Some(first) = failed.first() {
                    self.error.set(Some(match failed.len() {
                        1 => first.clone(),
                        n => format!("{n} items were not deleted. {first}"),
                    }));
                }
            });
        });
    }

    /// Saves `items` on this computer: one file as it is, a folder or
    /// several items as one .zip.
    fn download_all(self, items: Vec<FileEntry>) {
        match items.as_slice() {
            [] => return,
            [one] if one.kind != FileKind::Folder => return self.download(one.clone()),
            _ => {}
        }
        let dir = self.cwd.get_untracked();
        let names: Vec<String> = items.iter().map(|e| e.name.clone()).collect();
        let name = download_name(&dir, &names);
        // The size is known when no folder is among them.
        let total = items
            .iter()
            .map(|e| e.size.filter(|_| !e.is_folder()))
            .sum::<Option<u64>>();
        leptos::task::spawn_local(async move {
            match Saver::choose(&name, total).await {
                Ok(Some(saver)) => {
                    if self.alive() {
                        let job = Job::DownZip { dir, items, saver };
                        self.queue(&name, Direction::Download, total, job);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    if self.alive() {
                        self.error.set(Some(err));
                    }
                }
            }
        });
    }

    fn download(self, e: FileEntry) {
        let path = remote_join(&self.cwd.get_untracked(), &e.name);
        // The save picker first, while the click still counts.
        leptos::task::spawn_local(async move {
            match Saver::choose(&e.name, e.size).await {
                Ok(Some(saver)) => {
                    if self.alive() {
                        self.queue(
                            &e.name,
                            Direction::Download,
                            e.size,
                            Job::Down { path, saver },
                        );
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    if self.alive() {
                        self.error.set(Some(err));
                    }
                }
            }
        });
    }

    fn upload(self, files: Vec<web_sys::File>) {
        if files.is_empty() || self.conn().is_none() {
            return;
        }
        let dir = self.cwd.get_untracked();
        let names: Vec<String> = files.iter().map(|f| f.name()).collect();
        let clash = self.entries.with_untracked(|e| replaced(&names, e));
        if !clash.is_empty() {
            ask_then(
                Ask::text(&replace_question(&clash), "Replace", true),
                move || {
                    if self.alive() {
                        self.send_files(files, dir);
                    }
                },
            );
            return;
        }
        self.send_files(files, dir);
    }

    /// Queues `files` for upload into `dir`.
    fn send_files(self, files: Vec<web_sys::File>, dir: String) {
        for f in files {
            let name = f.name();
            let size = f.size() as u64;
            let path = remote_join(&dir, &name);
            self.queue(
                &name,
                Direction::Upload,
                Some(size),
                Job::Up {
                    file: f,
                    path,
                    dir: dir.clone(),
                },
            );
        }
    }

    fn queue(self, name: &str, direction: Direction, total: Option<u64>, job: Job) {
        let id = self.next_job.get_value();
        self.next_job.set_value(id + 1);
        self.transfers.update(|t| {
            t.push(TransferRow {
                id,
                name: name.to_string(),
                direction,
                done: 0,
                total,
                state: TransferState::Running,
            })
        });
        self.waiting.update(|w| {
            w.insert(id);
        });
        self.cancels.update_value(|c| {
            c.insert(id, Rc::new(Cell::new(false)));
        });
        self.jobs.update_value(|j| j.push_back((id, job)));
        self.pump();
    }

    fn set_row(&self, id: u64, f: impl FnOnce(&mut TransferRow)) {
        self.transfers.update(|t| {
            if let Some(r) = t.iter_mut().find(|r| r.id == id) {
                f(r);
            }
        });
    }

    /// Runs the queued copies, one at a time.
    fn pump(self) {
        if self.pumping.get_value() {
            return;
        }
        self.pumping.set_value(true);
        leptos::task::spawn_local(async move {
            loop {
                if !self.alive() {
                    return;
                }
                let Some((id, job)) = self.jobs.try_update_value(|j| j.pop_front()).flatten()
                else {
                    break;
                };
                self.waiting.update(|w| {
                    w.remove(&id);
                });
                let cancel = self
                    .cancels
                    .with_value(|c| c.get(&id).cloned())
                    .unwrap_or_default();
                let progress = move |n: u64| self.set_row(id, |r| r.done = n);
                let c = conn(self.id);
                let (result, refresh) = match (job, c) {
                    (Job::Down { saver, .. } | Job::DownZip { saver, .. }, _) if cancel.get() => {
                        saver.abort().await;
                        (Err("Cancelled".to_string()), None)
                    }
                    (_, _) if cancel.get() => (Err("Cancelled".to_string()), None),
                    (Job::Down { saver, .. } | Job::DownZip { saver, .. }, None) => {
                        saver.abort().await;
                        (Err("Disconnected.".to_string()), None)
                    }
                    (Job::Up { .. }, None) => (Err("Disconnected.".to_string()), None),
                    (Job::Down { path, saver }, Some(c)) => (
                        transfer::download(&c.remote, &path, saver, &progress, &cancel).await,
                        None,
                    ),
                    (Job::DownZip { dir, items, saver }, Some(c)) => (
                        transfer::download_zip(&c.remote, &dir, &items, saver, &progress, &cancel)
                            .await,
                        None,
                    ),
                    (Job::Up { file, path, dir }, Some(c)) => (
                        transfer::upload(&c.remote, &file, &path, &progress, &cancel).await,
                        Some(dir),
                    ),
                };
                if !self.alive() {
                    return;
                }
                self.cancels.update_value(|c| {
                    c.remove(&id);
                });
                self.set_row(id, |r| {
                    r.state = match &result {
                        Ok(n) => {
                            r.done = *n;
                            r.total = Some(*n);
                            TransferState::Done
                        }
                        Err(e) if transfer::is_cancelled(e) => TransferState::Cancelled,
                        Err(e) => TransferState::Failed(e.clone()),
                    }
                });
                if let Some(c) = conn(self.id)
                    && result.is_err()
                {
                    self.check_lost(&c);
                }
                if refresh.is_some_and(|d| d == self.cwd.get_untracked()) {
                    self.refresh();
                }
            }
            self.pumping.set_value(false);
        });
    }

    fn cancel(&self, id: u64) {
        self.cancels.with_value(|c| {
            if let Some(c) = c.get(&id) {
                c.set(true);
            }
        });
    }
}

/// The files of a dropped item list (folders are skipped: the browser does
/// not upload them yet); the second value counts the folders.
fn dropped(ev: &web_sys::DragEvent) -> (Vec<web_sys::File>, usize) {
    let Some(items) = ev.data_transfer().map(|d| d.items()) else {
        return (Vec::new(), 0);
    };
    let (mut files, mut folders) = (Vec::new(), 0);
    for i in 0..items.length() {
        let Some(item) = items.get(i) else { continue };
        if item.kind() != "file" {
            continue;
        }
        let is_dir = item
            .webkit_get_as_entry()
            .ok()
            .flatten()
            .is_some_and(|e| e.is_directory());
        if is_dir {
            folders += 1;
        } else if let Ok(Some(f)) = item.get_as_file() {
            files.push(f);
        }
    }
    (files, folders)
}

fn picked(input: &web_sys::HtmlInputElement) -> Vec<web_sys::File> {
    let mut out = Vec::new();
    if let Some(list) = input.files() {
        for i in 0..list.length() {
            if let Some(f) = list.get(i) {
                out.push(f);
            }
        }
    }
    // The same file can be picked again.
    input.set_value("");
    out
}

fn modified_text(secs: Option<u64>) -> String {
    secs.map(|s| browser::local_time(s as i64 * 1000))
        .unwrap_or_default()
}

fn names(entries: Vec<FileEntry>) -> Vec<String> {
    entries.into_iter().map(|e| e.name).collect()
}

/// What a click does to the selection: Shift chooses a range, Ctrl or ⌘
/// (and a tick box) adds or removes the row, else it is chosen alone.
fn click_mode(ev: &web_sys::MouseEvent, tick_box: bool) -> ClickMode {
    if ev.shift_key() {
        ClickMode::Range
    } else if tick_box || ev.ctrl_key() || ev.meta_key() {
        ClickMode::Toggle
    } else {
        ClickMode::Single
    }
}

/// "Name ↑", "Size ↓", as the app's sort menu.
fn sort_label(by: SortBy, ascending: bool) -> String {
    format!(
        "{} {}",
        by.label(),
        if ascending { "\u{2191}" } else { "\u{2193}" }
    )
}

/// A Files tab, as the app's: the toolbar (Upload…, Download, New folder,
/// Rename, Delete, Show hidden files), the navigation row (Back, Forward,
/// Up, Refresh, the breadcrumbs, search and sort), the folder tree and the
/// list, whose rows have a right-click menu.
#[component]
pub fn FilesView(id: u32, workspace: WorkspaceId, host: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let fx = Fx::new(ctx, terms, id, workspace, host);
    fx.connect();
    let picker: NodeRef<leptos::html::Input> = NodeRef::new();
    let local_picker: NodeRef<leptos::html::Input> = NodeRef::new();
    // A file the Scheduled jobs tool wants edited.
    Effect::new(move |_| {
        let Some((h, path)) = terms.edit_file.get() else {
            return;
        };
        if h == host && terms.active.get() == Some(id) && fx.phase.get() == Phase::Ready {
            terms.edit_file.set(None);
            fx.edit(path);
        }
    });
    // By the pane's width, not the window's.
    let wrap: NodeRef<leptos::html::Div> = NodeRef::new();
    let watching = StoredValue::new_local(None::<(web_sys::ResizeObserver, Closure<dyn FnMut()>)>);
    Effect::new(move || {
        let Some(el) = wrap.get() else { return };
        let on_size = Closure::<dyn FnMut()>::new(move || {
            // 0 while another tab is in front.
            let width = wrap.get_untracked().map_or(0, |w| w.offset_width());
            let narrow = width < NARROW;
            if width > 0 && fx.narrow.get_untracked() != narrow {
                fx.narrow.set(narrow);
                fx.show_tree.set(None);
            }
        });
        if let Ok(o) = web_sys::ResizeObserver::new(on_size.as_ref().unchecked_ref()) {
            o.observe(&el);
            watching.set_value(Some((o, on_size)));
        }
    });
    on_cleanup(move || {
        if let Some((o, _)) = watching.try_update_value(Option::take).flatten() {
            o.disconnect();
        }
    });
    let host_name = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten()
        .unwrap_or_default();

    let closed = move || match fx.phase.get() {
        Phase::Closed(why) => Some(why),
        _ => None,
    };
    let ready = move || fx.phase.get() == Phase::Ready;
    let shown = move || fx.shown();
    let none_chosen = move || fx.chosen().is_empty();
    // The one file chosen, for what works on a single file.
    let one_file = move || fx.chosen_one().filter(|e| e.kind == FileKind::File);
    let tool_upload = move |_| {
        if let Some(i) = picker.get() {
            i.click();
        }
    };
    let row = move |e: FileEntry| {
        let name = e.name.clone();
        let is_folder = e.kind == FileKind::Folder;
        let label = match &e.link_target {
            Some(t) => format!("{name} \u{2192} {t}"),
            None => name.clone(),
        };
        let selected = {
            let n = name.clone();
            move || fx.selected.with(|s| s.contains(&n))
        };
        let (pick, tick, menu_pick) = (name.clone(), name.clone(), name.clone());
        let (dbl, menu_e, ticked) = (e.clone(), e.clone(), selected.clone());
        let tick_label = format!("Select {name}");
        view! {
            <tr
                class="frow"
                class:selected=selected.clone()
                aria-selected=move || selected().to_string()
                on:click=move |ev: web_sys::MouseEvent| fx.click(&pick, click_mode(&ev, false))
                on:dblclick=move |_| fx.open(dbl.clone())
                on:contextmenu=move |ev: web_sys::MouseEvent| {
                    ev.prevent_default();
                    // On one of several chosen, the menu is for all of them.
                    if !fx.selected.with_untracked(|s| s.contains(&menu_pick)) {
                        fx.select_one(menu_pick.clone());
                    }
                    fx.menu.set(Some((f64::from(ev.client_x()), f64::from(ev.client_y()), menu_e.clone())));
                }
            >
                <td class="ftick" on:dblclick=move |ev| ev.stop_propagation()>
                    <input
                        type="checkbox"
                        aria-label=tick_label
                        prop:checked=ticked
                        on:click=move |ev: web_sys::MouseEvent| {
                            ev.stop_propagation();
                            fx.click(&tick, click_mode(&ev, true));
                        }
                    />
                </td>
                <td class="fname">
                    <span class=if is_folder { "ficon folder" } else { "ficon file" } aria-hidden="true"></span>
                    <span class="fname-text">{label}</span>
                </td>
                <td class="num">{size_text(&e)}</td>
                <td class="small">{modified_text(e.modified)}</td>
                <td class="mono small">{mode_text(&e)}</td>
            </tr>
        }
    };
    // The right-click menu of an entry: Open, Download, Rename…, Delete….
    // On several, only what works on all of them.
    let item_menu = move || {
        fx.menu.get().map(|(x, y, e)| {
            let all = StoredValue::new(fx.chosen());
            let single = all.with_value(|a| a.len() < 2);
            let close = move || fx.menu.set(None);
            let (open_e, ren_e, here_e, into_e) = (e.clone(), e.clone(), e.clone(), e.clone());
            let is_file = e.kind == FileKind::File;
            let archive_file = single && is_file && Format::of(&e.name).is_some();
            let folder = archive::folder_name(&e.name);
            let into_label = format!("Extract to \u{201c}{folder}\u{201d}");
            view! {
                <div class="menu-backdrop" on:click=move |_| close() on:contextmenu=move |ev| {
                    ev.prevent_default();
                    close();
                }></div>
                <div class="menu file-menu" role="menu" style:left=format!("{x}px") style:top=format!("{y}px")>
                    {single.then(|| view! {
                        <button type="button" role="menuitem" class="menu-item" on:click=move |_| {
                            close();
                            fx.open(open_e.clone());
                        }>"Open"</button>
                    })}
                    <button type="button" role="menuitem" class="menu-item" on:click=move |_| {
                        close();
                        fx.download_all(all.get_value());
                    }>"Download"</button>
                    {single.then(|| view! {
                        <button type="button" role="menuitem" class="menu-item" on:click=move |_| {
                            close();
                            fx.start_rename(&ren_e);
                        }>"Rename\u{2026}"</button>
                    })}
                    {view! {
                        <div class="menu-line" role="separator"></div>
                        <button type="button" role="menuitem" class="menu-item" on:click=move |_| {
                            close();
                            fx.start_compress(&all.get_value());
                        }>"Compress\u{2026}"</button>
                        {archive_file.then(|| {
                            let folder = folder.clone();
                            let into_e = into_e.clone();
                            let here_e = here_e.clone();
                            view! {
                                <button type="button" role="menuitem" class="menu-item" on:click=move |_| {
                                    close();
                                    fx.extract(&here_e, Dest::Here);
                                }>"Extract here"</button>
                                <button type="button" role="menuitem" class="menu-item" on:click=move |_| {
                                    close();
                                    fx.extract(&into_e, Dest::Folder(folder.clone()));
                                }>{into_label.clone()}</button>
                            }
                        })}
                    }}
                    <div class="menu-line" role="separator"></div>
                    <button type="button" role="menuitem" class="menu-item danger" on:click=move |_| {
                        close();
                        fx.delete(all.get_value());
                    }>"Delete\u{2026}"</button>
                </div>
            }
        })
    };
    let path_input: NodeRef<leptos::html::Input> = NodeRef::new();
    Effect::new(move |_| {
        if fx.editing_path.get()
            && let Some(i) = path_input.get()
        {
            let _ = i.focus();
            i.select();
        }
    });
    let nav_btn = move |label: &'static str, tip: &'static str| {
        view! { <span class="sr-only">{tip}</span><span aria-hidden="true">{label}</span> }
    };

    let locals = move || fx.local.get().into_iter().enumerate().collect::<Vec<_>>();
    let editor = move || {
        let path = fx.edit_path.get()?;
        Some(view! {
            <div class="file-editor" role="dialog" aria-label="Edit file">
                <div class="file-editor-bar">
                    <b class="mono file-editor-path">{path}</b>
                    <span class="spacer"></span>
                    {move || fx.edit_note.get().map(|(t, err)| view! {
                        <span class=if err { "err small" } else { "muted small" } role="status">{t}</span>
                    })}
                    <button
                        type="button"
                        class="file-editor-save"
                        disabled=move || !fx.edit_dirty()
                        on:click=move |_| fx.save_edit()
                    >
                        "Save"
                    </button>
                    <button type="button" class="secondary" on:click=move |_| fx.close_edit()>
                        "Close"
                    </button>
                </div>
                <textarea
                    class="file-editor-text mono"
                    spellcheck="false"
                    aria-label="File text"
                    prop:value=move || fx.edit_text.get()
                    on:input=move |ev| fx.edit_text.set(event_target_value(&ev))
                ></textarea>
            </div>
        })
    };
    view! {
        <div class="files-wrap" class:files-narrow=move || fx.narrow.get() node_ref=wrap>
            {editor}
            <Show when=move || closed().is_some()>
                <div class="term-bar" role="status">
                    <span class="muted small">{move || closed()}</span>
                    <button on:click=move |_| fx.connect()>"Reconnect"</button>
                    <button class="secondary" on:click=move |_| terms.close(id)>"Close"</button>
                </div>
            </Show>
            <Show when=move || fx.phase.get() == Phase::Connecting>
                <p class="muted files-connecting" role="status">"Connecting\u{2026}"</p>
            </Show>
            <Show when=ready>
                <div class="files-tools">
                    <button type="button" class="secondary" title="Choose files on this computer to copy to the server folder" on:click=tool_upload>
                        "Upload"
                    </button>
                    <button
                        type="button"
                        class="secondary"
                        title="Copy what you selected to this computer. Several items, or a folder, come as one .zip"
                        disabled=none_chosen
                        on:click=move |_| fx.download_all(fx.chosen())
                    >
                        "Download"
                    </button>
                    <button
                        type="button"
                        class="secondary"
                        on:click=move |_| {
                            fx.name_text.set(String::new());
                            fx.naming.set(Some(Naming::NewFolder));
                        }
                    >
                        "New folder"
                    </button>
                    <button
                        type="button"
                        class="secondary file-edit-btn"
                        title="Edit the selected server file here"
                        disabled=move || one_file().is_none()
                        on:click=move |_| {
                            if let Some(e) = one_file() {
                                fx.edit(remote_join(&fx.cwd.get_untracked(), &e.name));
                            }
                        }
                    >
                        "Edit"
                    </button>
                    <button
                        type="button"
                        class="secondary"
                        disabled=move || fx.chosen_one().is_none()
                        on:click=move |_| {
                            if let Some(e) = fx.chosen_one() {
                                fx.start_rename(&e);
                            }
                        }
                    >
                        "Rename"
                    </button>
                    <button
                        type="button"
                        class="secondary danger-text"
                        title="Delete what you selected on the server"
                        disabled=none_chosen
                        on:click=move |_| fx.delete(fx.chosen())
                    >
                        "Delete"
                    </button>
                    <input
                        type="file"
                        multiple
                        class="hidden"
                        node_ref=picker
                        on:change=move |ev| {
                            let input: web_sys::HtmlInputElement = event_target(&ev);
                            fx.upload(picked(&input));
                        }
                    />
                    <span class="spacer"></span>
                    <div
                        class="segs files-layout"
                        class:hidden=move || fx.narrow.get()
                        role="group"
                        aria-label="Layout"
                    >
                        <button
                            type="button"
                            class="seg"
                            class:on=move || fx.side_by_side.get()
                            on:click=move |_| {
                                fx.side_by_side.set(true);
                                crate::look::set_files_side_by_side(true);
                            }
                        >
                            "Side by side"
                        </button>
                        <button
                            type="button"
                            class="seg"
                            class:on=move || !fx.side_by_side.get()
                            on:click=move |_| {
                                fx.side_by_side.set(false);
                                crate::look::set_files_side_by_side(false);
                            }
                        >
                            "Server only"
                        </button>
                    </div>
                    <label class="check small">
                        <input
                            type="checkbox"
                            prop:checked=move || fx.hidden.get()
                            on:change=move |ev| fx.hidden.set(event_target_checked(&ev))
                        />
                        "Show hidden files"
                    </label>
                </div>
                <div class="files-nav" data-path=move || fx.cwd.get()>
                    <span class="files-host">
                        <span class="dot ok" aria-hidden="true"></span>
                        {host_name.clone()}
                    </span>
                    <button
                        type="button"
                        class="icon-btn tree-toggle"
                        class:on=move || fx.tree_open()
                        title="Show or hide the folder tree"
                        aria-pressed=move || fx.tree_open().to_string()
                        on:click=move |_| fx.show_tree.set(Some(!untrack(|| fx.tree_open())))
                    >
                        {crate::frame::sidebar_icon()}
                    </button>
                    <button
                        type="button"
                        class="icon-btn nav-back"
                        title="Back"
                        disabled=move || !fx.history.with(|h| h.can_back())
                        on:click=move |_| {
                            let cur = fx.cwd.get_untracked();
                            if let Some(to) = fx.history.try_update(|h| h.back(&cur)).flatten() {
                                fx.go(to, false);
                            }
                        }
                    >
                        {nav_btn("\u{2039}", "Back")}
                    </button>
                    <button
                        type="button"
                        class="icon-btn nav-forward"
                        title="Forward"
                        disabled=move || !fx.history.with(|h| h.can_forward())
                        on:click=move |_| {
                            let cur = fx.cwd.get_untracked();
                            if let Some(to) = fx.history.try_update(|h| h.forward(&cur)).flatten() {
                                fx.go(to, false);
                            }
                        }
                    >
                        {nav_btn("\u{203a}", "Forward")}
                    </button>
                    <button
                        type="button"
                        class="icon-btn nav-up"
                        title="Up one folder"
                        disabled=move || fx.cwd.get() == "/"
                        on:click=move |_| fx.go(remote_parent(&fx.cwd.get_untracked()), true)
                    >
                        {nav_btn("\u{2191}", "Up one folder")}
                    </button>
                    <button type="button" class="icon-btn nav-refresh" title="Refresh" on:click=move |_| fx.refresh()>
                        {nav_btn("\u{21bb}", "Refresh")}
                    </button>
                    <Show
                        when=move || fx.editing_path.get()
                        fallback=move || view! {
                            <nav class="crumbs mono" aria-label="Folder path">
                                {move || {
                                    breadcrumbs(&fx.cwd.get())
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, (name, path))| view! {
                                            {(i > 1).then(|| view! { <span class="crumb-sep" aria-hidden="true">"\u{203a}"</span> })}
                                            <button type="button" class="crumb" on:click=move |_| fx.go(path.clone(), true)>
                                                {name}
                                            </button>
                                        })
                                        .collect_view()
                                }}
                                <button
                                    type="button"
                                    class="crumb-edit"
                                    title="Type a path"
                                    aria-label="Type a path"
                                    on:click=move |_| {
                                        fx.path_text.set(fx.cwd.get_untracked());
                                        fx.editing_path.set(true);
                                    }
                                ></button>
                            </nav>
                        }
                    >
                        <form
                            class="path"
                            on:submit=move |ev| {
                                ev.prevent_default();
                                let to = remote_resolve(
                                    &fx.path_text.get_untracked(),
                                    &fx.cwd.get_untracked(),
                                    &fx.home.get_untracked(),
                                );
                                fx.go(to, true);
                            }
                        >
                            <input
                                aria-label="Folder"
                                class="mono"
                                node_ref=path_input
                                prop:value=move || fx.path_text.get()
                                on:input=move |ev| fx.path_text.set(event_target_value(&ev))
                                on:blur=move |_| fx.editing_path.set(false)
                                on:keydown=move |ev: web_sys::KeyboardEvent| {
                                    if ev.key() == "Escape" {
                                        ev.prevent_default();
                                        fx.editing_path.set(false);
                                    }
                                }
                            />
                        </form>
                    </Show>
                    <input
                        class="files-search"
                        type="search"
                        placeholder="Search files\u{2026}"
                        aria-label="Search files"
                        prop:value=move || fx.query.get()
                        on:input=move |ev| fx.query.set(event_target_value(&ev))
                    />
                    <select
                        class="files-sort"
                        aria-label="Sort"
                        on:change=move |ev| {
                            let v = event_target_value(&ev);
                            let pick = SortBy::ALL
                                .into_iter()
                                .flat_map(|by| [(by, true), (by, false)])
                                .find(|(by, asc)| sort_label(*by, *asc) == v);
                            if let Some(p) = pick {
                                fx.sort.set(p);
                            }
                        }
                    >
                        {SortBy::ALL
                            .into_iter()
                            .flat_map(|by| [(by, true), (by, false)])
                            .map(|(by, asc)| {
                                let label = sort_label(by, asc);
                                view! {
                                    <option value=label.clone() selected=move || fx.sort.get() == (by, asc)>
                                        {format!("Sort: {label}")}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </div>
                <div class="files-main" class:no-tree=move || !fx.tree_open()>
                    <Show when=move || fx.side_by_side.get() && !fx.narrow.get() && !terms.phone.get()>
                        <section class="local-pane" aria-label="This computer">
                            <div class="local-head">
                                <b>"This computer"</b>
                                <span class="muted small">"files you pick or drop"</span>
                                <span class="spacer"></span>
                                <button
                                    type="button"
                                    class="secondary small"
                                    on:click=move |_| {
                                        if let Some(i) = local_picker.get() {
                                            i.click();
                                        }
                                    }
                                >
                                    "Choose files\u{2026}"
                                </button>
                                <input
                                    type="file"
                                    multiple
                                    class="hidden"
                                    node_ref=local_picker
                                    on:change=move |ev| {
                                        let input: web_sys::HtmlInputElement = event_target(&ev);
                                        let files = picked(&input);
                                        fx.local.update(|l| l.extend(files));
                                    }
                                />
                            </div>
                            <div
                                class="local-body"
                                on:dragover=move |ev: web_sys::DragEvent| ev.prevent_default()
                                on:drop=move |ev: web_sys::DragEvent| {
                                    ev.prevent_default();
                                    ev.stop_propagation();
                                    let (files, folders) = dropped(&ev);
                                    if folders > 0 {
                                        fx.error.set(Some(
                                            "Folders are not read by a page: drop the files in it instead."
                                                .into(),
                                        ));
                                    }
                                    fx.local.update(|l| l.extend(files));
                                }
                            >
                                <Show when=move || fx.local.with(Vec::is_empty)>
                                    <p class="muted small">
                                        "Drop files here, or choose them, then send them to the server folder. \
                                         A page can\u{2019}t browse this computer\u{2019}s folders."
                                    </p>
                                </Show>
                                <ul class="local-list">
                                    <For
                                        each=locals
                                        key=|(i, f)| (*i, f.name(), f.size() as u64)
                                        children=move |(i, f)| {
                                            let size = opnterm_web_core::core::services::bytes_text(f.size() as u64);
                                            view! {
                                                <li class="local-row">
                                                    <span class="ficon file" aria-hidden="true"></span>
                                                    <span class="fname-text">{f.name()}</span>
                                                    <span class="muted small">{size}</span>
                                                    <button
                                                        type="button"
                                                        class="secondary small"
                                                        on:click=move |_| {
                                                            let mut one = None;
                                                            fx.local.update(|l| {
                                                                if i < l.len() {
                                                                    one = Some(l.remove(i));
                                                                }
                                                            });
                                                            if let Some(f) = one {
                                                                fx.upload(vec![f]);
                                                            }
                                                        }
                                                    >
                                                        "Upload"
                                                    </button>
                                                </li>
                                            }
                                        }
                                    />
                                </ul>
                                <Show when=move || fx.local.with(|l| l.len() > 1)>
                                    <button
                                        type="button"
                                        class="small local-all"
                                        on:click=move |_| {
                                            let all = fx.local.get_untracked();
                                            fx.local.set(Vec::new());
                                            fx.upload(all);
                                        }
                                    >
                                        "Upload all"
                                    </button>
                                </Show>
                            </div>
                        </section>
                    </Show>
                    <Show when=move || fx.tree_open()>
                        <nav class="tree" aria-label="Folders">
                            <span class="tree-head">"Folders"</span>
                            <For
                                each=move || fx.tree.with(|t| t.rows(fx.hidden.get()))
                                key=|r| r.clone()
                                children=move |r| {
                                    let (path, toggle) = (r.path.clone(), r.path.clone());
                                    let current = {
                                        let p = r.path.clone();
                                        move || fx.cwd.get() == p
                                    };
                                    view! {
                                        <div class="folder-line">
                                            <button
                                                class=format!("chev-btn d{}", r.depth.min(8))
                                                aria-label=if r.open { "Close folder" } else { "Open folder" }
                                                on:click=move |_| fx.open_in_tree(toggle.clone())
                                            >
                                                {if r.open { "\u{25be}" } else { "\u{25b8}" }}
                                            </button>
                                            <button
                                                class="row folder"
                                                class:selected=current
                                                on:click=move |_| fx.go(path.clone(), true)
                                            >
                                                <span class="ficon folder" aria-hidden="true"></span>
                                                {r.name.clone()}
                                            </button>
                                        </div>
                                    }
                                }
                            />
                        </nav>
                    </Show>
                    <div
                        class="listing"
                        class:dropping=move || fx.dropping.get()
                        on:dragover=move |ev: web_sys::DragEvent| {
                            ev.prevent_default();
                            fx.dropping.set(true);
                        }
                        on:dragleave=move |ev: web_sys::DragEvent| {
                            // Leaving for a child is not leaving.
                            let inside = ev
                                .related_target()
                                .and_then(|t| t.dyn_into::<web_sys::Node>().ok())
                                .zip(ev.current_target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()))
                                .is_some_and(|(to, me)| me.contains(Some(&to)));
                            if !inside {
                                fx.dropping.set(false);
                            }
                        }
                        on:drop=move |ev: web_sys::DragEvent| {
                            ev.prevent_default();
                            fx.dropping.set(false);
                            let (files, folders) = dropped(&ev);
                            if folders > 0 {
                                fx.error.set(Some(
                                    "Folders are not uploaded from the browser: a dropped folder \
                                     is not a file the page can read and send. Drop the files in \
                                     it instead."
                                        .into(),
                                ));
                            }
                            fx.upload(files);
                        }
                    >
                        <Show when=move || fx.naming.get().is_some()>
                            <form
                                class="naming"
                                on:submit=move |ev| {
                                    ev.prevent_default();
                                    fx.submit_name();
                                }
                            >
                                <label>
                                    {move || match fx.naming.get() {
                                        Some(Naming::Rename(old)) => format!("New name for \u{201c}{old}\u{201d}"),
                                        Some(Naming::Compress(items)) => match items.as_slice() {
                                            [one] => format!("Archive of \u{201c}{one}\u{201d}"),
                                            many => format!("Archive of {} items", many.len()),
                                        },
                                        _ => "New folder name".into(),
                                    }}
                                    <input
                                        autofocus
                                        prop:value=move || fx.name_text.get()
                                        on:input=move |ev| fx.name_text.set(event_target_value(&ev))
                                    />
                                </label>
                                <Show when=move || matches!(fx.naming.get(), Some(Naming::Compress(_)))>
                                    <label>
                                        "Format"
                                        <select
                                            class="archive-format"
                                            on:change=move |ev| {
                                                let i: usize = event_target_value(&ev).parse().unwrap_or(0);
                                                if let Some(f) = archive::COMPRESS.get(i) {
                                                    fx.set_format(*f);
                                                }
                                            }
                                        >
                                            {archive::COMPRESS
                                                .iter()
                                                .enumerate()
                                                .map(|(i, f)| {
                                                    let f = *f;
                                                    view! {
                                                        <option
                                                            value=i.to_string()
                                                            selected=move || fx.archive_format.get() == f
                                                        >
                                                            {f.label()}
                                                        </option>
                                                    }
                                                })
                                                .collect_view()}
                                        </select>
                                    </label>
                                </Show>
                                <div class="actions">
                                    <button type="submit" disabled=move || fx.busy.get().is_some()>
                                        {move || match fx.naming.get() {
                                            Some(Naming::Rename(_)) => "Rename",
                                            Some(Naming::Compress(_)) => "Compress",
                                            _ => "Create",
                                        }}
                                    </button>
                                    <button
                                        type="button"
                                        class="secondary"
                                        on:click=move |_| {
                                            fx.naming.set(None);
                                            fx.error.set(None);
                                        }
                                    >
                                        "Cancel"
                                    </button>
                                </div>
                            </form>
                        </Show>
                        <Show when=move || fx.busy.get().is_some()>
                            <p class="muted small archive-busy" role="status">{move || fx.busy.get()}</p>
                        </Show>
                        <Show when=move || fx.error.get().is_some()>
                            <p class="err" role="alert">{move || fx.error.get()}</p>
                        </Show>
                        <Show when=move || fx.note.get().is_some()>
                            <p class="muted small">{move || fx.note.get()}</p>
                        </Show>
                        <table class="ftable">
                            <thead>
                                <tr>
                                    <th class="ftick">
                                        <input
                                            type="checkbox"
                                            aria-label="Select everything"
                                            title="Select everything"
                                            prop:checked=move || all_chosen(&names(fx.chosen()), &names(shown()))
                                            prop:indeterminate=move || {
                                                let (c, s) = (names(fx.chosen()), names(shown()));
                                                !c.is_empty() && !all_chosen(&c, &s)
                                            }
                                            on:click=move |_| {
                                                let all = toggle_all(&names(fx.chosen()), &names(shown()));
                                                fx.anchor.set(None);
                                                fx.selected.set(all);
                                            }
                                        />
                                    </th>
                                    <th>"Name"</th>
                                    <th class="num">"Size"</th>
                                    <th>"Modified"</th>
                                    <th>"Permissions"</th>
                                </tr>
                            </thead>
                            <tbody>{move || shown().into_iter().map(row).collect_view()}</tbody>
                        </table>
                    </div>
                </div>
                <div class="files-status small">
                    <Show when=move || !none_chosen()>
                        <span class="files-chosen" role="status">
                            {move || {
                                let c = fx.chosen();
                                selection_summary(&c, &names(c.clone()))
                                    .unwrap_or_else(|| "1 item selected".into())
                            }}
                            <button type="button" class="link files-clear" on:click=move |_| fx.clear_selection()>
                                "Clear"
                            </button>
                        </span>
                    </Show>
                    {move || {
                        if fx.loading.get() {
                            "Loading\u{2026}".to_string()
                        } else {
                            let (n, total) = (shown().len(), fx.entries.with(|e| e.len()));
                            let searching = !fx.query.get().trim().is_empty();
                            if total == 0 {
                                "This folder is empty. Drop files here to upload them.".into()
                            } else {
                                format!(
                                    "{} \u{b7} Drop files here to upload them.",
                                    items_text(n, total, searching),
                                )
                            }
                        }
                    }}
                </div>
            </Show>
            <Show when=move || !fx.transfers.with(|t| t.is_empty())>
                <section class="transfers" aria-label="Transfers">
                    <div class="transfers-head">
                        <h3>"Transfers"</h3>
                        <span class="muted small">{move || fx.transfers.with(|t| transfers_summary(t))}</span>
                        <span class="spacer"></span>
                        <button
                            class="secondary"
                            on:click=move |_| fx.transfers.update(|t| t.retain(|r| r.state == TransferState::Running))
                        >
                            "Clear finished"
                        </button>
                    </div>
                    <ul class="transfer-rows">
                        <For
                            each=move || {
                                let waiting = fx.waiting.get();
                                fx.transfers
                                    .get()
                                    .into_iter()
                                    .map(|r| {
                                        let w = waiting.contains(&r.id);
                                        (r, w)
                                    })
                                    .collect::<Vec<_>>()
                            }
                            key=|x| x.clone()
                            children=move |(r, waiting)| {
                                let rid = r.id;
                                let running = r.state == TransferState::Running;
                                let status = if waiting { "Waiting".to_string() } else { r.status_text() };
                                let failed = matches!(r.state, TransferState::Failed(_));
                                let (max, value) = match (r.total, r.fraction()) {
                                    (Some(t), _) if t > 0 => (t.to_string(), r.done.min(t).to_string()),
                                    (_, Some(_)) => ("1".to_string(), "1".to_string()),
                                    _ => ("1".to_string(), "0".to_string()),
                                };
                                view! {
                                    <li>
                                        <span class="tname">{r.label()}</span>
                                        <progress max=max value=value></progress>
                                        <span class="small" class:err=failed class:muted=!failed>{status}</span>
                                        {running.then(|| view! {
                                            <button class="secondary" on:click=move |_| fx.cancel(rid)>"Cancel"</button>
                                        })}
                                    </li>
                                }
                            }
                        />
                    </ul>
                </section>
            </Show>
            {item_menu}
        </div>
    }
}
