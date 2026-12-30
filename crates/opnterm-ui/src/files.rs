// SPDX-License-Identifier: GPL-3.0-or-later
//! The Files tab: this Mac on the left, the server (SFTP) on the right, a
//! toolbar, and the transfer list. The app installs the server side as a
//! [`RemoteFs`] once it has signed in; listings, texts and paths live in
//! `opnterm-state` (`files`).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use gpui::{
    App, AppContext, ClickEvent, Context, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    anchored, deferred, div, prelude::*, px, relative, uniform_list,
};
use opnterm_core::archive::{self, Dest, Format};
use opnterm_core::code_text::{CodeText, EDITOR_MAX_BYTES, NotEditable};
use opnterm_core::files::{FileEntry, FileKind};
use opnterm_core::words::{FILE_MANAGER, THIS_COMPUTER, THIS_COMPUTER_TITLE};
use opnterm_state::{
    ClickMode, Direction, EDIT_MAX_BYTES, FileStamp, History, SortBy, TransferRow, TransferState,
    all_chosen, ancestors, breadcrumbs, click_selection, delete_question, edit_copy_path,
    items_text, local_display, local_resolve, mode_text, modified_text, read_local_dir,
    remote_changed, remote_join, remote_parent, remote_resolve, selection_summary, shown_entries,
    size_text, stamp_of, tile_subtitle, toggle_all, transfers_summary, visible_entries,
};

use crate::dialogs::{Choice, ChoiceDialog, ConfirmDialog, NameDialog};
use crate::modal::ModalLayer;
use crate::settings::AppSettings;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, button, checkbox, disabled, dropdown, segment, segments, tooltip,
};

/// The file menu item that opens a server file in a program of this
/// computer; saving there uploads it again.
const OPEN_ELSEWHERE: &str = "Open in another app";

/// Called once with an operation's outcome (or an error sentence).
pub type FsDone<T> = Box<dyn FnOnce(Result<T, String>, &mut App)>;
/// Called with bytes done and, when known, the total.
pub type FsProgress = Box<dyn FnMut(u64, Option<u64>, &mut App)>;

/// One copy between this Mac and the server; folders copy with everything
/// in them.
#[derive(Clone, Debug)]
pub struct TransferJob {
    pub direction: Direction,
    pub local: PathBuf,
    pub remote: String,
    pub folder: bool,
}

/// A server file read for the editor.
#[derive(Clone, Debug)]
pub struct OpenedFile {
    pub path: String,
    pub bytes: Vec<u8>,
    pub entry: FileEntry,
    /// Only root may read it: read with sudo.
    pub sudo: bool,
}

/// A file the editor saved, as it is on the server now.
#[derive(Clone, Debug)]
pub struct SavedFile {
    pub entry: FileEntry,
    pub sudo: bool,
}

/// The server side of a Files tab, run by the app on its async runtime.
pub trait RemoteFs {
    /// The folder SFTP starts in (normally home).
    fn home(&self, cx: &mut App, done: FsDone<String>);
    /// The entry at `path` (did an edited file change?).
    fn stat(&self, path: String, cx: &mut App, done: FsDone<FileEntry>);
    /// The absolute path of `path` and its entries.
    fn list(&self, path: String, cx: &mut App, done: FsDone<(String, Vec<FileEntry>)>);
    fn mkdir(&self, path: String, cx: &mut App, done: FsDone<()>);
    /// Creates an empty file (fails if it exists).
    fn create_file(&self, path: String, cx: &mut App, done: FsDone<()>);
    fn rename(&self, from: String, to: String, cx: &mut App, done: FsDone<()>);
    fn remove(&self, path: String, folder: bool, cx: &mut App, done: FsDone<()>);
    /// Starts a transfer; setting the returned flag cancels it.
    fn transfer(
        &self,
        job: TransferJob,
        cx: &mut App,
        progress: FsProgress,
        done: FsDone<u64>,
    ) -> Arc<AtomicBool>;
    /// Reads the file `path` for the editor, at most `max` bytes and one
    /// more (so a longer one shows); with sudo when only root may.
    fn read_file(&self, path: String, max: u64, cx: &mut App, done: FsDone<OpenedFile>);
    /// Writes `bytes` into the file `path`, which keeps its owner and
    /// permissions; with sudo when only root may.
    fn write_file(&self, path: String, bytes: Vec<u8>, cx: &mut App, done: FsDone<SavedFile>);
    /// Ends the session (the tab closed).
    fn close(&self, cx: &mut App);
    /// Whether [`Self::exec`] can run commands on the host (Compress and
    /// Extract). Not over a session on the OpnTerm server.
    fn can_exec(&self) -> bool {
        false
    }
    /// Runs a shell command line on the host: its exit code and what it
    /// wrote to stderr.
    fn exec(&self, command: String, cx: &mut App, done: FsDone<(Option<i64>, String)>) {
        let _ = command;
        done(Err("Commands can't run over this connection.".into()), cx);
    }
}

/// A server file open in another app: saves there upload back.
struct EditSession {
    id: u64,
    name: String,
    remote: String,
    local: PathBuf,
    /// The local copy's modification time when last downloaded or uploaded.
    local_mtime: Option<SystemTime>,
    /// The server file's version when last downloaded or uploaded.
    remote_stamp: FileStamp,
    /// An upload (or the question before one) is under way.
    busy: bool,
    /// The last save back, for the strip ("Saved 14:02").
    last_saved: Option<String>,
}

/// Ends the connection `fs` unless another tab still uses it (Files and the
/// editors opened from it share one).
pub fn close_if_last(fs: Rc<dyn RemoteFs>, cx: &mut App) {
    if Rc::strong_count(&fs) == 1 {
        fs.close(cx);
    }
}

/// What the Files tab asks of the window.
#[derive(Clone, Debug)]
pub enum FilesEvent {
    /// Show this file in an editor tab.
    Edit(OpenedFile),
    /// Is this file open in an editor? Then show that; else read it and
    /// call [`FilesView::read_for_editor`].
    WantEdit(FileEntry, String),
    /// Reconnect (the connection failed or dropped).
    Reconnect,
    /// A transfer finished (for the Dashboard's activity; no names).
    TransferDone,
}

