// SPDX-License-Identifier: GPL-3.0-or-later
//! The Files tab: this Mac on the left, the server (SFTP) on the right, a
//! toolbar, and the transfer list. The app installs the server side as a
//! [`RemoteFs`] once it has signed in; listings, texts and paths live in
//! `opnterm-state` (`files`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use gpui::{
    App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px, relative,
    uniform_list,
};
use opnterm_core::files::{FileEntry, FileKind};
use opnterm_state::{
    Direction, TransferRow, TransferState, delete_question, local_display, local_resolve,
    mode_text, modified_text, read_local_dir, remote_join, remote_parent, remote_resolve,
    size_text, transfers_summary, visible_entries,
};

use crate::dialogs::{ConfirmDialog, NameDialog};
use crate::modal::ModalLayer;
use crate::settings::AppSettings;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, checkbox, disabled, tooltip};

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

/// The server side of a Files tab, run by the app on its async runtime.
pub trait RemoteFs {
    /// The folder SFTP starts in (normally home).
    fn home(&self, cx: &mut App, done: FsDone<String>);
    /// The absolute path of `path` and its entries.
    fn list(&self, path: String, cx: &mut App, done: FsDone<(String, Vec<FileEntry>)>);
    fn mkdir(&self, path: String, cx: &mut App, done: FsDone<()>);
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
    /// Ends the session (the tab closed).
    fn close(&self, cx: &mut App);
}

/// What the Files tab asks of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilesEvent {
    /// Reconnect (the connection failed or dropped).
    Reconnect,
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
    selected: Option<String>,
    error: Option<String>,
    note: Option<String>,
}

