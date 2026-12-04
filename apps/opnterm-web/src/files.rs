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
use opnterm_web_core::core::files::{
    Direction, FileEntry, FileKind, History, SortBy, TransferRow, TransferState, breadcrumbs,
    delete_question, items_text, mode_text, remote_join, remote_parent, remote_resolve,
    shown_entries, size_text, transfers_summary,
};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::filetree::{FolderTree, check_name, replace_question, replaced};
use opnterm_web_core::server;
use opnterm_web_core::session::{self, Net, SftpConn};
use opnterm_web_core::sync::server_run::fallback_note;
use opnterm_web_core::transfer::{self, Saver};
use wasm_bindgen::JsCast;

use crate::app::Ctx;
use crate::terminal::{Place, Tab, TabState, Terms, page_ask};

thread_local! {
    /// The SFTP connection of each Files tab that has one.
    static CONNS: RefCell<HashMap<u32, Rc<SftpConn>>> = RefCell::new(HashMap::new());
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

/// Opens the files of `host` in a new tab, where `place` says.
pub fn open_files(ctx: Ctx, terms: Terms, workspace: WorkspaceId, host: HostId, place: Place) {
    if !ctx.server.get_untracked().browser_terminals() {
        ctx.error.set(Some(crate::text::TERMINALS_OFF.into()));
        return;
    }
    let name = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten();
    let Some(name) = name else {
        ctx.error
            .set(Some("The vault is busy. Try again in a moment.".into()));
        return;
    };
    ctx.error.set(None);
    terms.add_tab(
        Tab {
            id: 0,
            title: name,
            workspace,
            host,
            state: TabState::Connecting,
            tmux: None,
            files: true,
            server: None,
        },
        place,
        |_| {},
    );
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
        leptos::task::spawn_local(async move {
            let opened = if p.server_sessions.is_on() {
                match server::open_sftp(&net, &p, ask.clone()).await {
                    Ok(Ok(c)) => {
                        self.note
                            .set(Some("Runs on the server (server sessions).".into()));
                        Ok(c)
                    }
                    Ok(Err(why)) => {
                        self.note.set(Some(fallback_note(&why)));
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
            let cwd = self.cwd.get_untracked();
            let start = if cwd.is_empty() { home } else { cwd };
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
            None => {}
        }
    }

    fn delete(self, e: FileEntry) {
        let folder = e.kind == FileKind::Folder && e.link_target.is_none();
        let (title, body) = delete_question(std::slice::from_ref(&e.name), usize::from(folder));
        let path = remote_join(&self.cwd.get_untracked(), &e.name);
        ask_then(Ask::new(&title, &body, "Delete", true), move || {
            if !self.alive() {
                return;
            }
            self.tree.update(|t| t.forget(&path));
            self.op(move |c| async move { c.remote.remove(&path, folder).await.map_err(|e| e.0) });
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
                    (Job::Down { saver, .. }, _) if cancel.get() => {
                        saver.abort().await;
                        (Err("Cancelled".to_string()), None)
                    }
                    (_, _) if cancel.get() => (Err("Cancelled".to_string()), None),
                    (Job::Down { saver, .. }, None) => {
                        saver.abort().await;
                        (Err("Disconnected.".to_string()), None)
                    }
                    (Job::Up { .. }, None) => (Err("Disconnected.".to_string()), None),
                    (Job::Down { path, saver }, Some(c)) => (
                        transfer::download(&c.remote, &path, saver, &progress, &cancel).await,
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

/// A Files tab: shown when it is the active tab.
#[component]
pub fn FilesView(id: u32, workspace: WorkspaceId, host: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let fx = Fx::new(ctx, terms, id, workspace, host);
    fx.connect();
    let picker: NodeRef<leptos::html::Input> = NodeRef::new();

    let closed = move || match fx.phase.get() {
        Phase::Closed(why) => Some(why),
        _ => None,
    };
    let ready = move || fx.phase.get() == Phase::Ready;
    let shown = move || {
        let (by, asc) = fx.sort.get();
        fx.entries
            .with(|e| shown_entries(e, fx.hidden.get(), "", by, asc))
    };
    let sort_head = move |by: SortBy| {
        let label = move || {
            let (cur, asc) = fx.sort.get();
            match (cur == by, asc) {
                (false, _) => by.label().to_string(),
                (true, true) => format!("{} \u{25b4}", by.label()),
                (true, false) => format!("{} \u{25be}", by.label()),
            }
        };
        view! {
            <button
                class="th"
                on:click=move |_| fx.sort.update(|(cur, asc)| {
                    if *cur == by {
                        *asc = !*asc;
                    } else {
                        *cur = by;
                        *asc = true;
                    }
                })
            >
                {label}
            </button>
        }
    };
    let row = move |e: FileEntry| {
        let name = e.name.clone();
        let is_folder = e.kind == FileKind::Folder;
        let open = {
            let name = name.clone();
            move |_| fx.go(remote_join(&fx.cwd.get_untracked(), &name), true)
        };
        let rename = {
            let name = name.clone();
            move |_| {
                fx.name_text.set(name.clone());
                fx.naming.set(Some(Naming::Rename(name.clone())));
            }
        };
        let (dl, del) = (e.clone(), e.clone());
        let label = match &e.link_target {
            Some(t) => format!("{name} \u{2192} {t}"),
            None => name.clone(),
        };
        view! {
            <tr>
                <td class="fname">
                    {if is_folder {
                        view! {
                            <button class="link" on:click=open>
                                <span class="ficon folder" aria-hidden="true"></span>
                                {label}
                            </button>
                        }
                        .into_any()
                    } else {
                        view! {
                            <span>
                                <span class="ficon file" aria-hidden="true"></span>
                                {label}
                            </span>
                        }
                        .into_any()
                    }}
                </td>
                <td class="num">{size_text(&e)}</td>
                <td class="small">{modified_text(e.modified)}</td>
                <td class="mono small">{mode_text(&e)}</td>
                <td class="fact">
                    {(e.kind == FileKind::File).then(|| view! {
                        <button class="secondary" on:click=move |_| fx.download(dl.clone())>
                            "Download"
                        </button>
                    })}
                    <button class="secondary" on:click=rename>"Rename"</button>
                    <button class="danger" on:click=move |_| fx.delete(del.clone())>"Delete"</button>
                </td>
            </tr>
        }
    };

    view! {
        <div class="files-wrap">
            <Show when=move || closed().is_some()>
                <div class="term-bar" role="status">
                    <span class="muted small">{move || closed()}</span>
                    <button on:click=move |_| fx.connect()>"Reconnect"</button>
                    <button class="secondary" on:click=move |_| terms.close(id)>"Close"</button>
                </div>
            </Show>
            <Show when=move || fx.phase.get() == Phase::Connecting>
                <p class="muted" role="status">"Connecting\u{2026}"</p>
            </Show>
            <Show when=ready>
                <div class="files-bar">
                    <button
                        class="secondary"
                        title="Back"
                        aria-label="Back"
                        disabled=move || !fx.history.with(|h| h.can_back())
                        on:click=move |_| {
                            let cur = fx.cwd.get_untracked();
                            if let Some(to) = fx.history.try_update(|h| h.back(&cur)).flatten() {
                                fx.go(to, false);
                            }
                        }
                    >
                        "\u{2190}"
                    </button>
                    <button
                        class="secondary"
                        title="Forward"
                        aria-label="Forward"
                        disabled=move || !fx.history.with(|h| h.can_forward())
                        on:click=move |_| {
                            let cur = fx.cwd.get_untracked();
                            if let Some(to) = fx.history.try_update(|h| h.forward(&cur)).flatten() {
                                fx.go(to, false);
                            }
                        }
                    >
                        "\u{2192}"
                    </button>
                    <button
                        class="secondary"
                        title="Up"
                        aria-label="Up"
                        disabled=move || fx.cwd.get() == "/"
                        on:click=move |_| fx.go(remote_parent(&fx.cwd.get_untracked()), true)
                    >
                        "\u{2191}"
                    </button>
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
                            prop:value=move || fx.path_text.get()
                            on:input=move |ev| fx.path_text.set(event_target_value(&ev))
                        />
                    </form>
                    <button class="secondary" on:click=move |_| fx.refresh()>"Refresh"</button>
                    <button
                        class="secondary"
                        on:click=move |_| {
                            fx.name_text.set(String::new());
                            fx.naming.set(Some(Naming::NewFolder));
                        }
                    >
                        "New folder"
                    </button>
                    <button on:click=move |_| {
                        if let Some(i) = picker.get() {
                            i.click();
                        }
                    }>"Upload"</button>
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
                    <label class="check small">
                        <input
                            type="checkbox"
                            prop:checked=move || fx.hidden.get()
                            on:change=move |ev| fx.hidden.set(event_target_checked(&ev))
                        />
                        "Hidden files"
                    </label>
                </div>
                <nav class="crumbs small" aria-label="Folder path">
                    {move || {
                        breadcrumbs(&fx.cwd.get())
                            .into_iter()
                            .map(|(name, path)| view! {
                                <button class="link" on:click=move |_| fx.go(path.clone(), true)>
                                    {name}
                                </button>
                            })
                            .collect_view()
                    }}
                </nav>
                <div class="files-main">
                    <nav class="tree card" aria-label="Folders">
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
                                            {r.name.clone()}
                                        </button>
                                    </div>
                                }
                            }
                        />
                    </nav>
                    <div
                        class="listing card"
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
                                    "Folders cannot be uploaded from the browser; drop the files \
                                     in them, or use the OpnTerm app."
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
                                        _ => "New folder name".into(),
                                    }}
                                    <input
                                        autofocus
                                        prop:value=move || fx.name_text.get()
                                        on:input=move |ev| fx.name_text.set(event_target_value(&ev))
                                    />
                                </label>
                                <div class="actions">
                                    <button type="submit">
                                        {move || match fx.naming.get() {
                                            Some(Naming::Rename(_)) => "Rename",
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
                        <Show when=move || fx.error.get().is_some()>
                            <p class="err" role="alert">{move || fx.error.get()}</p>
                        </Show>
                        <Show when=move || fx.note.get().is_some()>
                            <p class="muted small">{move || fx.note.get()}</p>
                        </Show>
                        <table class="ftable">
                            <thead>
                                <tr>
                                    <th>{sort_head(SortBy::Name)}</th>
                                    <th class="num">{sort_head(SortBy::Size)}</th>
                                    <th>{sort_head(SortBy::Modified)}</th>
                                    <th>"Permissions"</th>
                                    <th></th>
                                </tr>
                            </thead>
                            <tbody>{move || shown().into_iter().map(row).collect_view()}</tbody>
                        </table>
                        <p class="muted small empty">
                            {move || {
                                if fx.loading.get() {
                                    "Loading\u{2026}".to_string()
                                } else {
                                    let (n, total) = (shown().len(), fx.entries.with(|e| e.len()));
                                    if total == 0 {
                                        "This folder is empty. Drop files here to upload them.".into()
                                    } else {
                                        format!(
                                            "{} \u{b7} Drop files here to upload them.",
                                            items_text(n, total, false),
                                        )
                                    }
                                }
                            }}
                        </p>
                    </div>
                </div>
            </Show>
            <Show when=move || !fx.transfers.with(|t| t.is_empty())>
                <section class="transfers card" aria-label="Transfers">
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
        </div>
    }
}