/// A toolbar button's action.
type ToolAction = fn(&mut FilesView, &mut Context<FilesView>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Local,
    Remote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Conn {
    Connecting,
    Ready,
    Failed(String),
}

struct Pane<P> {
    path: P,
    entries: Vec<FileEntry>,
    /// The item last clicked (the anchor for Shift-click).
    selected: Option<String>,
    /// Every chosen item, in view order (⌘-click and Shift-click choose
    /// several); empty means just `selected`.
    chosen: Vec<String>,
    error: Option<String>,
    note: Option<String>,
}

impl<P> Pane<P> {
    /// The chosen names: several, or the one selected.
    fn chosen_names(&self) -> Vec<String> {
        if self.chosen.is_empty() {
            self.selected.iter().cloned().collect()
        } else {
            self.chosen.clone()
        }
    }

    /// The chosen entries: several, or the one selected.
    fn chosen_entries(&self) -> Vec<FileEntry> {
        self.chosen_names()
            .iter()
            .filter_map(|n| self.entries.iter().find(|e| &e.name == n).cloned())
            .collect()
    }

    fn is_chosen(&self, name: &str) -> bool {
        if self.chosen.is_empty() {
            self.selected.as_deref() == Some(name)
        } else {
            self.chosen.iter().any(|c| c == name)
        }
    }

    /// Chooses every one of `order`, or nothing when all are chosen.
    fn choose_all(&mut self, order: &[String]) {
        let all = toggle_all(&self.chosen_names(), order);
        self.selected = all.first().cloned();
        self.chosen = if all.len() > 1 { all } else { Vec::new() };
    }

    /// Chooses just `name` (or nothing).
    fn select_one(&mut self, name: Option<String>) {
        self.chosen.clear();
        self.selected = name;
    }
}

pub struct FilesView {
    host_name: String,
    modals: Entity<ModalLayer>,
    remote: Option<Rc<dyn RemoteFs>>,
    conn: Conn,
    home: Option<PathBuf>,
    local: Pane<PathBuf>,
    server: Pane<String>,
    server_home: String,
    /// Where to start on the server (Files here), until the first listing.
    start_at: Option<String>,
    active: Side,
    show_hidden: bool,
    /// This Mac is shown next to the server (otherwise the server fills the
    /// tab, Upload picks files with the open panel and Download saves to
    /// the Mac folder, normally Downloads).
    show_mac: bool,
    /// The server shows as icons (else a list).
    grid: bool,
    /// The folder tree is shown (server-only view).
    show_tree: bool,
    history: History,
    sort_by: SortBy,
    ascending: bool,
    sort_open: bool,
    /// The server path is being typed (else the breadcrumb shows).
    editing_path: bool,
    search: Entity<TextField>,
    /// Folder tree: the folders inside each listed folder, by path.
    tree: HashMap<String, Vec<String>>,
    expanded: HashSet<String>,
    /// The right-click menu of a server item.
    item_menu: Option<(Point<Pixels>, FileEntry)>,
    /// Compress or Extract is running (one at a time).
    archiving: bool,
    /// The item to select, and the note to show, once the server folder is
    /// listed again (after Compress or Extract).
    select_after: Option<String>,
    note_after: Option<String>,
    /// Server files open in Mac apps.
    edits: Vec<EditSession>,
    next_edit: u64,
    /// The file being read for the editor.
    opening: Option<String>,
    /// Checks the open copies for saves while there are any.
    edit_poll: Option<gpui::Task<()>>,
    /// Edit sessions whose copy is being uploaded right now.
    uploading: HashSet<u64>,
    local_field: Entity<TextField>,
    server_field: Entity<TextField>,
    transfers: Vec<TransferRow>,
    cancels: HashMap<u64, Arc<AtomicBool>>,
    next_transfer: u64,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FilesEvent> for FilesView {}

impl Focusable for FilesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for FilesView {
    fn drop(&mut self) {
        for c in self.cancels.values() {
            c.store(true, Ordering::Relaxed);
        }
    }
}

impl FilesView {
    /// A tab that is signing in to `host_name`; `start_at` is the server
    /// folder to open (from "Files here"), else home.
    pub fn new(
        host_name: String,
        start_at: Option<String>,
        modals: Entity<ModalLayer>,
        cx: &mut Context<Self>,
    ) -> Self {
        let home = opnterm_core::home_os().map(PathBuf::from);
        let start = home
            .as_ref()
            .map(|h| h.join("Downloads"))
            .filter(|d| d.is_dir())
            .or_else(|| home.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        let local_field = cx.new(|cx| TextField::new("", cx).mono());
        let server_field = cx.new(|cx| TextField::new("", cx).mono());
        let search = cx.new(|cx| TextField::new("", cx).placeholder("Search files\u{2026}"));
        let subs = vec![
            cx.subscribe(&local_field, |this: &mut Self, f, ev, cx| {
                if *ev == TextFieldEvent::Submit {
                    let typed = f.read(cx).text().to_string();
                    let to = local_resolve(&typed, &this.local.path, this.home.as_deref());
                    this.open_local(to, cx);
                }
            }),
            cx.subscribe(&server_field, |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Submit => {
                    let typed = f.read(cx).text().to_string();
                    let to = remote_resolve(&typed, &this.server.path, &this.server_home);
                    this.go_remote(to, cx);
                }
                TextFieldEvent::Cancel => {
                    this.editing_path = false;
                    cx.notify();
                }
                TextFieldEvent::Changed => {}
            }),
            cx.subscribe(&search, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Cancel => {
                    this.search.update(cx, |f, cx| f.set_text("", cx));
                    cx.notify();
                }
                _ => cx.notify(),
            }),
        ];
        let mut view = FilesView {
            host_name,
            modals,
            remote: None,
            conn: Conn::Connecting,
            home,
            local: Pane {
                path: start.clone(),
                entries: Vec::new(),
                selected: None,
                chosen: Vec::new(),
                error: None,
                note: None,
            },
            server: Pane {
                path: String::new(),
                entries: Vec::new(),
                selected: None,
                chosen: Vec::new(),
                error: None,
                note: None,
            },
            server_home: String::new(),
            start_at,
            active: Side::Remote,
            show_hidden: false,
            show_mac: AppSettings::get(cx).files_show_mac,
            grid: AppSettings::get(cx).files_grid,
            show_tree: true,
            history: History::default(),
            sort_by: SortBy::Name,
            ascending: true,
            sort_open: false,
            editing_path: false,
            search,
            tree: HashMap::new(),
            expanded: HashSet::new(),
            item_menu: None,
            archiving: false,
            select_after: None,
            note_after: None,
            edits: Vec::new(),
            next_edit: 1,
            opening: None,
            edit_poll: None,
            uploading: HashSet::new(),
            local_field,
            server_field,
            transfers: Vec::new(),
            cancels: HashMap::new(),
            next_transfer: 1,
            focus: cx.focus_handle(),
            _subs: subs,
        };
        view.open_local(start, cx);
        view
    }

    /// Signed in: lists the start folder (or home).
    pub fn connected(&mut self, remote: Rc<dyn RemoteFs>, cx: &mut Context<Self>) {
        self.remote = Some(remote.clone());
        self.conn = Conn::Ready;
        let this = cx.weak_entity();
        remote.home(
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| match r {
                    Ok(home) => {
                        v.server_home = home.clone();
                        let start = v
                            .start_at
                            .take()
                            .map(|s| remote_resolve(&s, &home, &home))
                            .unwrap_or(home);
                        v.open_remote(start, cx);
                    }
                    Err(e) => {
                        v.server.error = Some(e);
                        cx.notify();
                    }
                });
            }),
        );
        cx.notify();
    }

    /// Signing in failed; the tab shows why with a Try again button.
    pub fn failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.remote = None;
        self.conn = Conn::Failed(why);
        cx.notify();
    }

    /// Signing in again (after a failure).
    pub fn connecting(&mut self, cx: &mut Context<Self>) {
        self.conn = Conn::Connecting;
        cx.notify();
    }

    /// The server folder shown now (for "Open terminal here" and tests).
    pub fn server_path(&self) -> &str {
        &self.server.path
    }

    /// Ends the server session; the tab is closing.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        for c in self.cancels.values() {
            c.store(true, Ordering::Relaxed);
        }
        // The Mac copies of edited files go with the tab.
        for e in self.edits.drain(..) {
            if let Some(dir) = e.local.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        self.edit_poll = None;
        if let Some(r) = self.remote.take() {
            close_if_last(r, cx);
        }
    }

    /// The connection, for an editor opened from this tab.
    pub fn remote(&self) -> Option<Rc<dyn RemoteFs>> {
        self.remote.clone()
    }

    fn open_local(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match read_local_dir(&path) {
            Ok(entries) => {
                self.local.entries = entries;
                self.local.path = path;
                self.local.error = None;
                self.local.select_one(None);
            }
            Err(e) => self.local.error = Some(e),
        }
        let shown = local_display(&self.local.path, self.home.as_deref());
        self.local_field.update(cx, |f, cx| f.set_text(&shown, cx));
        cx.notify();
    }

    fn open_remote(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let first = self.server.path.is_empty();
        let this = cx.weak_entity();
        let asked = path.clone();
        remote.list(
            path,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    match r {
                        Ok((canonical, entries)) => {
                            // The tree learns this folder's folders and
                            // opens down to it.
                            v.tree.insert(canonical.clone(), folder_names(&entries));
                            for a in ancestors(&canonical) {
                                v.expanded.insert(a.clone());
                                if !v.tree.contains_key(&a) {
                                    v.load_tree(a, cx);
                                }
                            }
                            v.editing_path = false;
                            v.server.path = canonical;
                            v.server.entries = entries;
                            v.server.error = None;
                            let pick = v
                                .select_after
                                .take()
                                .filter(|n| v.server.entries.iter().any(|e| &e.name == n));
                            v.server.select_one(pick);
                            if !first {
                                v.server.note = v.note_after.take();
                            }
                        }
                        // "Files here" pointed at a folder that cannot be
                        // opened: fall back to home and say so.
                        Err(e) if first && asked != v.server_home => {
                            v.server.note =
                                Some(format!("Could not open {asked}; showing your home folder."));
                            let _ = e;
                            let home = v.server_home.clone();
                            v.open_remote(home, cx);
                            return;
                        }
                        Err(e) => v.server.error = Some(e),
                    }
                    let shown = v.server.path.clone();
                    v.server_field.update(cx, |f, cx| f.set_text(&shown, cx));
                    cx.notify();
                });
            }),
        );
    }

    /// Opens a server folder and remembers where we came from (Back).
    fn go_remote(&mut self, path: String, cx: &mut Context<Self>) {
        let from = self.server.path.clone();
        self.history.visit(&from, &path);
        self.open_remote(path, cx);
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.history.back(&self.server.path) {
            self.open_remote(p, cx);
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.history.forward(&self.server.path) {
            self.open_remote(p, cx);
        }
    }

    /// Lists `path` for the folder tree only.
    fn load_tree(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let this = cx.weak_entity();
        remote.list(
            path,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    if let Ok((canonical, entries)) = r {
                        v.tree.insert(canonical, folder_names(&entries));
                        cx.notify();
                    }
                });
            }),
        );
    }

    fn toggle_tree_node(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.expanded.remove(&path) {
            self.expanded.insert(path.clone());
            if !self.tree.contains_key(&path) {
                self.load_tree(path, cx);
            }
        }
        cx.notify();
    }

    /// The tree's visible rows: path, name, depth, open.
    fn tree_rows(&self) -> Vec<(String, String, usize, bool)> {
        let mut out = Vec::new();
        self.walk_tree("/", "/", 0, &mut out);
        out
    }

    fn walk_tree(
        &self,
        path: &str,
        name: &str,
        depth: usize,
        out: &mut Vec<(String, String, usize, bool)>,
    ) {
        let open = self.expanded.contains(path);
        out.push((path.to_string(), name.to_string(), depth, open));
        if open && let Some(kids) = self.tree.get(path) {
            for k in kids
                .iter()
                .filter(|k| self.show_hidden || !k.starts_with('.'))
            {
                self.walk_tree(&remote_join(path, k), k, depth + 1, out);
            }
        }
    }

    fn set_grid(&mut self, grid: bool, cx: &mut Context<Self>) {
        self.grid = grid;
        AppSettings::update(cx, |s| s.files_grid = grid);
        cx.notify();
    }

    /// The server entries to show (search, hidden files, sort).
    fn server_shown(&self, cx: &App) -> Vec<FileEntry> {
        shown_entries(
            &self.server.entries,
            self.show_hidden,
            self.search.read(cx).text(),
            self.sort_by,
            self.ascending,
        )
    }

    fn new_file(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            NameDialog::new(
                "New file",
                "Create",
                "",
                move |name, cx| {
                    let name = name.trim().to_string();
                    if name.is_empty() || name.contains('/') {
                        return Err("Enter a name without \u{201c}/\u{201d}.".into());
                    }
                    this.update(cx, |v, cx| {
                        let Some(remote) = v.remote.clone() else {
                            return Err("Not connected.".to_string());
                        };
                        let path = remote_join(&v.server.path, &name);
                        let this = cx.weak_entity();
                        remote.create_file(
                            path,
                            cx,
                            Box::new(move |r, cx| {
                                let _ = this.update(cx, |v, cx| v.after_remote_change(r, cx));
                            }),
                        );
                        Ok(())
                    })
                    .map_err(|_| "The tab is closed.".to_string())?
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Opens a server file in the editor.
    fn edit(&mut self, entry: &FileEntry, cx: &mut Context<Self>) {
        if !entry.is_folder() && self.remote.is_some() {
            let path = remote_join(&self.server.path, &entry.name);
            cx.emit(FilesEvent::WantEdit(entry.clone(), path));
        }
    }

    /// Reads the file at `path` and hands it to the window for an editor
    /// tab, or says why it can't be edited here.
    pub fn read_for_editor(&mut self, entry: FileEntry, path: String, cx: &mut Context<Self>) {
        let Some(fs) = self.remote.clone() else {
            return;
        };
        if self.opening.is_some() {
            return;
        }
        // A link's own size says nothing about the file's.
        if entry.kind == FileKind::File && entry.size.unwrap_or(0) > EDITOR_MAX_BYTES {
            self.not_editable(NotEditable::TooLarge, entry, path, cx);
            return;
        }
        self.opening = Some(path.clone());
        self.server.note = Some(format!("Opening {}\u{2026}", entry.name));
        cx.notify();
        let this = cx.weak_entity();
        fs.read_file(
            path.clone(),
            EDITOR_MAX_BYTES,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.opening = None;
                    v.server.note = None;
                    match r {
                        Ok(f) => match CodeText::from_bytes(&f.bytes) {
                            Ok(_) => cx.emit(FilesEvent::Edit(f)),
                            Err(why) => v.not_editable(why, entry, path, cx),
                        },
                        Err(e) => {
                            v.server.note = Some(format!("Could not open {}: {e}", entry.name));
                        }
                    }
                    cx.notify();
                });
            }),
        );
    }

    /// Asks what to do with a file the editor can't show.
    fn not_editable(
        &mut self,
        why: NotEditable,
        entry: FileEntry,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let (title, body) = why.text(&entry.name);
        let (open, get) = (cx.weak_entity(), cx.weak_entity());
        let (file, name) = (entry.clone(), entry.name.clone());
        let mut choices = Vec::new();
        if entry.size.unwrap_or(0) <= EDIT_MAX_BYTES {
            let path = path.clone();
            choices.push(Choice::new(
                OPEN_ELSEWHERE,
                ButtonKind::Secondary,
                move |cx| {
                    let _ = open.update(cx, |v, cx| v.open_elsewhere(file, path, cx));
                },
            ));
        }
        choices.push(Choice::new("Download", ButtonKind::Primary, move |cx| {
            let _ = get.update(cx, |v, cx| {
                // The list may show another folder by now.
                if remote_join(&v.server.path, &name) == path {
                    v.server.select_one(Some(name));
                    v.download(cx);
                }
            });
        }));
        let view = cx.new(|cx| ChoiceDialog::new(title, body, choices, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// "Open in another app": downloads the server file to a private
    /// folder, opens it in this computer's program for it, and uploads it
    /// again on every save.
    fn open_elsewhere(&mut self, entry: FileEntry, remote: String, cx: &mut Context<Self>) {
        if entry.is_folder() {
            return;
        }
        // Already open: just bring that app back.
        if let Some(s) = self.edits.iter().find(|s| s.remote == remote) {
            cx.open_with_system(&s.local);
            return;
        }
        let Some(fs) = self.remote.clone() else {
            return;
        };
        let id = self.next_edit;
        self.next_edit += 1;
        let base = std::env::temp_dir().join("OpnTerm Edit");
        let local = edit_copy_path(&base, id, &remote);
        if let Some(dir) = local.parent()
            && let Err(e) = opnterm_state::ensure_private_dir(dir)
        {
            self.server.note = Some(format!("Could not prepare a copy on {THIS_COMPUTER}: {e}"));
            cx.notify();
            return;
        }
        let job = TransferJob {
            direction: Direction::Download,
            local: local.clone(),
            remote: remote.clone(),
            folder: false,
        };
        let this = cx.weak_entity();
        let stamp = stamp_of(&entry);
        let name = entry.name.clone();
        fs.transfer(
            job,
            cx,
            Box::new(|_, _, _| {}),
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    match r {
                        Ok(_) => {
                            v.edits.push(EditSession {
                                id,
                                name: name.clone(),
                                remote: remote.clone(),
                                local_mtime: mtime(&local),
                                local: local.clone(),
                                remote_stamp: stamp,
                                busy: false,
                                last_saved: None,
                            });
                            cx.open_with_system(&local);
                            v.start_edit_poll(cx);
                        }
                        Err(e) => {
                            v.server.note = Some(format!("Could not open {name}: {e}"));
                            if let Some(dir) = local.parent() {
                                let _ = std::fs::remove_dir_all(dir);
                            }
                        }
                    }
                    cx.notify();
                });
            }),
        );
    }

    fn start_edit_poll(&mut self, cx: &mut Context<Self>) {
        if self.edit_poll.is_some() {
            return;
        }
        self.edit_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let go = this.update(cx, |v, cx| v.check_edits(cx));
                if !go.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// One look at the open copies; returns whether to keep looking.
    fn check_edits(&mut self, cx: &mut Context<Self>) -> bool {
        if self.edits.is_empty() {
            self.edit_poll = None;
            return false;
        }
        let saved: Vec<u64> = self
            .edits
            .iter()
            .filter(|s| !s.busy)
            .filter(|s| {
                let now = mtime(&s.local);
                now.is_some() && now != s.local_mtime
            })
            .map(|s| s.id)
            .collect();
        for id in saved {
            self.save_back(id, false, cx);
        }
        true
    }

    /// Uploads an edited copy, after checking the server file did not
    /// change since it was opened (unless `force`).
    fn save_back(&mut self, id: u64, force: bool, cx: &mut Context<Self>) {
        let (Some(fs), Some(s)) = (
            self.remote.clone(),
            self.edits.iter_mut().find(|s| s.id == id),
        ) else {
            return;
        };
        s.busy = true;
        let (remote, opened) = (s.remote.clone(), s.remote_stamp);
        let this = cx.weak_entity();
        fs.stat(
            remote,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    let changed = match &r {
                        Ok(e) => remote_changed(opened, stamp_of(e)),
                        // Deleted on the server: saving puts it back.
                        Err(_) => false,
                    };
                    if changed && !force {
                        v.ask_overwrite(id, cx);
                    } else {
                        v.upload_edit(id, cx);
                    }
                });
            }),
        );
    }

    fn ask_overwrite(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(s) = self.edits.iter().find(|s| s.id == id) else {
            return;
        };
        let name = s.name.clone();
        let yes = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("\u{201c}{name}\u{201d} changed on {}", self.host_name),
                "Someone changed this file on the server since you opened it. Uploading your \
                 version replaces their change.",
                "Upload mine",
                move |cx| {
                    yes.update(cx, |v, cx| v.upload_edit(id, cx))
                        .map_err(|_| "The tab is closed.".to_string())
                },
                cx,
            )
        });
        // Closed (Cancel, or after "Upload mine" started the upload): stop
        // waiting for an answer; the next save checks again. The handler
        // gets this view directly, so it must not update it through a
        // handle (that would update it twice at once).
        let sub = cx.subscribe(
            &view,
            move |v: &mut Self, _, _: &crate::dialogs::Dismissed, cx| {
                if let Some(s) = v.edits.iter_mut().find(|s| s.id == id)
                    && s.busy
                    && !v.uploading.contains(&id)
                {
                    s.busy = false;
                    s.local_mtime = mtime(&s.local);
                    cx.notify();
                }
            },
        );
        sub.detach();
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn upload_edit(&mut self, id: u64, cx: &mut Context<Self>) {
        let (Some(fs), Some(s)) = (
            self.remote.clone(),
            self.edits.iter_mut().find(|s| s.id == id),
        ) else {
            return;
        };
        s.busy = true;
        self.uploading.insert(id);
        let Some(s) = self.edits.iter().find(|s| s.id == id) else {
            return;
        };
        let job = TransferJob {
            direction: Direction::Upload,
            local: s.local.clone(),
            remote: s.remote.clone(),
            folder: false,
        };
        let (name, remote) = (s.name.clone(), s.remote.clone());
        let row = self.next_transfer;
        self.next_transfer += 1;
        self.transfers.push(TransferRow {
            id: row,
            name: format!("{name} (saved on {THIS_COMPUTER})"),
            direction: Direction::Upload,
            done: 0,
            total: None,
            state: TransferState::Running,
        });
        let this = cx.weak_entity();
        fs.transfer(
            job,
            cx,
            Box::new(|_, _, _| {}),
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.uploading.remove(&id);
                    if let Some(t) = v.transfers.iter_mut().find(|t| t.id == row) {
                        t.state = match &r {
                            Ok(n) => {
                                t.done = *n;
                                t.total = Some(*n);
                                TransferState::Done
                            }
                            Err(e) => TransferState::Failed(e.clone()),
                        };
                    }
                    if let Some(s) = v.edits.iter_mut().find(|s| s.id == id) {
                        s.local_mtime = mtime(&s.local);
                        if r.is_ok() {
                            s.last_saved = Some(chrono_now());
                        }
                    }
                    // The new version on the server is the one to compare
                    // with from now on.
                    v.refresh_stamp(id, remote.clone(), cx);
                    if v.server.path == opnterm_state::remote_parent(&remote) {
                        let p = v.server.path.clone();
                        v.open_remote(p, cx);
                    }
                    cx.notify();
                });
            }),
        );
        cx.notify();
    }

    fn refresh_stamp(&mut self, id: u64, remote: String, cx: &mut Context<Self>) {
        let Some(fs) = self.remote.clone() else {
            return;
        };
        let this = cx.weak_entity();
        fs.stat(
            remote,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, _| {
                    if let Some(s) = v.edits.iter_mut().find(|s| s.id == id) {
                        if let Ok(e) = r {
                            s.remote_stamp = stamp_of(&e);
                        }
                        s.busy = false;
                    }
                });
            }),
        );
    }

    /// Stops watching an edited file and removes the Mac copy.
    fn stop_editing(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.edits.iter().position(|s| s.id == id) {
            let s = self.edits.remove(i);
            if let Some(dir) = s.local.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let local = self.local.path.clone();
        self.open_local(local, cx);
        if !self.server.path.is_empty() {
            let path = self.server.path.clone();
            self.open_remote(path, cx);
        }
    }

    fn select(&mut self, side: Side, name: Option<String>, cx: &mut Context<Self>) {
        self.active = side;
        match side {
            Side::Local => self.local.select_one(name),
            Side::Remote => self.server.select_one(name),
        }
        cx.notify();
    }

    /// A click on an item: ⌘-click (Ctrl on Linux) adds or removes it,
    /// Shift-click chooses the range from the last click.
    fn click(&mut self, side: Side, name: String, m: &gpui::Modifiers, cx: &mut Context<Self>) {
        let mode = if m.shift {
            ClickMode::Range
        } else if m.secondary(cx) {
            ClickMode::Toggle
        } else {
            ClickMode::Single
        };
        self.choose(side, name, mode, cx);
    }

    /// The names a side shows, in order.
    fn shown_names(&self, side: Side, cx: &Context<Self>) -> Vec<String> {
        match side {
            Side::Local => visible_entries(&self.local.entries, self.show_hidden),
            Side::Remote => self.server_shown(cx),
        }
        .into_iter()
        .map(|e| e.name)
        .collect()
    }

    /// The tick box above the list: everything shown, or nothing.
    fn choose_all(&mut self, side: Side, cx: &mut Context<Self>) {
        let order = self.shown_names(side, cx);
        self.active = side;
        match side {
            Side::Local => self.local.choose_all(&order),
            Side::Remote => self.server.choose_all(&order),
        }
        cx.notify();
    }

    /// The tick box of an item: adds or removes it, with Shift everything
    /// from the last one.
    fn tick_box(
        &self,
        side: Side,
        id: (&'static str, usize),
        name: String,
        chosen: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        checkbox(id, chosen, true, gpui::Empty, theme)
            .flex_shrink_0()
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let mode = if ev.modifiers().shift {
                    ClickMode::Range
                } else {
                    ClickMode::Toggle
                };
                this.choose(side, name.clone(), mode, cx);
            }))
    }

    fn choose(&mut self, side: Side, name: String, mode: ClickMode, cx: &mut Context<Self>) {
        let order = self.shown_names(side, cx);
        self.active = side;
        let (current, anchor_now) = match side {
            Side::Local => (self.local.chosen_names(), self.local.selected.clone()),
            Side::Remote => (self.server.chosen_names(), self.server.selected.clone()),
        };
        let (chosen, anchor) =
            click_selection(&current, anchor_now.as_deref(), &order, &name, mode);
        let pane_set = |selected: &mut Option<String>, set: &mut Vec<String>| {
            *selected = anchor.clone();
            *set = if chosen.len() > 1 {
                chosen.clone()
            } else {
                Vec::new()
            };
            if chosen.len() == 1 {
                *selected = chosen.first().cloned();
            } else if chosen.is_empty() {
                *selected = None;
            }
        };
        match side {
            Side::Local => pane_set(&mut self.local.selected, &mut self.local.chosen),
            Side::Remote => pane_set(&mut self.server.selected, &mut self.server.chosen),
        }
        cx.notify();
    }

    fn activate(&mut self, side: Side, entry: &FileEntry, cx: &mut Context<Self>) {
        if !entry.is_folder() {
            if side == Side::Remote {
                self.edit(entry, cx);
            }
            return;
        }
        match side {
            Side::Local => {
                let to = self.local.path.join(&entry.name);
                self.open_local(to, cx);
            }
            Side::Remote => {
                let to = remote_join(&self.server.path, &entry.name);
                self.go_remote(to, cx);
            }
        }
    }

    fn go_up(&mut self, side: Side, cx: &mut Context<Self>) {
        match side {
            Side::Local => {
                if let Some(p) = self.local.path.parent().map(|p| p.to_path_buf()) {
                    self.open_local(p, cx);
                }
            }
            Side::Remote => {
                let p = remote_parent(&self.server.path);
                self.go_remote(p, cx);
            }
        }
    }

    /// The toolbar's Edit: the one selected server file.
    fn edit_selected(&mut self, cx: &mut Context<Self>) {
        let chosen = self.server.chosen_entries();
        if let [entry] = chosen.as_slice() {
            self.edit(&entry.clone(), cx);
        }
    }

    fn toggle_show_mac(&mut self, cx: &mut Context<Self>) {
        self.show_mac = !self.show_mac;
        // Notes about where downloads go no longer apply.
        self.server.note = None;
        if !self.show_mac {
            self.active = Side::Remote;
        }
        let on = self.show_mac;
        AppSettings::update(cx, |s| s.files_show_mac = on);
        cx.notify();
    }

    // ----- operations -----

    fn upload(&mut self, cx: &mut Context<Self>) {
        if !self.show_mac {
            // Where one dialog cannot offer both (Linux), this one picks files
            // and "Upload folder" picks folders.
            let folders = cx.can_select_mixed_files_and_dirs();
            self.pick_and_upload(true, folders, cx);
            return;
        }
        for e in self.local.chosen_entries() {
            let job = TransferJob {
                direction: Direction::Upload,
                local: self.local.path.join(&e.name),
                remote: remote_join(&self.server.path, &e.name),
                folder: e.is_folder(),
            };
            let exists = self.server.entries.iter().any(|x| x.name == e.name);
            self.start_or_confirm(job, e.name, exists, cx);
        }
    }

    /// Upload whole folders, where the open panel cannot offer files and
    /// folders together.
    fn upload_folder(&mut self, cx: &mut Context<Self>) {
        self.pick_and_upload(false, true, cx);
    }

    /// Upload without the Mac side shown: choose files or folders in the
    /// open panel and copy them into the server folder. Ask for both only if
    /// `can_select_mixed_files_and_dirs`: elsewhere the panel then takes
    /// folders alone.
    fn pick_and_upload(&mut self, files: bool, directories: bool, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files,
            directories,
            multiple: true,
            prompt: Some("Upload".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        let dest = v.server.path.clone();
                        v.upload_paths(paths, dest, cx);
                    }
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(e)) => {
                        v.server.note = Some(format!(
                            "No file picker is available ({e}). Choose \u{201c}Side by side\u{201d} to upload."
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Uploads files or folders from this Mac into the server folder `dest`
    /// (the open-file panel, or a drop from Finder).
    fn upload_paths(&mut self, paths: Vec<PathBuf>, dest: String, cx: &mut Context<Self>) {
        if self.remote.is_none() || dest.is_empty() {
            return;
        }
        let here = dest == self.server.path;
        for p in paths {
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let job = TransferJob {
                direction: Direction::Upload,
                remote: remote_join(&dest, &name),
                folder: p.is_dir(),
                local: p,
            };
            // Only names in the open folder are known; elsewhere a file of
            // the same name is replaced, as a Finder copy would ask.
            let exists = here && self.server.entries.iter().any(|x| x.name == name);
            self.start_or_confirm(job, name, exists, cx);
        }
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        for e in self.server.chosen_entries() {
            let job = TransferJob {
                direction: Direction::Download,
                local: self.local.path.join(&e.name),
                remote: remote_join(&self.server.path, &e.name),
                folder: e.is_folder(),
            };
            let exists = self.local.entries.iter().any(|x| x.name == e.name);
            self.start_or_confirm(job, e.name, exists, cx);
        }
    }

    fn start_or_confirm(
        &mut self,
        job: TransferJob,
        name: String,
        exists: bool,
        cx: &mut Context<Self>,
    ) {
        if !exists {
            self.start_transfer(job, name, cx);
            return;
        }
        let where_ = match job.direction {
            Direction::Upload => format!("on {}", self.host_name),
            Direction::Download => format!("on {THIS_COMPUTER}"),
        };
        let this = cx.weak_entity();
        let body = if job.folder {
            format!(
                "A folder with this name already exists {where_}. Files in it with the same names are replaced."
            )
        } else {
            format!("A file with this name already exists {where_}. It will be replaced.")
        };
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Replace \u{201c}{name}\u{201d}?"),
                body,
                "Replace",
                move |cx| {
                    let (job, name) = (job.clone(), name.clone());
                    this.update(cx, |v, cx| v.start_transfer(job, name, cx))
                        .map_err(|_| "The tab is closed.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn start_transfer(&mut self, job: TransferJob, name: String, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let id = self.next_transfer;
        self.next_transfer += 1;
        let direction = job.direction;
        self.transfers.push(TransferRow {
            id,
            name,
            direction,
            done: 0,
            total: None,
            state: TransferState::Running,
        });
        let this = cx.weak_entity();
        let progress_view = this.clone();
        let cancel = remote.transfer(
            job,
            cx,
            Box::new(move |done, total, cx| {
                let _ = progress_view.update(cx, |v, cx| {
                    if let Some(r) = v.transfers.iter_mut().find(|r| r.id == id) {
                        r.done = done;
                        r.total = total.or(r.total);
                        cx.notify();
                    }
                });
            }),
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.cancels.remove(&id);
                    let finished = r.is_ok();
                    if let Some(row) = v.transfers.iter_mut().find(|r| r.id == id) {
                        row.state = match r {
                            Ok(n) => {
                                row.done = n;
                                row.total = Some(row.total.unwrap_or(n).max(n));
                                TransferState::Done
                            }
                            Err(e) if e == "Cancelled" => TransferState::Cancelled,
                            Err(e) => TransferState::Failed(e),
                        };
                    }
                    if finished {
                        cx.emit(FilesEvent::TransferDone);
                    }
                    // Show the new file on the side it arrived at.
                    match direction {
                        Direction::Upload => {
                            let p = v.server.path.clone();
                            v.open_remote(p, cx);
                        }
                        Direction::Download => {
                            let p = v.local.path.clone();
                            v.open_local(p, cx);
                            if !v.show_mac {
                                v.server.note = Some(format!(
                                    "Downloads go to {} (choose \u{201c}Side by side\u{201d} to pick the folder).",
                                    local_display(&v.local.path, v.home.as_deref())
                                ));
                            }
                        }
                    }
                    cx.notify();
                });
            }),
        );
        self.cancels.insert(id, cancel);
        cx.notify();
    }

    fn cancel_transfer(&mut self, id: u64) {
        if let Some(c) = self.cancels.get(&id) {
            c.store(true, Ordering::Relaxed);
        }
    }

    fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.transfers.retain(|r| r.state == TransferState::Running);
        cx.notify();
    }

    fn new_folder(&mut self, cx: &mut Context<Self>) {
        let side = self.active;
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            NameDialog::new(
                "New folder",
                "Create",
                "",
                move |name, cx| {
                    let name = name.trim().to_string();
                    if name.is_empty() || name.contains('/') {
                        return Err("Enter a name without \u{201c}/\u{201d}.".into());
                    }
                    this.update(cx, |v, cx| v.create_folder(side, name, cx))
                        .map_err(|_| "The tab is closed.".to_string())?
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn create_folder(
        &mut self,
        side: Side,
        name: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match side {
            Side::Local => {
                let p = self.local.path.join(&name);
                std::fs::create_dir(&p).map_err(|e| format!("Could not create {name}: {e}"))?;
                let dir = self.local.path.clone();
                self.open_local(dir, cx);
                self.local.select_one(Some(name));
                Ok(())
            }
            Side::Remote => {
                let Some(remote) = self.remote.clone() else {
                    return Err("Not connected.".into());
                };
                let path = remote_join(&self.server.path, &name);
                let this = cx.weak_entity();
                remote.mkdir(
                    path,
                    cx,
                    Box::new(move |r, cx| {
                        let _ = this.update(cx, |v, cx| v.after_remote_change(r, cx));
                    }),
                );
                Ok(())
            }
        }
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let side = self.active;
        let Some(old) = (match side {
            Side::Local => self.local.selected.clone(),
            Side::Remote => self.server.selected.clone(),
        }) else {
            return;
        };
        let this = cx.weak_entity();
        let initial = old.clone();
        let view = cx.new(|cx| {
            NameDialog::new(
                "Rename",
                "Rename",
                &initial,
                move |name, cx| {
                    let name = name.trim().to_string();
                    if name.is_empty() || name.contains('/') {
                        return Err("Enter a name without \u{201c}/\u{201d}.".into());
                    }
                    let old = old.clone();
                    this.update(cx, |v, cx| v.do_rename(side, old, name, cx))
                        .map_err(|_| "The tab is closed.".to_string())?
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn do_rename(
        &mut self,
        side: Side,
        old: String,
        new: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if old == new {
            return Ok(());
        }
        match side {
            Side::Local => {
                let dir = self.local.path.clone();
                if dir.join(&new).exists() {
                    return Err(format!("\u{201c}{new}\u{201d} already exists."));
                }
                std::fs::rename(dir.join(&old), dir.join(&new))
                    .map_err(|e| format!("Could not rename {old}: {e}"))?;
                self.open_local(dir, cx);
                self.local.select_one(Some(new));
                Ok(())
            }
            Side::Remote => {
                if self.server.entries.iter().any(|e| e.name == new) {
                    return Err(format!("\u{201c}{new}\u{201d} already exists."));
                }
                let Some(remote) = self.remote.clone() else {
                    return Err("Not connected.".into());
                };
                let (from, to) = (
                    remote_join(&self.server.path, &old),
                    remote_join(&self.server.path, &new),
                );
                let this = cx.weak_entity();
                remote.rename(
                    from,
                    to,
                    cx,
                    Box::new(move |r, cx| {
                        let _ = this.update(cx, |v, cx| v.after_remote_change(r, cx));
                    }),
                );
                Ok(())
            }
        }
    }

    /// Deletes the selected server entry after asking. Files on this Mac are
    /// deleted in Finder (so they go to the Trash).
    fn delete(&mut self, cx: &mut Context<Self>) {
        let items = self.server.chosen_entries();
        if items.is_empty() {
            return;
        }
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let names: Vec<String> = items.iter().map(|e| e.name.clone()).collect();
        let folders = items.iter().filter(|e| e.is_folder()).count();
        let (title, body) = delete_question(&names, folders);
        let targets: Vec<(String, bool)> = items
            .iter()
            .map(|e| (remote_join(&self.server.path, &e.name), e.is_folder()))
            .collect();
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                "Delete",
                move |cx| {
                    let left = Rc::new(std::cell::Cell::new(targets.len()));
                    for (path, folder) in &targets {
                        let (this, left) = (this.clone(), left.clone());
                        remote.remove(
                            path.clone(),
                            *folder,
                            cx,
                            Box::new(move |r, cx| {
                                left.set(left.get() - 1);
                                // Refresh once the last one is done, or on an error.
                                if left.get() == 0 || r.is_err() {
                                    let _ = this.update(cx, |v, cx| v.after_remote_change(r, cx));
                                }
                            }),
                        );
                    }
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Compress and Extract run commands on the host: only over the tab's
    /// own SSH connection.
    fn can_archive(&self) -> bool {
        self.remote.as_ref().is_some_and(|r| r.can_exec())
    }

    /// Asks for the archive's name, then packs the chosen server items.
    fn compress(&mut self, format: Format, cx: &mut Context<Self>) {
        let names = self.server.chosen_names();
        if names.is_empty() || self.archiving {
            return;
        }
        let this = cx.weak_entity();
        let initial = archive::archive_name(&names, format);
        let view = cx.new(|cx| {
            NameDialog::new(
                format!("Compress to {}", format.ext()),
                "Compress",
                &initial,
                move |name, cx| {
                    let name = name.trim().to_string();
                    let names = names.clone();
                    this.update(cx, |v, cx| v.start_compress(names, name, format, cx))
                        .map_err(|_| "The tab is closed.".to_string())?
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn start_compress(
        &mut self,
        names: Vec<String>,
        out: String,
        format: Format,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let command = archive::compress_command(&self.server.path, &names, &out, format)
            .map_err(str::to_string)?;
        if self.server.entries.iter().any(|e| e.name == out) {
            return Err(format!("\u{201c}{out}\u{201d} already exists."));
        }
        self.run_archive(command, format!("Compressing to {out}\u{2026}"), out, cx);
        Ok(())
    }

    /// Unpacks the server file `name` here or into a new folder.
    fn extract(&mut self, name: String, dest: Dest, cx: &mut Context<Self>) {
        if self.archiving {
            return;
        }
        let command = match archive::extract_command(&self.server.path, &name, &dest) {
            Ok(c) => c,
            Err(e) => {
                self.server.note = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let select = match &dest {
            Dest::Folder(f) => f.clone(),
            Dest::Here => name.clone(),
        };
        self.run_archive(command, format!("Extracting {name}\u{2026}"), select, cx);
    }

    fn run_archive(
        &mut self,
        command: String,
        busy: String,
        select: String,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        self.archiving = true;
        self.server.note = Some(busy);
        cx.notify();
        let this = cx.weak_entity();
        remote.exec(
            command,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.archiving = false;
                    let failed = match r {
                        Ok((exit, stderr)) => archive::outcome(exit, &stderr).message(),
                        Err(e) => Some(e),
                    };
                    v.select_after = Some(select);
                    v.note_after = failed;
                    let p = v.server.path.clone();
                    v.open_remote(p, cx);
                });
            }),
        );
    }

    /// The editor saved the file `path`: its folder, if shown, lists its
    /// new size and time.
    pub fn file_saved(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.conn == Conn::Ready && remote_parent(path) == self.server.path {
            self.select_after = self.server.selected.clone();
            self.after_remote_change(Ok(()), cx);
        }
    }

    fn after_remote_change(&mut self, r: Result<(), String>, cx: &mut Context<Self>) {
        if let Err(e) = r {
            self.server.note = Some(e);
        }
        let p = self.server.path.clone();
        self.open_remote(p, cx);
    }

    // ----- rendering -----

    fn render_pane(&self, side: Side, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let (title, path_field, pane_error, note, entries, selected, ready) = match side {
            Side::Local => (
                THIS_COMPUTER_TITLE.to_string(),
                self.local_field.clone(),
                self.local.error.clone(),
                self.local.note.clone(),
                visible_entries(&self.local.entries, self.show_hidden),
                self.local
                    .chosen_entries()
                    .into_iter()
                    .map(|e| e.name)
                    .collect::<Vec<_>>(),
                true,
            ),
            Side::Remote => (
                self.host_name.clone(),
                self.server_field.clone(),
                self.server.error.clone(),
                self.server.note.clone(),
                self.server_shown(cx),
                self.server
                    .chosen_entries()
                    .into_iter()
                    .map(|e| e.name)
                    .collect::<Vec<_>>(),
                self.conn == Conn::Ready && !self.server.path.is_empty(),
            ),
        };
        let summary = match side {
            Side::Local => selection_summary(&self.local.entries, &selected),
            Side::Remote => selection_summary(&self.server.entries, &selected),
        };
        let chosen_count = selected.len();
        let active = self.active == side;
        let id_base = match side {
            Side::Local => "local",
            Side::Remote => "remote",
        };
        let header = match side {
            Side::Remote => self.render_nav(theme, cx),
            Side::Local => div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(SharedString::from(title.clone())),
                )
                .child(
                    icon_button(SharedString::from(format!("{id_base}-up")), theme)
                        .child("\u{2191}")
                        .tooltip(tooltip("Up one folder"))
                        .on_click(cx.listener(move |this, _, _, cx| this.go_up(side, cx))),
                )
                .child(div().flex_1().min_w_0().child(path_field)),
        };

        let mut body = div().flex().flex_col().flex_1().min_h_0();
        if let Some(n) = note {
            body = body.child(
                div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.warning)
                    .child(n),
            );
        }
        if side == Side::Remote && !ready {
            let msg: SharedString = match &self.conn {
                Conn::Connecting => format!("Connecting to {}\u{2026}", self.host_name).into(),
                // The app's error text already says "could not connect: …".
                Conn::Failed(e) => upper_first(e).into(),
                Conn::Ready => "Opening\u{2026}".into(),
            };
            let failed = matches!(self.conn, Conn::Failed(_));
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .text_color(if failed {
                            theme.danger
                        } else {
                            theme.text_muted
                        })
                        .child(msg)
                        .when(failed, |d| {
                            d.child(
                                button("files-retry", "Try again", ButtonKind::Secondary, theme)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.connecting(cx);
                                        cx.emit(FilesEvent::Reconnect);
                                    })),
                            )
                        }),
                );
        }
        if let Some(e) = pane_error {
            body = body.child(
                div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.danger)
                    .child(e),
            );
        }

        let remote_cols = side == Side::Remote;
        let total = match side {
            Side::Local => entries.len(),
            Side::Remote => self
                .server
                .entries
                .iter()
                .filter(|e| self.show_hidden || !e.is_hidden())
                .count(),
        };
        let shown_count = entries.len();
        let content = if side == Side::Remote && self.grid {
            self.render_grid(entries, selected, theme, cx)
        } else {
            let col_head = |label: &'static str, w: Option<f32>| {
                let d = div().overflow_hidden().whitespace_nowrap().child(label);
                match w {
                    Some(w) => d.w(px(w)).flex_shrink_0(),
                    None => d.flex_1().min_w_0(),
                }
            };
            // Row 0 is "..", then the entries.
            let count = entries.len() + 1;
            let order: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
            let all = all_chosen(&selected, &order);
            let rows = Rc::new(entries);
            let theme_c = theme.clone();
            let list = uniform_list(
                SharedString::from(format!("{id_base}-rows")),
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let now = SystemTime::now();
                    range
                        .map(|i| {
                            let entry = (i > 0).then(|| rows[i - 1].clone());
                            let is_sel = entry.as_ref().is_some_and(|e| selected.contains(&e.name));
                            this.render_row(
                                side,
                                i,
                                entry,
                                is_sel && active,
                                is_sel,
                                now,
                                &theme_c,
                                cx,
                            )
                        })
                        .collect()
                }),
            )
            .flex_1()
            .min_h_0();
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .px(px(12.0))
                        .py(px(5.0))
                        .gap(px(8.0))
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            checkbox(
                                SharedString::from(format!("{id_base}-tick-all")),
                                all,
                                !order.is_empty(),
                                gpui::Empty,
                                theme,
                            )
                            .flex_shrink_0()
                            .tooltip(tooltip("Select everything"))
                            .on_click(cx.listener(move |this, _, _, cx| this.choose_all(side, cx))),
                        )
                        .child(col_head("Name", None))
                        .child(col_head("Size", Some(72.0)))
                        .child(col_head("Modified", Some(110.0)))
                        .when(remote_cols, |d| {
                            d.child(col_head("Permissions", Some(92.0)))
                        }),
                )
                .child(list)
        };
        body = body.child(content);

        if side == Side::Local {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(header)
                .child(body);
        }
        let searching = !self.search.read(cx).text().trim().is_empty();
        let link = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .text_color(theme.accent)
                .cursor_pointer()
                .hover(|s| s.text_color(theme.text))
                .child(label)
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    // Files and folders dropped from Finder upload here.
                    .when(side == Side::Remote && ready, |d| {
                        let soft = theme.accent_soft;
                        d.drag_over::<ExternalPaths>(move |st, _, _, _| st.bg(soft))
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                let dest = this.server.path.clone();
                                this.upload_paths(paths.paths().to_vec(), dest, cx);
                            }))
                    })
                    .when(self.show_tree && !self.show_mac, |d| {
                        d.child(self.render_tree(theme, cx))
                            .child(div().w(px(1.0)).h_full().bg(theme.border))
                    })
                    .child(body),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(5.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(summary.unwrap_or_else(|| items_text(shown_count, total, searching)))
                    .when(shown_count > chosen_count, |d| {
                        d.child(
                            link("files-all", "Select all").on_click(
                                cx.listener(move |this, _, _, cx| this.choose_all(side, cx)),
                            ),
                        )
                    })
                    .when(chosen_count > 0, |d| {
                        d.child(link("files-clear", "Clear").on_click(
                            cx.listener(move |this, _, _, cx| this.select(side, None, cx)),
                        ))
                    }),
            )
    }

    /// The server pane's navigation: folder tree, back, forward, up, the
    /// path (a breadcrumb, or a field when typing) and search.
    fn render_nav(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let dot = match &self.conn {
            Conn::Ready => theme.success,
            Conn::Connecting => theme.warning,
            Conn::Failed(_) => theme.danger,
        };
        let nav = |id: &'static str, label: &'static str, enabled: bool, tip: &'static str| {
            let b = icon_button(id, theme).child(label).tooltip(tooltip(tip));
            if enabled { b } else { disabled(b) }
        };
        let path: gpui::AnyElement = if self.editing_path || self.server.path.is_empty() {
            self.server_field.clone().into_any_element()
        } else {
            let mut crumbs = div()
                .id("breadcrumb")
                .flex()
                .flex_row()
                .items_center()
                .h(px(30.0))
                .px(px(6.0))
                .rounded(px(7.0))
                .bg(theme.bg_input)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .font_family(theme.mono_font.clone())
                .text_size(px(12.5));
            for (i, (label, to)) in breadcrumbs(&self.server.path).into_iter().enumerate() {
                if i > 1 {
                    crumbs = crumbs.child(
                        div()
                            .px(px(2.0))
                            .text_color(theme.text_muted)
                            .child("\u{203a}"),
                    );
                }
                crumbs = crumbs.child(
                    div()
                        .id(("crumb", i))
                        .flex_shrink_0()
                        .px(px(5.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.border))
                        .child(label)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.go_remote(to.clone(), cx)),
                        ),
                );
            }
            // The empty space switches to typing a path.
            crumbs = crumbs.child(
                div()
                    .id("crumb-edit")
                    .flex_1()
                    .h_full()
                    .cursor(gpui::CursorStyle::IBeam)
                    .tooltip(tooltip("Type a path"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.editing_path = true;
                        this.server_field.update(cx, |f, cx| f.focus(window, cx));
                        cx.notify();
                    })),
            );
            crumbs.into_any_element()
        };
        // Sort and view, for the server side.
        let sorts: Vec<DropdownItem> = SortBy::ALL
            .into_iter()
            .flat_map(|by| [(by, true), (by, false)])
            .map(|(by, asc)| {
                let selected = self.sort_by == by && self.ascending == asc;
                let this = cx.weak_entity();
                DropdownItem::new(sort_label(by, asc), selected, move |_, _, cx| {
                    let _ = this.update(cx, |v, cx| {
                        v.sort_by = by;
                        v.ascending = asc;
                        v.sort_open = false;
                        cx.notify();
                    });
                })
            })
            .collect();
        let (toggle, dismiss) = (cx.weak_entity(), cx.weak_entity());
        let sort = dropdown(
            "files-sort",
            format!("Sort: {}", sort_label(self.sort_by, self.ascending)),
            self.sort_open,
            self.conn == Conn::Ready,
            sorts,
            move |_, _, cx| {
                let _ = toggle.update(cx, |v, cx| {
                    v.sort_open = !v.sort_open;
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = dismiss.update(cx, |v, cx| {
                    v.sort_open = false;
                    cx.notify();
                });
            },
            theme,
        );
        let view = segments(theme)
            .flex_none()
            .child(
                segment("files-grid", "Grid", self.grid, true, theme)
                    .h(px(24.0))
                    .on_click(cx.listener(|this, _, _, cx| this.set_grid(true, cx))),
            )
            .child(
                segment("files-list", "List", !self.grid, true, theme)
                    .h(px(24.0))
                    .on_click(cx.listener(|this, _, _, cx| this.set_grid(false, cx))),
            );
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(crate::chrome::status_dot(dot, 7.0, theme))
                    .child(SharedString::from(self.host_name.clone())),
            )
            .when(!self.show_mac, |d| {
                d.child(
                    icon_button("tree-toggle", theme)
                        .child(sidebar_glyph(if self.show_tree {
                            theme.accent
                        } else {
                            theme.text_muted
                        }))
                        .tooltip(tooltip("Show or hide the folder tree"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tree = !this.show_tree;
                            cx.notify();
                        })),
                )
            })
            .child(
                nav("nav-back", "\u{2039}", self.history.can_back(), "Back")
                    .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
            )
            .child(
                nav(
                    "nav-forward",
                    "\u{203a}",
                    self.history.can_forward(),
                    "Forward",
                )
                .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
            )
            .child(
                nav(
                    "nav-up",
                    "\u{2191}",
                    self.server.path != "/",
                    "Up one folder",
                )
                .on_click(cx.listener(|this, _, _, cx| this.go_up(Side::Remote, cx))),
            )
            .child(
                nav("nav-refresh", "\u{21bb}", true, "Refresh")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(div().flex_1().min_w_0().child(path))
            .child(
                div()
                    .w(px(180.0))
                    .flex_shrink_0()
                    .child(self.search.clone()),
            )
            .child(div().w(px(130.0)).flex_shrink_0().child(sort))
            .child(view)
    }

    /// The folder tree, from `/`, opened down to the current folder.
    fn render_tree(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let mut list = div()
            .id("folder-tree")
            .flex()
            .flex_col()
            .w(px(230.0))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .py(px(6.0))
            .child(
                div()
                    .px(px(12.0))
                    .pb(px(4.0))
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("FOLDERS"),
            );
        for (i, (path, name, depth, open)) in self.tree_rows().into_iter().enumerate() {
            let current = path == self.server.path;
            let (toggle_path, go_path) = (path.clone(), path.clone());
            list = list.child(
                div()
                    .id(("tree-row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(26.0))
                    .pl(px(8.0 + depth as f32 * 14.0))
                    .pr(px(8.0))
                    .mx(px(4.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(current, |d| d.bg(theme.accent_soft))
                    .when(!current, |d| d.hover(|s| s.bg(theme.bg_input)))
                    .child(
                        div()
                            .id(("tree-toggle", i))
                            .w(px(12.0))
                            .flex_shrink_0()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(if open { "\u{25be}" } else { "\u{25b8}" })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_tree_node(toggle_path.clone(), cx)
                            })),
                    )
                    .child(folder_glyph(px(15.0), px(12.0), theme.accent))
                    .child(div().min_w_0().truncate().child(name))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.go_remote(go_path.clone(), cx)),
                    ),
            );
        }
        list
    }

    /// The server folder as a grid of icons.
    fn render_grid(
        &self,
        entries: Vec<FileEntry>,
        selected: Vec<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut grid = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(10.0))
            .p(px(12.0));
        for (i, e) in entries.into_iter().enumerate() {
            let is_sel = selected.contains(&e.name);
            let sub = tile_subtitle(&e);
            let icon: gpui::AnyElement = match e.kind {
                FileKind::Folder => {
                    folder_glyph(px(34.0), px(27.0), theme.accent).into_any_element()
                }
                _ if e.link_target.is_some() => file_glyph(theme.accent).into_any_element(),
                _ => file_glyph(theme.text_muted).into_any_element(),
            };
            let (clicked, menu_entry) = (e.clone(), e.clone());
            grid = grid.child(
                div()
                    .id(("tile", i))
                    .relative()
                    .child(
                        div()
                            .absolute()
                            .top(px(6.0))
                            .left(px(6.0))
                            .child(self.tick_box(
                                Side::Remote,
                                ("gtick", i),
                                e.name.clone(),
                                is_sel,
                                theme,
                                cx,
                            )),
                    )
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .w(px(118.0))
                    .h(px(104.0))
                    .px(px(6.0))
                    .rounded(px(8.0))
                    .border_1()
                    .cursor_pointer()
                    .when(is_sel, |d| {
                        d.bg(theme.accent_soft).border_color(theme.accent)
                    })
                    .when(!is_sel, |d| {
                        d.border_color(theme.border)
                            .bg(theme.bg_sidebar)
                            .hover(|s| s.bg(theme.bg_input))
                    })
                    .child(icon)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .text_size(px(12.5))
                            .when(e.is_hidden(), |d| d.text_color(theme.text_muted))
                            .child(div().min_w_0().truncate().child(e.name.clone())),
                    )
                    .when(!sub.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .flex()
                                .justify_center()
                                .text_size(px(11.0))
                                .text_color(if e.link_target.is_some() {
                                    theme.accent
                                } else {
                                    theme.text_muted
                                })
                                .child(div().min_w_0().truncate().child(sub)),
                        )
                    })
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.focus.focus(window, cx);
                        this.click(Side::Remote, clicked.name.clone(), &ev.modifiers(), cx);
                        if ev.click_count() >= 2 {
                            this.activate(Side::Remote, &clicked, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.open_item_menu(ev.position, menu_entry.clone(), cx)
                        }),
                    ),
            );
        }
        div().flex().flex_col().flex_1().min_h_0().child(
            div()
                .id("grid-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(grid),
        )
    }

    fn open_item_menu(&mut self, at: Point<Pixels>, entry: FileEntry, cx: &mut Context<Self>) {
        self.active = Side::Remote;
        // Right-clicking one of several chosen items keeps them all chosen.
        if !self.server.is_chosen(&entry.name) {
            self.server.select_one(Some(entry.name.clone()));
        }
        self.item_menu = Some((at, entry));
        cx.stop_propagation();
        cx.notify();
    }

    /// The right-click menu of a server item.
    fn render_item_menu(
        &self,
        at: Point<Pixels>,
        entry: &FileEntry,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let item = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .when(danger, |d| d.text_color(theme.danger))
                .hover(|s| s.bg(theme.accent_soft))
                .child(label)
        };
        let path = remote_join(&self.server.path, &entry.name);
        let folder = entry.clone();
        let mut list = div()
            .id("files-item-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(170.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.item_menu = None;
                cx.notify();
            }));
        if entry.is_folder() {
            list = list.child(item("im-open", "Open", false).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.item_menu = None;
                    this.activate(Side::Remote, &folder, cx);
                },
            )));
        }
        if !entry.is_folder() {
            let (file, other, at) = (entry.clone(), entry.clone(), path.clone());
            list = list
                .child(item("im-edit", "Edit", false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.item_menu = None;
                        this.edit(&file, cx);
                    },
                )))
                .when(entry.size.unwrap_or(0) <= EDIT_MAX_BYTES, |l| {
                    l.child(
                        item("im-other", OPEN_ELSEWHERE, false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.item_menu = None;
                                this.open_elsewhere(other.clone(), at.clone(), cx);
                            },
                        )),
                    )
                });
        }
        list = list
            .child(item("im-download", "Download", false).on_click(cx.listener(
                |this, _, _, cx| {
                    this.item_menu = None;
                    this.download(cx);
                },
            )))
            .when(self.can_archive() && !self.archiving, |l| {
                l.child(
                    item("im-zip", "Compress to .zip\u{2026}", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.item_menu = None;
                            this.compress(Format::Zip, cx);
                        },
                    )),
                )
                .child(
                    item("im-targz", "Compress to .tar.gz\u{2026}", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.item_menu = None;
                            this.compress(Format::TarGz, cx);
                        },
                    )),
                )
            })
            .when(
                self.can_archive()
                    && !self.archiving
                    && !entry.is_folder()
                    && Format::of(&entry.name).is_some()
                    && self.server.chosen_names().len() <= 1,
                |l| {
                    let (here, into) = (entry.name.clone(), entry.name.clone());
                    let folder = archive::folder_name(&entry.name);
                    l.child(
                        item("im-extract", "Extract here", false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.item_menu = None;
                                this.extract(here.clone(), Dest::Here, cx);
                            },
                        )),
                    )
                    .child(
                        div()
                            .id("im-extract-to")
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.accent_soft))
                            .child(format!("Extract to \u{201c}{folder}\u{201d}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.item_menu = None;
                                this.extract(into.clone(), Dest::Folder(folder.clone()), cx);
                            })),
                    )
                },
            )
            .child(
                item("im-rename", "Rename\u{2026}", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        // Rename the item that was right-clicked, even among several.
                        if let Some((_, e)) = this.item_menu.take() {
                            this.server.select_one(Some(e.name));
                        }
                        this.rename(cx);
                    },
                )),
            )
            .child(item("im-copy", "Copy path", false).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.item_menu = None;
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
                    cx.notify();
                },
            )))
            .child(div().my(px(4.0)).h(px(1.0)).bg(theme.border))
            .child(
                item("im-delete", "Delete\u{2026}", true).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.item_menu = None;
                        this.delete(cx);
                    },
                )),
            );
        deferred(anchored().position(at).snap_to_window().child(list))
            .with_priority(1)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &mut self,
        side: Side,
        index: usize,
        entry: Option<FileEntry>,
        focused_sel: bool,
        selected: bool,
        now: SystemTime,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let id_base = match side {
            Side::Local => "lrow",
            Side::Remote => "rrow",
        };
        let row = div()
            .id((SharedString::from(id_base), index))
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .h(px(28.0))
            .px(px(12.0))
            .cursor_pointer()
            .when(focused_sel, |d| d.bg(theme.accent_soft))
            .when(selected && !focused_sel, |d| d.bg(theme.bg_input))
            .when(!selected, |d| d.hover(|s| s.bg(theme.bg_input)));
        let Some(e) = entry else {
            // "..": up one folder.
            return row
                .text_color(theme.text_muted)
                .child(div().w(px(15.0)).flex_shrink_0())
                .child("..")
                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                    this.active = side;
                    if ev.click_count() >= 2 {
                        this.go_up(side, cx);
                    } else {
                        this.select(side, None, cx);
                    }
                }))
                .into_any_element();
        };
        let icon = match e.kind {
            FileKind::Folder => "\u{25b8}",
            FileKind::Link => "\u{21aa}",
            _ => " ",
        };
        let name = if e.is_folder() {
            format!("{}/", e.name)
        } else {
            e.name.clone()
        };
        let cell = |text: String, w: f32| {
            div()
                .w(px(w))
                .flex_shrink_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(theme.text_muted)
                .child(text)
        };
        let clicked = e.clone();
        let menu_entry = e.clone();
        let tick_id = match side {
            Side::Local => "ltick",
            Side::Remote => "rtick",
        };
        let drop_folder = e.is_folder().then(|| e.name.clone());
        row.child(self.tick_box(side, (tick_id, index), e.name.clone(), selected, theme, cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .w(px(10.0))
                            .flex_shrink_0()
                            .text_color(theme.text_muted)
                            .child(icon),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .when(e.is_hidden(), |d| d.text_color(theme.text_muted))
                            .child(name),
                    ),
            )
            .child(cell(size_text(&e), 72.0))
            .child(cell(modified_text(e.modified, now), 110.0))
            .when(side == Side::Remote, |d| {
                d.child(
                    cell(mode_text(&e), 92.0)
                        .font_family(theme.mono_font.clone())
                        .text_size(px(11.5)),
                )
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.click(side, clicked.name.clone(), &ev.modifiers(), cx);
                if ev.click_count() >= 2 {
                    this.activate(side, &clicked, cx);
                }
            }))
            .when(side == Side::Remote, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.open_item_menu(ev.position, menu_entry.clone(), cx)
                    }),
                )
            })
            .when(side == Side::Remote && drop_folder.is_some(), |d| {
                let soft = theme.accent;
                let folder = drop_folder.clone().unwrap_or_default();
                d.drag_over::<ExternalPaths>(move |st, _, _, _| st.border_1().border_color(soft))
                    .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                        cx.stop_propagation();
                        let dest = remote_join(&this.server.path, &folder);
                        this.upload_paths(paths.paths().to_vec(), dest, cx);
                    }))
            })
            .into_any_element()
    }

    /// Files open in Mac apps: each saves back to the server.
    fn render_edits(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let link = |id: (&'static str, usize), label: &'static str| {
            div()
                .id(id)
                .text_color(theme.accent)
                .cursor_pointer()
                .hover(|s| s.text_color(theme.text))
                .child(label)
        };
        let mut list = div().flex().flex_col().gap(px(4.0));
        for s in &self.edits {
            let (id, local) = (s.id, s.local.clone());
            let status = if s.busy {
                "Saving to the server\u{2026}".to_string()
            } else if let Some(t) = &s.last_saved {
                format!("Saved to the server at {t}")
            } else {
                format!("Open on {THIS_COMPUTER}; saving uploads it")
            };
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(220.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(s.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(status),
                    )
                    .child(
                        link(("edit-open", id as usize), "Open")
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&local))),
                    )
                    .child(
                        link(("edit-stop", id as usize), "Stop editing")
                            .on_click(cx.listener(move |this, _, _, cx| this.stop_editing(id, cx))),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(12.5))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(format!("Editing on {THIS_COMPUTER}")),
            )
            .child(list)
    }

    fn render_transfers(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().flex().flex_col().gap(px(4.0));
        for r in self.transfers.iter().rev().take(6) {
            let id = r.id;
            let running = r.state == TransferState::Running;
            let failed = matches!(r.state, TransferState::Failed(_));
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(220.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(r.label()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(5.0))
                            .rounded(px(3.0))
                            .bg(theme.bg_input)
                            .child(
                                div()
                                    .h_full()
                                    .rounded(px(3.0))
                                    .w(relative(r.fraction().unwrap_or(0.0)))
                                    .bg(if failed { theme.danger } else { theme.accent }),
                            ),
                    )
                    .child(
                        div()
                            .w(px(220.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(if failed {
                                theme.danger
                            } else {
                                theme.text_muted
                            })
                            .child(r.status_text()),
                    )
                    .child(div().w(px(52.0)).flex_shrink_0().when(running, |d| {
                        d.child(
                            div()
                                .id(("transfer-cancel", id as usize))
                                .text_color(theme.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme.text))
                                .child("Cancel")
                                .on_click(
                                    cx.listener(move |this, _, _, _| this.cancel_transfer(id)),
                                ),
                        )
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(12.5))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Transfers"),
                    )
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(transfers_summary(&self.transfers)),
                    )
                    .child(div().flex_1())
                    .when(
                        self.transfers
                            .iter()
                            .any(|r| r.state != TransferState::Running),
                        |d| {
                            d.child(
                                div()
                                    .id("transfers-clear")
                                    .text_color(theme.text_muted)
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(theme.text))
                                    .child("Clear finished")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.clear_finished(cx)),
                                    ),
                            )
                        },
                    ),
            )
            .child(list)
    }
}