impl<P> Pane<P> {
    fn selected_entry(&self) -> Option<&FileEntry> {
        let name = self.selected.as_ref()?;
        self.entries.iter().find(|e| &e.name == name)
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
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let start = home
            .as_ref()
            .map(|h| h.join("Downloads"))
            .filter(|d| d.is_dir())
            .or_else(|| home.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        let local_field = cx.new(|cx| TextField::new("", cx).mono());
        let server_field = cx.new(|cx| TextField::new("", cx).mono());
        let subs = vec![
            cx.subscribe(&local_field, |this: &mut Self, f, ev, cx| {
                if *ev == TextFieldEvent::Submit {
                    let typed = f.read(cx).text().to_string();
                    let to = local_resolve(&typed, &this.local.path, this.home.as_deref());
                    this.open_local(to, cx);
                }
            }),
            cx.subscribe(&server_field, |this: &mut Self, f, ev, cx| {
                if *ev == TextFieldEvent::Submit {
                    let typed = f.read(cx).text().to_string();
                    let to = remote_resolve(&typed, &this.server.path, &this.server_home);
                    this.open_remote(to, cx);
                }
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
                error: None,
                note: None,
            },
            server: Pane {
                path: String::new(),
                entries: Vec::new(),
                selected: None,
                error: None,
                note: None,
            },
            server_home: String::new(),
            start_at,
            active: Side::Remote,
            show_hidden: false,
            show_mac: AppSettings::get(cx).files_show_mac,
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
        if let Some(r) = self.remote.take() {
            r.close(cx);
        }
    }

    fn open_local(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match read_local_dir(&path) {
            Ok(entries) => {
                self.local.entries = entries;
                self.local.path = path;
                self.local.error = None;
                self.local.selected = None;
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
                            v.server.path = canonical;
                            v.server.entries = entries;
                            v.server.error = None;
                            v.server.selected = None;
                            if !first {
                                v.server.note = None;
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
            Side::Local => self.local.selected = name,
            Side::Remote => self.server.selected = name,
        }
        cx.notify();
    }

    fn activate(&mut self, side: Side, entry: &FileEntry, cx: &mut Context<Self>) {
        if !entry.is_folder() {
            return;
        }
        match side {
            Side::Local => {
                let to = self.local.path.join(&entry.name);
                self.open_local(to, cx);
            }
            Side::Remote => {
                let to = remote_join(&self.server.path, &entry.name);
                self.open_remote(to, cx);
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
                self.open_remote(p, cx);
            }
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
            self.pick_and_upload(cx);
            return;
        }
        let Some(e) = self.local.selected_entry().cloned() else {
            return;
        };
        let job = TransferJob {
            direction: Direction::Upload,
            local: self.local.path.join(&e.name),
            remote: remote_join(&self.server.path, &e.name),
            folder: e.is_folder(),
        };
        let exists = self.server.entries.iter().any(|x| x.name == e.name);
        self.start_or_confirm(job, e.name, exists, cx);
    }

    /// Upload without the Mac side shown: choose files or folders in the
    /// open panel and copy them into the server folder.
    fn pick_and_upload(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Upload".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        for p in paths {
                            let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned())
                            else {
                                continue;
                            };
                            let job = TransferJob {
                                direction: Direction::Upload,
                                remote: remote_join(&v.server.path, &name),
                                folder: p.is_dir(),
                                local: p,
                            };
                            let exists = v.server.entries.iter().any(|x| x.name == name);
                            v.start_or_confirm(job, name, exists, cx);
                        }
                    }
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(e)) => {
                        v.server.note = Some(format!(
                            "No file picker is available ({e}). Turn on \u{201c}Show this Mac\u{201d} to upload."
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.server.selected_entry().cloned() else {
            return;
        };
        let job = TransferJob {
            direction: Direction::Download,
            local: self.local.path.join(&e.name),
            remote: remote_join(&self.server.path, &e.name),
            folder: e.is_folder(),
        };
        let exists = self.local.entries.iter().any(|x| x.name == e.name);
        self.start_or_confirm(job, e.name, exists, cx);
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
            Direction::Download => "on this Mac".to_string(),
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
                                    "Downloads go to {} (turn on \u{201c}Show this Mac\u{201d} to choose).",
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
                self.local.selected = Some(name);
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
                self.local.selected = Some(new);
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
        let Some(e) = self.server.selected_entry().cloned() else {
            return;
        };
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let (title, body) =
            delete_question(std::slice::from_ref(&e.name), usize::from(e.is_folder()));
        let path = remote_join(&self.server.path, &e.name);
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                "Delete",
                move |cx| {
                    let this = this.clone();
                    remote.remove(
                        path.clone(),
                        e.is_folder(),
                        cx,
                        Box::new(move |r, cx| {
                            let _ = this.update(cx, |v, cx| v.after_remote_change(r, cx));
                        }),
                    );
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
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
                "This Mac".to_string(),
                self.local_field.clone(),
                self.local.error.clone(),
                self.local.note.clone(),
                visible_entries(&self.local.entries, self.show_hidden),
                self.local.selected.clone(),
                true,
            ),
            Side::Remote => (
                self.host_name.clone(),
                self.server_field.clone(),
                self.server.error.clone(),
                self.server.note.clone(),
                visible_entries(&self.server.entries, self.show_hidden),
                self.server.selected.clone(),
                self.conn == Conn::Ready && !self.server.path.is_empty(),
            ),
        };
        let active = self.active == side;
        let id_base = match side {
            Side::Local => "local",
            Side::Remote => "remote",
        };
        let header = div()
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
                    .when(side == Side::Remote, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().size(px(7.0)).rounded_full().bg(match &self.conn {
                                    Conn::Ready => theme.success,
                                    Conn::Connecting => theme.warning,
                                    Conn::Failed(_) => theme.danger,
                                }))
                                .child(SharedString::from(title.clone())),
                        )
                    })
                    .when(side == Side::Local, |d| {
                        d.child(SharedString::from(title.clone()))
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id_base}-up")))
                    .flex_shrink_0()
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .text_color(theme.text_muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.bg_input).text_color(theme.text))
                    .child("\u{2191}")
                    .tooltip(tooltip("Up one folder"))
                    .on_click(cx.listener(move |this, _, _, cx| this.go_up(side, cx))),
            )
            .child(div().flex_1().min_w_0().child(path_field));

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
        let col_head = |label: &'static str, w: Option<f32>| {
            let d = div().overflow_hidden().whitespace_nowrap().child(label);
            match w {
                Some(w) => d.w(px(w)).flex_shrink_0(),
                None => d.flex_1().min_w_0(),
            }
        };
        body = body.child(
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
                .child(col_head("Name", None))
                .child(col_head("Size", Some(72.0)))
                .child(col_head("Modified", Some(110.0)))
                .when(remote_cols, |d| {
                    d.child(col_head("Permissions", Some(92.0)))
                }),
        );

        // Row 0 is "..", then the entries.
        let count = entries.len() + 1;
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
                        let is_sel = entry
                            .as_ref()
                            .is_some_and(|e| Some(&e.name) == selected.as_ref());
                        this.render_row(side, i, entry, is_sel && active, is_sel, now, &theme_c, cx)
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0();
        body = body.child(list);

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(body)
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
        row.child(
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
            this.focus.focus(window);
            this.select(side, Some(clicked.name.clone()), cx);
            if ev.click_count() >= 2 {
                this.activate(side, &clicked, cx);
            }
        }))
        .into_any_element()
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
        let active_sel = match self.active {
            Side::Local => local_sel,
            Side::Remote => server_sel,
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
        let buttons: Vec<(gpui::Stateful<gpui::Div>, bool, ToolAction)> = vec![
            {
                let (b, e) = tool(
                    "files-upload",
                    if self.show_mac {
                        "Upload \u{2192}"
                    } else {
                        "Upload\u{2026}"
                    },
                    ready && (local_sel || !self.show_mac),
                    ButtonKind::Secondary,
                );
                (
                    b.tooltip(tooltip(if self.show_mac {
                        "Copy the selected item on this Mac to the server folder"
                    } else {
                        "Choose files or folders on this Mac to copy to the server folder"
                    })),
                    e,
                    FilesView::upload,
                )
            },
            {
                let (b, e) = tool(
                    "files-download",
                    if self.show_mac {
                        "\u{2190} Download"
                    } else {
                        "Download"
                    },
                    ready && server_sel,
                    ButtonKind::Secondary,
                );
                (
                    b.tooltip(tooltip(if self.show_mac {
                        "Copy the selected server item to the folder on this Mac"
                    } else {
                        "Copy the selected server item to Downloads on this Mac"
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
                    "files-rename",
                    "Rename",
                    active_sel && (self.active == Side::Local || ready),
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
                        "Delete the selected server item (files on this Mac: use Finder)",
                    )),
                    e,
                    FilesView::delete,
                )
            },
            {
                let (b, e) = tool("files-refresh", "Refresh", true, ButtonKind::Ghost);
                (b, e, FilesView::refresh)
            },
        ];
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
                checkbox(
                    "files-show-mac",
                    self.show_mac,
                    true,
                    "Show this Mac",
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_show_mac(cx))),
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
            .when(!self.transfers.is_empty(), |d| {
                d.child(self.render_transfers(&theme, cx))
            })
    }
}

/// `text` with its first letter in upper case.
fn upper_first(text: &str) -> String {
    let mut c = text.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}