impl Render for FilesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let ready = self.conn == Conn::Ready && !self.server.path.is_empty();
        let local_sel = self.local.selected.is_some();
        let server_sel = self.server.selected.is_some();
        // Rename works on one item at a time.
        let active_one = match self.active {
            Side::Local => self.local.chosen.len() < 2 && local_sel,
            Side::Remote => self.server.chosen.len() < 2 && server_sel,
        };
        let one_server_file = {
            let chosen = self.server.chosen_entries();
            chosen.len() == 1 && !chosen[0].is_folder()
        };
        let tool = |id: &'static str, label: &'static str, enabled: bool, kind: ButtonKind| {
            let b = button(id, label, kind, &theme).h(px(28.0)).px(px(12.0));
            (b, enabled)
        };
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.bg_sidebar);
        let mixed_picker = cx.can_select_mixed_files_and_dirs();
        let mut buttons: Vec<(gpui::Stateful<gpui::Div>, bool, ToolAction)> = vec![
            {
                let (b, e) = tool(
                    "files-upload",
                    "\u{2191} Upload",
                    ready && (local_sel || !self.show_mac),
                    ButtonKind::Secondary,
                );
                (
                    b.tooltip(tooltip(if self.show_mac {
                        format!("Copy the selected item on {THIS_COMPUTER} to the server folder")
                    } else if mixed_picker {
                        format!("Choose files or folders on {THIS_COMPUTER} to copy to the server folder")
                    } else {
                        format!("Choose files on {THIS_COMPUTER} to copy to the server folder")
                    })),
                    e,
                    FilesView::upload,
                )
            },
            {
                let (b, e) = tool(
                    "files-download",
                    "\u{2193} Download",
                    ready && server_sel,
                    ButtonKind::Secondary,
                );
                (
                    b.tooltip(tooltip(if self.show_mac {
                        format!("Copy the selected server item to the folder on {THIS_COMPUTER}")
                    } else {
                        format!("Copy the selected server item to Downloads on {THIS_COMPUTER}")
                    })),
                    e,
                    FilesView::download,
                )
            },
            {
                let (b, e) = tool(
                    "files-mkdir",
                    "New folder",
                    self.active == Side::Local || ready,
                    ButtonKind::Secondary,
                );
                (b, e, FilesView::new_folder)
            },
            {
                let (b, e) = tool(
                    "files-edit",
                    "Edit",
                    ready && self.active == Side::Remote && one_server_file,
                    ButtonKind::Secondary,
                );
                (
                    b.tooltip(tooltip("Edit the selected server file in a tab")),
                    e,
                    FilesView::edit_selected,
                )
            },
            {
                let (b, e) = tool(
                    "files-newfile",
                    "New file",
                    self.active == Side::Remote && ready,
                    ButtonKind::Secondary,
                );
                (
                    b.tooltip(tooltip("Create an empty file in the server folder")),
                    e,
                    FilesView::new_file,
                )
            },
            {
                let (b, e) = tool(
                    "files-rename",
                    "Rename",
                    active_one && (self.active == Side::Local || ready),
                    ButtonKind::Secondary,
                );
                (b, e, FilesView::rename)
            },
            {
                let (b, e) = tool(
                    "files-delete",
                    "Delete",
                    self.active == Side::Remote && ready && server_sel,
                    ButtonKind::Danger,
                );
                (
                    b.tooltip(tooltip(
                        format!("Delete the selected server items (files on {THIS_COMPUTER}: use {FILE_MANAGER})"),
                    )),
                    e,
                    FilesView::delete,
                )
            },
        ];
        if !self.show_mac && !mixed_picker {
            let (b, e) = tool(
                "files-upload-folder",
                "\u{2191} Upload folder",
                ready,
                ButtonKind::Secondary,
            );
            buttons.insert(
                1,
                (
                    b.tooltip(tooltip(format!(
                        "Choose folders on {THIS_COMPUTER} to copy to the server folder"
                    ))),
                    e,
                    FilesView::upload_folder,
                ),
            );
        }
        for (b, enabled, action) in buttons {
            bar = bar.child(if enabled {
                b.on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
                    .into_any_element()
            } else {
                disabled(b).into_any_element()
            });
        }
        bar = bar
            .child(div().flex_1())
            .child(
                segments(&theme)
                    .child(
                        segment(
                            "files-side-by-side",
                            "Side by side",
                            self.show_mac,
                            true,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.show_mac {
                                this.toggle_show_mac(cx);
                            }
                        })),
                    )
                    .child(
                        segment(
                            "files-server-only",
                            "Server only",
                            !self.show_mac,
                            true,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.show_mac {
                                this.toggle_show_mac(cx);
                            }
                        })),
                    ),
            )
            .child(
                checkbox(
                    "files-hidden",
                    self.show_hidden,
                    true,
                    "Show hidden files",
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_hidden = !this.show_hidden;
                    cx.notify();
                })),
            );

        div()
            .id("files-view")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(bar)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .when(self.show_mac, |d| {
                        d.child(self.render_pane(Side::Local, &theme, cx))
                            .child(div().w(px(1.0)).h_full().bg(theme.border))
                    })
                    .child(self.render_pane(Side::Remote, &theme, cx)),
            )
            .when(!self.edits.is_empty(), |d| {
                d.child(self.render_edits(&theme, cx))
            })
            .when(!self.transfers.is_empty(), |d| {
                d.child(self.render_transfers(&theme, cx))
            })
            .children(
                self.item_menu
                    .clone()
                    .map(|(at, e)| self.render_item_menu(at, &e, &theme, cx)),
            )
    }
}

/// "Name ↑", "Size ↓".
fn sort_label(by: SortBy, ascending: bool) -> String {
    format!(
        "{} {}",
        by.label(),
        if ascending { "\u{2191}" } else { "\u{2193}" }
    )
}

/// `text` with its first letter in upper case.
fn upper_first(text: &str) -> String {
    let mut c = text.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The names of the folders in `entries`, sorted, for the folder tree.
fn folder_names(entries: &[FileEntry]) -> Vec<String> {
    let mut v: Vec<String> = entries
        .iter()
        .filter(|e| e.is_folder())
        .map(|e| e.name.clone())
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

/// A small square button for the Files navigation bar.
fn icon_button(id: impl Into<gpui::ElementId>, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(26.0))
        .rounded(px(6.0))
        .text_size(px(16.0))
        .text_color(theme.text_muted)
        .cursor_pointer()
        .hover(|s| s.bg(theme.bg_input).text_color(theme.text))
}

/// A line-drawn folder of the given size.
fn folder_glyph(w: Pixels, h: Pixels, color: Hsla) -> gpui::Div {
    let tab_h = h * 0.28;
    div()
        .relative()
        .flex_shrink_0()
        .w(w)
        .h(h)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(w * 0.45)
                .h(tab_h + px(1.0))
                .border_1()
                .border_b_0()
                .border_color(color)
                .rounded_tl(px(2.0))
                .rounded_tr(px(2.0)),
        )
        .child(
            div()
                .absolute()
                .top(tab_h)
                .left_0()
                .w(w)
                .h(h - tab_h)
                .border_1()
                .border_color(color)
                .rounded(px(2.5)),
        )
}

/// A line-drawn page with a folded corner (24 x 30).
fn file_glyph(color: Hsla) -> gpui::Div {
    div()
        .relative()
        .flex_shrink_0()
        .w(px(24.0))
        .h(px(30.0))
        .child(
            div()
                .absolute()
                .inset_0()
                .border_1()
                .border_color(color)
                .rounded(px(2.5)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .size(px(8.0))
                .border_l_1()
                .border_b_1()
                .border_color(color)
                .rounded_bl(px(2.0)),
        )
}

/// A panel-with-sidebar outline, for the folder tree toggle.
fn sidebar_glyph(color: Hsla) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .w(px(15.0))
        .h(px(12.0))
        .border_1()
        .border_color(color)
        .rounded(px(2.0))
        .child(div().w(px(4.0)).h_full().border_r_1().border_color(color))
}

/// A file's modification time, if it can be read.
fn mtime(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The time now as "14:02", for "Saved 14:02".
fn chrono_now() -> String {
    opnterm_state::clock_text(SystemTime::now())
}
