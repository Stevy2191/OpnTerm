// SPDX-License-Identifier: GPL-3.0-or-later
//! The sidebar (mockup `Main.dc.html`): host search, workspace sections,
//! folders with a Custom / A–Z toggle, drag and drop, a context menu, and
//! the "New host" footer. Row building and drop planning live in
//! `opnterm-state` (`build_rows`, `plan_move`).

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, CursorStyle, DragMoveEvent, Entity,
    EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred, div, prelude::*,
    px,
};
use opnterm_core::ids::{AccountId, FolderId, HostId, WorkspaceId};
use opnterm_core::model::{Folder, Protocol};
use opnterm_core::order::NodeRef;
use opnterm_core::words::THIS_COMPUTER_TITLE;
use opnterm_state::{
    AppData, DropError, DropPlace, DropTarget, ForwardMark, Record, Row, SidebarScope, TabKind,
    TabStatus, Workbench, build_rows, drop_place, export_file_name, export_selection,
    hidden_matches, new_folder, plan_move, scope_choices, shown_workspace, sidebar_views,
    sort_label, subtree, target_workspace, toggled_sort, workspace_groups,
};

use crate::credentials::CredentialsView;
use crate::dialogs::{ConfirmDialog, NameDialog};
use crate::folder_panel::FolderPanel;
use crate::host_editor::HostEditor;
use crate::modal::ModalLayer;
use crate::settings::AppSettings;
use crate::ssh_config_dialog::SshConfigDialog;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::transfer::{ExportDialog, ImportDialog};
use crate::widgets::{ButtonKind, button, tooltip};

/// What the window must do for the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarEvent {
    /// Open a tab connected to the host.
    OpenHost(WorkspaceId, HostId),
    /// Open the host's Files tab (SFTP).
    OpenFiles(WorkspaceId, HostId),
    /// Open the host's tmux session browser.
    OpenTmux(WorkspaceId, HostId),
    /// The Services tool (#107).
    OpenServices(WorkspaceId, HostId),
    /// The Docker tool (#106).
    OpenDocker(WorkspaceId, HostId),
    /// Open the host's Metrics page.
    OpenMetrics(WorkspaceId, HostId),
    /// Open a local terminal tab.
    OpenLocal,
    /// The user clicked a locked workspace.
    Unlock(WorkspaceId),
    /// Run the host's port forwards as a tunnel (no terminal tab).
    StartTunnels(WorkspaceId, HostId),
    /// Stop the host's tunnel.
    StopTunnels(HostId),
    /// Add a workspace (local or a server account).
    AddWorkspace,
    /// A workspace is gone (deleted here or on another device): close the
    /// tabs of its hosts. `elsewhere`: say so.
    WorkspaceRemoved {
        name: String,
        hosts: Vec<HostId>,
        elsewhere: bool,
    },
    /// Sign in again to a signed-out server workspace.
    SignInAgain(WorkspaceId),
    /// Show the Discovery tab; Add as host puts new hosts in this
    /// workspace and folder first.
    OpenDiscovery(Option<(WorkspaceId, Option<FolderId>)>),
    /// Quick connect: the search reads as an address (`user@host:port`);
    /// open a terminal on it in this workspace without saving a host.
    QuickConnect(WorkspaceId, opnterm_core::quick::QuickTarget),
}

/// What the sidebar shows about a host's tunnel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TunnelMark {
    pub mark: ForwardMark,
    /// Running or retrying: the menu offers Stop.
    pub active: bool,
}

/// The value carried while dragging a row.
#[derive(Clone, Debug)]
pub struct DraggedRow {
    workspace: WorkspaceId,
    node: NodeRef,
    label: SharedString,
}

/// A host row is two lines: the name and, below it, where it points.
const HOST_ROW_H: f32 = 42.0;

struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        div()
            .flex()
            .items_center()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(self.0.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuTarget {
    Workspace(WorkspaceId),
    Node(WorkspaceId, NodeRef),
}

struct ContextMenu {
    position: Point<Pixels>,
    target: MenuTarget,
}

pub struct SidebarView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workbench: Entity<Workbench>,
    search: Entity<TextField>,
    focus: FocusHandle,
    expanded: HashSet<FolderId>,
    known_folders: HashSet<FolderId>,
    selected: Option<(WorkspaceId, NodeRef)>,
    menu: Option<ContextMenu>,
    /// The account switcher is open.
    scope_menu: bool,
    drop_hover: Option<(WorkspaceId, DropTarget)>,
    notice: Option<String>,
    /// Hosts with a tunnel, set by the window.
    tunnels: HashMap<HostId, TunnelMark>,
    /// SSH hosts whose metrics are collected (they get the metrics
    /// button), with the data revision they were worked out at.
    metrics_hosts: (Option<u64>, HashSet<HostId>),
    /// The host row under the mouse (its buttons show).
    hovered_host: Option<(WorkspaceId, HostId)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for SidebarView {}

impl Focusable for SidebarView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Left padding of a row at `depth` (mockup: 8 px, then 18 px per level).
fn indent(depth: u8) -> Pixels {
    px(8.0 + 18.0 * f32::from(depth))
}

fn protocol_label(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "SSH",
        Protocol::Telnet => "Telnet",
        Protocol::Serial => "Serial",
        Protocol::Rdp => "RDP",
        Protocol::Vnc => "VNC",
    }
}

fn drop_error_text(e: DropError) -> &'static str {
    match e {
        DropError::IntoOwnDescendant => "A folder cannot go inside itself.",
        DropError::AlphabeticalFolder => {
            "This folder sorts A\u{2013}Z. Switch it to Custom to reorder."
        }
    }
}

impl SidebarView {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workbench: Entity<Workbench>,
        cx: &mut Context<Self>,
    ) -> Self {
        // The search hosts key opens the palette now, so no key here.
        let placeholder = Theme::get(cx)
            .strings
            .get("search_hosts", false)
            .to_string();
        let search = cx.new(|cx| TextField::new("", cx).placeholder(placeholder));
        let subs = vec![
            cx.subscribe(&search, |this: &mut Self, field, ev, cx| match ev {
                TextFieldEvent::Changed => {
                    this.drop_hover = None;
                    cx.notify();
                }
                TextFieldEvent::Submit => this.open_first_match(cx),
                TextFieldEvent::Cancel => field.update(cx, |f, cx| f.set_text("", cx)),
            }),
            cx.observe(&data, |this: &mut Self, _, cx| {
                this.learn_folders(cx);
                cx.notify();
            }),
            cx.observe(&workbench, |_, _, cx| cx.notify()),
        ];
        let mut this = SidebarView {
            data,
            modals,
            workbench,
            search,
            focus: cx.focus_handle(),
            expanded: HashSet::new(),
            known_folders: HashSet::new(),
            selected: None,
            menu: None,
            scope_menu: false,
            drop_hover: None,
            notice: None,
            tunnels: HashMap::new(),
            metrics_hosts: (None, HashSet::new()),
            hovered_host: None,
            _subs: subs,
        };
        this.learn_folders(cx);
        this
    }

    /// New folders start expanded.
    fn learn_folders(&mut self, cx: &App) {
        let data = self.data.read(cx);
        for w in data.workspaces() {
            if let Some(s) = data.snapshot(w.id) {
                for f in &s.folders {
                    if self.known_folders.insert(f.id) {
                        self.expanded.insert(f.id);
                    }
                }
            }
        }
    }

    /// Focuses the search field (⌘K).
    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |f, cx| f.focus(window, cx));
    }

    fn filter(&self, cx: &App) -> String {
        self.search.read(cx).text().to_string()
    }

    /// What the sidebar shows (the account switcher's choice). An account
    /// no longer on this computer falls back to "All".
    fn scope(&self, cx: &App) -> SidebarScope {
        match AppSettings::get(cx).sidebar_scope {
            SidebarScope::Account(a) if self.data.read(cx).account(a).is_none() => {
                SidebarScope::All
            }
            s => s,
        }
    }

    /// Settings > General > "Show one workspace at a time" (#101).
    fn one_workspace(&self, cx: &App) -> bool {
        AppSettings::get(cx).one_workspace
    }

    /// The workspace the picker shows (with one workspace at a time on):
    /// the saved one while it is here, else the first.
    fn shown(&self, cx: &App) -> Option<WorkspaceId> {
        if !self.one_workspace(cx) {
            return None;
        }
        shown_workspace(
            &self.data.read(cx).views(),
            AppSettings::get(cx).sidebar_workspace,
        )
    }

    /// Picks the workspace the sidebar shows (remembered across restarts).
    fn set_shown(&mut self, w: WorkspaceId, cx: &mut Context<Self>) {
        self.scope_menu = false;
        if self.selected.is_some_and(|(sw, _)| sw != w) {
            self.selected = None;
        }
        AppSettings::update(cx, |s| s.sidebar_workspace = Some(w));
        cx.notify();
    }

    /// Opens host `h` of `w`; with one workspace at a time, a host found by
    /// searching another workspace switches the picker to it.
    fn open_host(&mut self, w: WorkspaceId, h: HostId, cx: &mut Context<Self>) {
        if self.one_workspace(cx) && self.shown(cx) != Some(w) {
            AppSettings::update(cx, |s| s.sidebar_workspace = Some(w));
        }
        cx.emit(SidebarEvent::OpenHost(w, h));
    }

    /// Opens or closes the account switcher, or the workspace picker with
    /// one workspace at a time (⌘⇧A).
    pub fn toggle_scope_menu(&mut self, cx: &mut Context<Self>) {
        self.scope_menu = !self.scope_menu;
        self.menu = None;
        cx.notify();
    }

    /// Shows everything, one account, or the Local workspaces. Signs
    /// nothing out and needs no network.
    fn set_scope(&mut self, scope: SidebarScope, cx: &mut Context<Self>) {
        self.scope_menu = false;
        self.selected = None;
        AppSettings::update(cx, |s| s.sidebar_scope = scope);
        cx.notify();
    }

    fn account_labels(&self, cx: &App) -> Vec<opnterm_state::AccountLabel> {
        self.data
            .read(cx)
            .accounts()
            .iter()
            .map(|a| opnterm_state::AccountLabel {
                id: a.id,
                email: a.email.clone(),
                host: opnterm_state::server_host(&a.url),
            })
            .collect()
    }

    fn rows(&self, cx: &App) -> Vec<(WorkspaceId, Row)> {
        let filter = self.filter(cx);
        let views = sidebar_views(
            self.data.read(cx).views(),
            self.one_workspace(cx),
            self.shown(cx),
            self.scope(cx),
            &filter,
        );
        let rows = build_rows(&views, &filter, &self.expanded);
        let mut ws = None;
        rows.into_iter()
            .filter_map(|r| {
                match &r {
                    Row::WorkspaceHeader { id, .. } => ws = Some(*id),
                    Row::AccountHeader { first, .. } => ws = Some(*first),
                    _ => {}
                }
                ws.map(|w| (w, r))
            })
            .collect()
    }

    fn open_first_match(&mut self, cx: &mut Context<Self>) {
        let hit = self.rows(cx).into_iter().find_map(|(w, r)| match r {
            Row::Host { id, .. } => Some((w, id)),
            _ => None,
        });
        if let Some((w, id)) = hit {
            self.selected = Some((w, NodeRef::Host(id)));
            self.open_host(w, id, cx);
            return;
        }
        // No host matches an address: quick connect to it.
        self.quick_connect(cx);
    }

    /// Quick connect to the search's address, in the current workspace.
    fn quick_connect(&mut self, cx: &mut Context<Self>) {
        let Some(t) = opnterm_core::quick::parse(&self.filter(cx)) else {
            return;
        };
        let Some(w) = self.current_workspace(cx) else {
            return;
        };
        self.search.update(cx, |f, cx| f.set_text("", cx));
        cx.emit(SidebarEvent::QuickConnect(w, t));
    }

    // ----- keyboard -----

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<(WorkspaceId, NodeRef)> = self
            .rows(cx)
            .into_iter()
            .filter_map(|(w, r)| match r {
                Row::Folder { id, .. } => Some((w, NodeRef::Folder(id))),
                Row::Host { id, .. } => Some((w, NodeRef::Host(id))),
                _ => None,
            })
            .collect();
        if rows.is_empty() || e.keystroke.modifiers.modified() {
            return;
        }
        let cur = self
            .selected
            .and_then(|s| rows.iter().position(|r| *r == s));
        match e.keystroke.key.as_str() {
            "down" => {
                let next = cur.map_or(0, |i| (i + 1).min(rows.len() - 1));
                self.selected = Some(rows[next]);
            }
            "up" => {
                let next = cur.map_or(0, |i| i.saturating_sub(1));
                self.selected = Some(rows[next]);
            }
            "enter" => match self.selected {
                Some((w, NodeRef::Host(h))) => self.open_host(w, h, cx),
                Some((_, NodeRef::Folder(f))) => self.toggle_expanded(f),
                None => {}
            },
            "left" => {
                if let Some((_, NodeRef::Folder(f))) = self.selected {
                    self.expanded.remove(&f);
                }
            }
            "right" => {
                if let Some((_, NodeRef::Folder(f))) = self.selected {
                    self.expanded.insert(f);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn toggle_expanded(&mut self, f: FolderId) {
        if !self.expanded.remove(&f) {
            self.expanded.insert(f);
        }
    }

    // ----- edits -----

    /// The hosts' tunnels, for their marks and menus.
    pub fn set_tunnels(&mut self, tunnels: HashMap<HostId, TunnelMark>, cx: &mut Context<Self>) {
        if self.tunnels != tunnels {
            self.tunnels = tunnels;
            cx.notify();
        }
    }

    /// A message under the host list (in the warning color).
    pub fn set_notice(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        self.notice = notice;
        cx.notify();
    }

    fn report(&mut self, r: Result<(), String>, cx: &mut Context<Self>) {
        self.notice = r.err();
        cx.notify();
    }

    fn toggle_sort(&mut self, w: WorkspaceId, f: FolderId, cx: &mut Context<Self>) {
        let folder: Option<Folder> = self
            .data
            .read(cx)
            .snapshot(w)
            .and_then(|s| s.folders.iter().find(|x| x.id == f))
            .map(toggled_sort);
        if let Some(folder) = folder {
            let r = self
                .data
                .update(cx, |d, cx| {
                    let r = d.save_folder(&folder);
                    cx.notify();
                    r
                })
                .map_err(|e| e.to_string());
            self.report(r, cx);
        }
    }

    fn drop_row(&mut self, item: &DraggedRow, cx: &mut Context<Self>) {
        let hover = self.drop_hover.take();
        let Some((w, target)) = hover else { return };
        if w != item.workspace || !self.filter(cx).trim().is_empty() {
            return;
        }
        let planned = match self.data.read(cx).snapshot(w) {
            Some(s) => plan_move(s, item.node, target),
            None => return,
        };
        let r = match planned {
            Ok(None) => Ok(()),
            Ok(Some(record)) => self
                .data
                .update(cx, |d, cx| {
                    let r = match &record {
                        Record::Folder(f) => d.save_folder(f),
                        Record::Host(h) => d.save_host(h),
                    };
                    cx.notify();
                    r
                })
                .map_err(|e| e.to_string()),
            Err(e) => Err(drop_error_text(e).to_string()),
        };
        if let (Ok(()), DropTarget::Node(NodeRef::Folder(f), DropPlace::Into)) = (&r, target) {
            self.expanded.insert(f);
        }
        self.report(r, cx);
    }

    fn drag_move(
        &mut self,
        w: WorkspaceId,
        target: Option<NodeRef>,
        e: &DragMoveEvent<DraggedRow>,
        cx: &mut Context<Self>,
    ) {
        if !e.bounds.contains(&e.event.position) {
            return;
        }
        let item = e.drag(cx);
        if item.workspace != w {
            if self.drop_hover.is_some() {
                self.drop_hover = None;
                cx.notify();
            }
            return;
        }
        let new = match target {
            None => DropTarget::Root,
            Some(node) => {
                let h = f32::from(e.bounds.size.height).max(1.0);
                let frac = f32::from(e.event.position.y - e.bounds.origin.y) / h;
                DropTarget::Node(node, drop_place(frac, matches!(node, NodeRef::Folder(_))))
            }
        };
        if self.drop_hover != Some((w, new)) {
            self.drop_hover = Some((w, new));
            cx.notify();
        }
    }

    // ----- dialogs -----

    fn new_folder(&mut self, w: WorkspaceId, parent: Option<FolderId>, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let title = Theme::get(cx).strings.get("new_folder", false).to_string();
        let view = cx.new(|cx| {
            NameDialog::new(
                title,
                "Create",
                "",
                move |name, cx| {
                    data.update(cx, |d, cx| {
                        let Some(snap) = d.snapshot(w) else {
                            return Err("The workspace is locked.".to_string());
                        };
                        let folder = new_folder(snap, w, parent, &name)?;
                        let r = d.save_folder(&folder).map_err(|e| e.to_string());
                        cx.notify();
                        r
                    })
                },
                cx,
            )
        });
        if let Some(p) = parent {
            self.expanded.insert(p);
        }
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn rename(&mut self, w: WorkspaceId, node: NodeRef, cx: &mut Context<Self>) {
        let Some(name) = self.node_name(w, node, cx) else {
            return;
        };
        let data = self.data.clone();
        let title = Theme::get(cx).strings.get("rename", false).to_string();
        let view = cx.new(|cx| {
            NameDialog::new(
                title.clone(),
                title,
                &name,
                move |name, cx| {
                    data.update(cx, |d, cx| {
                        let Some(snap) = d.snapshot(w) else {
                            return Err("The workspace is locked.".to_string());
                        };
                        let r = match node {
                            NodeRef::Folder(id) => match snap.folders.iter().find(|f| f.id == id) {
                                Some(f) => {
                                    let mut f = f.clone();
                                    f.name = name;
                                    d.save_folder(&f)
                                }
                                None => Ok(()),
                            },
                            NodeRef::Host(id) => match snap.hosts.iter().find(|h| h.id == id) {
                                Some(h) => {
                                    let mut h = h.clone();
                                    h.name = name;
                                    d.save_host(&h)
                                }
                                None => Ok(()),
                            },
                        };
                        cx.notify();
                        r.map_err(|e| e.to_string())
                    })
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn node_name(&self, w: WorkspaceId, node: NodeRef, cx: &App) -> Option<String> {
        let snap = self.data.read(cx).snapshot(w)?;
        match node {
            NodeRef::Folder(id) => snap
                .folders
                .iter()
                .find(|f| f.id == id)
                .map(|f| f.name.clone()),
            NodeRef::Host(id) => snap
                .hosts
                .iter()
                .find(|h| h.id == id)
                .map(|h| h.name.clone()),
        }
    }

    fn delete(&mut self, w: WorkspaceId, node: NodeRef, cx: &mut Context<Self>) {
        let Some(name) = self.node_name(w, node, cx) else {
            return;
        };
        let (title, body) = match node {
            NodeRef::Folder(f) => {
                let (folders, hosts) = self
                    .data
                    .read(cx)
                    .snapshot(w)
                    .map(|s| subtree(s, f))
                    .unwrap_or_default();
                let inner = folders.len().saturating_sub(1);
                let mut body = "This cannot be undone.".to_string();
                if !hosts.is_empty() || inner > 0 {
                    body = format!(
                        "Everything inside goes too: {} and {}. {body}",
                        opnterm_state::hosts_text(hosts.len()),
                        if inner == 1 {
                            "1 folder".to_string()
                        } else {
                            format!("{inner} folders")
                        }
                    );
                }
                (format!("Delete folder \u{201c}{name}\u{201d}?"), body)
            }
            NodeRef::Host(_) => (
                format!("Delete host \u{201c}{name}\u{201d}?"),
                "This cannot be undone.".to_string(),
            ),
        };
        let data = self.data.clone();
        let action = Theme::get(cx).strings.get("delete", false).to_string();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                action,
                move |cx| {
                    data.update(cx, |d, cx| {
                        let r = match node {
                            NodeRef::Folder(f) => d.delete_folder_tree(w, f),
                            NodeRef::Host(h) => d.delete(w, h.0),
                        };
                        cx.notify();
                        r.map_err(|e| e.to_string())
                    })
                },
                cx,
            )
        });
        if self.selected == Some((w, node)) {
            self.selected = None;
        }
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn export(&mut self, w: WorkspaceId, node: NodeRef, cx: &mut Context<Self>) {
        let Some(name) = self.node_name(w, node, cx) else {
            return;
        };
        let file = export_file_name(&name);
        let data = self.data.clone();
        let view = cx.new(|cx| ExportDialog::new(data, w, export_selection(node), &name, file, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Imports an `.opnterm` file into `w`, inside `folder` when given.
    pub fn import(&mut self, w: WorkspaceId, folder: Option<FolderId>, cx: &mut Context<Self>) {
        let data = self.data.read(cx);
        if !data.is_unlocked(w) {
            return;
        }
        let name = match folder {
            Some(f) => self.node_name(w, NodeRef::Folder(f), cx),
            None => data.workspace(w).map(|x| x.name.clone()),
        };
        let Some(name) = name else { return };
        let data = self.data.clone();
        let view = cx.new(|cx| ImportDialog::new(data, w, folder, name, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Opens the Discovery tab to find devices and add them to `w`,
    /// inside `folder` when given.
    pub fn scan_network(
        &mut self,
        w: WorkspaceId,
        folder: Option<FolderId>,
        cx: &mut Context<Self>,
    ) {
        if !self.data.read(cx).is_unlocked(w) {
            return;
        }
        cx.emit(SidebarEvent::OpenDiscovery(Some((w, folder))));
    }

    /// Adds hosts from `~/.ssh/config` to `w`, inside `folder` when given.
    pub fn import_ssh_config(
        &mut self,
        w: WorkspaceId,
        folder: Option<FolderId>,
        cx: &mut Context<Self>,
    ) {
        let data = self.data.read(cx);
        if !data.is_unlocked(w) {
            return;
        }
        let name = match folder {
            Some(f) => self.node_name(w, NodeRef::Folder(f), cx),
            None => data.workspace(w).map(|x| x.name.clone()),
        };
        let Some(name) = name else { return };
        let data = self.data.clone();
        let view = cx.new(|cx| SshConfigDialog::new(data, w, folder, name, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Imports `~/.ssh/config` into the current workspace, in the selected
    /// folder (or the selected host's folder).
    /// New host in the current workspace, in the selected folder.
    pub fn new_host_current(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.current_workspace(cx) {
            let folder = self.current_folder(cx);
            self.edit_host(w, None, folder, cx);
        }
    }

    pub fn import_ssh_config_current(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.current_workspace(cx) {
            let folder = self.current_folder(cx);
            self.import_ssh_config(w, folder, cx);
        }
    }

    /// Scans into the current workspace, in the selected folder (or the
    /// selected host's folder).
    pub fn scan_current(&mut self, cx: &mut Context<Self>) {
        match self.current_workspace(cx) {
            Some(w) => {
                let folder = self.current_folder(cx);
                self.scan_network(w, folder, cx);
            }
            // Everything locked: Discovery still opens.
            None => cx.emit(SidebarEvent::OpenDiscovery(None)),
        }
    }

    /// Imports into the current workspace (the selection's, else the first
    /// unlocked one), at its top level.
    pub fn import_current(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.current_workspace(cx) {
            self.import(w, None, cx);
        }
    }

    /// Exports all of the current workspace (File > Export Workspace…).
    pub fn export_current(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.current_workspace(cx) {
            crate::backup_restore::export_workspace_dialog(&self.data, &self.modals, w, cx);
        }
    }

    fn rename_workspace(&mut self, w: WorkspaceId, cx: &mut Context<Self>) {
        let Some(name) = self.data.read(cx).workspace(w).map(|x| x.name.clone()) else {
            return;
        };
        let data = self.data.clone();
        let view = cx.new(|cx| {
            NameDialog::new(
                "Rename workspace",
                "Rename",
                &name,
                move |name, cx| {
                    data.update(cx, |d, cx| {
                        let r = d.rename_workspace(w, &name);
                        cx.notify();
                        r
                    })
                    .map_err(|e| e.to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Deletes a workspace after a confirmation: a server workspace is
    /// removed from every computer of the account; a Local one is gone for
    /// good, so its name must be typed.
    fn delete_workspace(&mut self, w: WorkspaceId, cx: &mut Context<Self>) {
        let (name, server, hosts) = {
            let d = self.data.read(cx);
            let Some(ws) = d.workspace(w) else { return };
            (
                ws.name.clone(),
                d.account_of(w).is_some(),
                d.snapshot(w)
                    .map(|s| s.hosts.iter().map(|h| h.id).collect::<Vec<_>>())
                    .unwrap_or_default(),
            )
        };
        let data = self.data.clone();
        let this = cx.entity().downgrade();
        let done = move |name: String, hosts: Vec<HostId>, cx: &mut App| {
            let _ = this.update(cx, |_, cx| {
                cx.emit(SidebarEvent::WorkspaceRemoved {
                    name,
                    hosts,
                    elsewhere: false,
                })
            });
        };
        if server {
            let n = name.clone();
            let view = cx.new(|cx| {
                ConfirmDialog::new(
                    format!("Delete {name}?"),
                    "It is removed from every computer signed in to this account, with all \
                     its folders, hosts, credentials and snippets. This can\u{2019}t be undone.",
                    "Delete",
                    move |cx| {
                        data.update(cx, |d, cx| {
                            let r = d.delete_workspace(w);
                            cx.notify();
                            r
                        })
                        .map_err(|e| e.to_string())?;
                        done(n.clone(), hosts.clone(), cx);
                        Ok(())
                    },
                    cx,
                )
            });
            self.modals.update(cx, |m, cx| m.show(view, cx));
        } else {
            let title = format!(
                "Delete {name} for good? Type its name to confirm (export it first to keep a copy)."
            );
            let view = cx.new(|cx| {
                NameDialog::new(
                    title,
                    "Delete",
                    "",
                    move |typed, cx| {
                        if typed != name {
                            return Err("Type the workspace\u{2019}s name exactly.".into());
                        }
                        data.update(cx, |d, cx| {
                            let r = d.delete_workspace(w);
                            cx.notify();
                            r
                        })
                        .map_err(|e| e.to_string())?;
                        done(name.clone(), hosts.clone(), cx);
                        Ok(())
                    },
                    cx,
                )
            });
            self.modals.update(cx, |m, cx| m.show(view, cx));
        }
    }

    /// A new workspace in a signed-in account.
    pub fn new_server_workspace(&mut self, a: AccountId, cx: &mut Context<Self>) {
        new_workspace_dialog(&self.data, &self.modals, a, cx);
    }

    fn edit_host(
        &mut self,
        w: WorkspaceId,
        host: Option<HostId>,
        folder: Option<FolderId>,
        cx: &mut Context<Self>,
    ) {
        let (data, modals) = (self.data.clone(), self.modals.clone());
        let view = cx.new(|cx| HostEditor::new(data, modals, w, host, folder, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn move_to(&mut self, w: WorkspaceId, n: NodeRef, cx: &mut Context<Self>) {
        let Some(snap) = self.data.read(cx).snapshot(w) else {
            return;
        };
        let (selection, name) = match n {
            NodeRef::Host(h) => (
                opnterm_core::export::Selection {
                    folders: vec![],
                    hosts: vec![h],
                },
                snap.hosts
                    .iter()
                    .find(|x| x.id == h)
                    .map(|x| x.name.clone()),
            ),
            NodeRef::Folder(f) => (
                opnterm_core::export::Selection {
                    folders: vec![f],
                    hosts: vec![],
                },
                snap.folders
                    .iter()
                    .find(|x| x.id == f)
                    .map(|x| x.name.clone()),
            ),
        };
        let what = format!("\u{201c}{}\u{201d}", name.unwrap_or_default());
        let data = self.data.clone();
        let view = cx.new(|cx| crate::move_dialog::MoveDialog::new(data, w, selection, &what, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn folder_settings(&mut self, w: WorkspaceId, f: FolderId, cx: &mut Context<Self>) {
        FolderPanel::show(self.data.clone(), self.modals.clone(), w, f, cx);
    }

    fn credentials(&mut self, w: WorkspaceId, cx: &mut Context<Self>) {
        let (data, modals) = (self.data.clone(), self.modals.clone());
        let view = cx.new(|cx| CredentialsView::new(data, modals.clone(), w, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// The workspace "New host" and "Credentials" act on: the selection's,
    /// else the one the picker shows (one workspace at a time), else the
    /// first unlocked one.
    fn current_workspace(&self, cx: &App) -> Option<WorkspaceId> {
        let shown = self.shown(cx);
        let data = self.data.read(cx);
        let all: Vec<WorkspaceId> = data.workspaces().iter().map(|w| w.id).collect();
        target_workspace(self.selected.map(|(w, _)| w), shown, &all, |w| {
            data.is_unlocked(w)
        })
    }

    /// The folder a new host goes into: the selected folder, or the
    /// selected host's folder.
    fn current_folder(&self, cx: &App) -> Option<FolderId> {
        let (w, node) = self.selected?;
        match node {
            NodeRef::Folder(f) => Some(f),
            NodeRef::Host(h) => {
                self.data
                    .read(cx)
                    .snapshot(w)?
                    .hosts
                    .iter()
                    .find(|x| x.id == h)?
                    .folder
            }
        }
    }

    /// A starting point in an empty workspace, as on the web page: New
    /// host, Import SSH config and Scan network as buttons.
    fn getting_started(
        &self,
        i: usize,
        w: WorkspaceId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let start =
            |id: &'static str, label: &str, item: MenuItem, kind, cx: &mut Context<Self>| {
                button((id, i), label.to_string(), kind, theme)
                    .h(px(28.0))
                    .text_size(px(12.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_menu(item, MenuTarget::Workspace(w), cx)
                    }))
            };
        div()
            .px(px(8.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("No hosts yet. Start here, or right-click for more."),
            )
            .child(start(
                "start-new-host",
                "New host",
                MenuItem::NewHost,
                ButtonKind::Primary,
                cx,
            ))
            .child(start(
                "start-import-ssh",
                "Import SSH config\u{2026}",
                MenuItem::ImportSshConfig,
                ButtonKind::Secondary,
                cx,
            ))
            .child(start(
                "start-scan",
                "Scan network\u{2026}",
                MenuItem::ScanNetwork,
                ButtonKind::Secondary,
                cx,
            ))
    }

    /// "Run script…" (#19): the run dialog with the host, or the folder's
    /// hosts (and those of the folders in it), checked.
    fn run_script(&mut self, w: WorkspaceId, n: NodeRef, cx: &mut Context<Self>) {
        let hosts = match n {
            NodeRef::Host(h) => vec![h],
            NodeRef::Folder(f) => self
                .data
                .read(cx)
                .snapshot(w)
                .map(|s| opnterm_state::library::subtree(s, f).1)
                .unwrap_or_default(),
        };
        let data = self.data.clone();
        let view = cx.new(|cx| crate::run_dialog::RunDialog::new(data, w, None, hosts, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn run_menu(&mut self, item: MenuItem, target: MenuTarget, cx: &mut Context<Self>) {
        self.menu = None;
        match (item, target) {
            (MenuItem::NewFolder, MenuTarget::Workspace(w)) => self.new_folder(w, None, cx),
            (MenuItem::NewHost, MenuTarget::Workspace(w)) => self.edit_host(w, None, None, cx),
            (MenuItem::NewFolder, MenuTarget::Node(w, NodeRef::Folder(f))) => {
                self.new_folder(w, Some(f), cx)
            }
            (MenuItem::NewHost, MenuTarget::Node(w, NodeRef::Folder(f))) => {
                self.edit_host(w, None, Some(f), cx)
            }
            (MenuItem::NewHost, MenuTarget::Node(w, NodeRef::Host(_))) => {
                let folder = self.current_folder(cx);
                self.edit_host(w, None, folder, cx)
            }
            (MenuItem::Connect, MenuTarget::Node(w, NodeRef::Host(h))) => self.open_host(w, h, cx),
            (MenuItem::OpenFiles, MenuTarget::Node(w, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::OpenFiles(w, h))
            }
            (MenuItem::OpenServices, MenuTarget::Node(w, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::OpenServices(w, h))
            }
            (MenuItem::OpenDocker, MenuTarget::Node(w, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::OpenDocker(w, h))
            }
            (MenuItem::OpenTmux, MenuTarget::Node(w, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::OpenTmux(w, h))
            }
            (MenuItem::OpenMetrics, MenuTarget::Node(w, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::OpenMetrics(w, h))
            }
            (MenuItem::StartTunnels, MenuTarget::Node(w, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::StartTunnels(w, h))
            }
            (MenuItem::RunScript, MenuTarget::Node(w, n)) => self.run_script(w, n, cx),
            (MenuItem::StopTunnels, MenuTarget::Node(_, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::StopTunnels(h))
            }
            (MenuItem::Edit, MenuTarget::Node(w, NodeRef::Host(h))) => {
                self.edit_host(w, Some(h), None, cx)
            }
            (MenuItem::Duplicate, MenuTarget::Node(w, NodeRef::Host(h))) => {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                let view = cx.new(|cx| HostEditor::duplicate(data, modals, w, h, cx));
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
            (MenuItem::MoveTo, MenuTarget::Node(w, n)) => self.move_to(w, n, cx),
            (MenuItem::Rename, MenuTarget::Node(w, n)) => self.rename(w, n, cx),
            (MenuItem::Delete, MenuTarget::Node(w, n)) => self.delete(w, n, cx),
            (MenuItem::FolderSettings, MenuTarget::Node(w, NodeRef::Folder(f))) => {
                self.folder_settings(w, f, cx)
            }
            (MenuItem::Export, MenuTarget::Node(w, n)) => self.export(w, n, cx),
            (MenuItem::Import, MenuTarget::Workspace(w)) => self.import(w, None, cx),
            (MenuItem::ExportWorkspace, MenuTarget::Workspace(w)) => {
                crate::backup_restore::export_workspace_dialog(&self.data, &self.modals, w, cx)
            }
            (MenuItem::ScanNetwork, MenuTarget::Workspace(w)) => self.scan_network(w, None, cx),
            (MenuItem::ImportSshConfig, MenuTarget::Workspace(w)) => {
                self.import_ssh_config(w, None, cx)
            }
            (MenuItem::ImportSshConfig, MenuTarget::Node(w, NodeRef::Folder(f))) => {
                self.import_ssh_config(w, Some(f), cx)
            }
            (MenuItem::ScanNetwork, MenuTarget::Node(w, NodeRef::Folder(f))) => {
                self.scan_network(w, Some(f), cx)
            }
            (MenuItem::Import, MenuTarget::Node(w, NodeRef::Folder(f))) => {
                self.import(w, Some(f), cx)
            }
            (MenuItem::Credentials, MenuTarget::Workspace(w)) => self.credentials(w, cx),
            (MenuItem::AddWorkspace, _) => cx.emit(SidebarEvent::AddWorkspace),
            (MenuItem::RenameWorkspace, MenuTarget::Workspace(w)) => self.rename_workspace(w, cx),
            (MenuItem::DeleteWorkspace, MenuTarget::Workspace(w)) => self.delete_workspace(w, cx),
            _ => {}
        }
        cx.notify();
    }

    fn open_menu(&mut self, target: MenuTarget, e: &MouseDownEvent, cx: &mut Context<Self>) {
        if let MenuTarget::Node(w, n) = target {
            self.selected = Some((w, n));
        }
        self.menu = Some(ContextMenu {
            position: e.position,
            target,
        });
        cx.stop_propagation();
        cx.notify();
    }

    // ----- rendering -----

    /// Works out which SSH hosts collect metrics (once per data change).
    fn update_metrics_hosts(&mut self, cx: &App) {
        let d = self.data.read(cx);
        if self.metrics_hosts.0 == Some(d.revision()) {
            return;
        }
        let mut set = HashSet::new();
        for w in d.workspaces() {
            let Some(snap) = d.snapshot(w.id) else {
                continue;
            };
            for h in snap.hosts.iter().filter(|h| h.protocol == Protocol::Ssh) {
                if opnterm_state::dashboard::coverage_of(h, snap, w)
                    == opnterm_state::dashboard::Coverage::Metrics
                {
                    set.insert(h.id);
                }
            }
        }
        self.metrics_hosts = (Some(d.revision()), set);
    }

    fn host_status(&self, id: HostId, cx: &App) -> Option<Hsla> {
        let theme = Theme::get(cx);
        let mut best: Option<Hsla> = None;
        for t in self.workbench.read(cx).tabs() {
            if t.kind == TabKind::Host(id) {
                let c = match t.status {
                    TabStatus::Connected => return Some(theme.success),
                    TabStatus::Connecting => theme.warning,
                    TabStatus::Disconnected(_) => theme.danger,
                };
                best = best.or(Some(c));
            }
        }
        best
    }

    fn render_row(
        &self,
        index: usize,
        w: WorkspaceId,
        row: &Row,
        drag_enabled: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dragging = cx.has_active_drag();
        let hover = if dragging { self.drop_hover } else { None };
        match row {
            Row::AccountHeader {
                account,
                email,
                host,
                first,
            } => self.render_account_header(index, *account, email, host, *first, theme, cx),
            Row::WorkspaceHeader { id, name, subtitle } => {
                let id = *id;
                let target = hover == Some((id, DropTarget::Root));
                div()
                    .id(("ws", index))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .pt(px(14.0))
                    .pb(px(4.0))
                    .rounded(px(6.0))
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .when(target, |d| d.bg(theme.accent_soft))
                    .child(crate::chrome::section_header(name, theme))
                    // The server's host.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::NORMAL)
                            .child(
                                subtitle
                                    .as_ref()
                                    .map(|s| format!("\u{b7} {s}"))
                                    .unwrap_or_default(),
                            ),
                    )
                    .when(self.data.read(cx).is_unlocked(id), |d| {
                        // New folder / host / scan / import, without a right-click.
                        d.child(
                            div()
                                .id(("ws-add", index))
                                .ml_auto()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(20.0))
                                .rounded(px(5.0))
                                .text_size(px(15.0))
                                .font_weight(gpui::FontWeight::NORMAL)
                                .cursor(CursorStyle::PointingHand)
                                .hover(|s| s.bg(theme.bg_input).text_color(theme.text))
                                .child("+")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, e, _, cx| {
                                        this.open_menu(MenuTarget::Workspace(id), e, cx)
                                    }),
                                ),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e, _, cx| {
                            if this.data.read(cx).is_unlocked(id) {
                                this.open_menu(MenuTarget::Workspace(id), e, cx)
                            }
                        }),
                    )
                    .on_drag_move(
                        cx.listener(move |this, e: &DragMoveEvent<DraggedRow>, _, cx| {
                            this.drag_move(id, None, e, cx)
                        }),
                    )
                    .on_drop(cx.listener(|this, item: &DraggedRow, _, cx| this.drop_row(item, cx)))
                    .into_any_element()
            }
            Row::Locked { workspace } => {
                let ws = *workspace;
                div()
                    .id(("locked", index))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .text_color(theme.text_muted)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.bg_input))
                    .child(format!(
                        "{} \u{2014} click to {}",
                        theme.strings.get("vault_locked", false),
                        theme.strings.get("unlock", false).to_lowercase()
                    ))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Unlock(ws))))
                    .into_any_element()
            }
            Row::Folder {
                id,
                depth,
                name,
                sort,
                expanded,
                look,
            } => {
                // Its own colour and icon (#103), else the folder's look.
                let folder_colour = look.colour.map_or_else(
                    || crate::chrome::folder_color(theme),
                    crate::device_icons::colour_of,
                );
                let glyph = match look.icon {
                    Some(i) => crate::device_icons::host_icon(i, folder_colour, 13.0),
                    None => folder_glyph(folder_colour),
                };
                let (fid, node) = (*id, NodeRef::Folder(*id));
                let selected = self.selected == Some((w, node));
                let place = match hover {
                    Some((hw, DropTarget::Node(n, p))) if hw == w && n == node => Some(p),
                    _ => None,
                };
                let sort_btn = div()
                    .id(("sort", index))
                    .ml_auto()
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.text_color(theme.text).bg(theme.bg_input))
                    .child(sort_label(*sort))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_sort(w, fid, cx);
                    }));
                let row = div()
                    .id(("folder", index))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(28.0))
                    .pl(indent(*depth))
                    .pr(px(8.0))
                    .rounded(px(6.0))
                    .text_color(theme.text)
                    .cursor(CursorStyle::PointingHand)
                    .when(selected, |d| d.bg(theme.accent_soft))
                    .when(!selected, |d| d.hover(|s| s.bg(theme.bg_input)))
                    .when(place == Some(DropPlace::Into), |d| {
                        d.bg(theme.accent_soft)
                            .border_1()
                            .border_color(theme.accent)
                    })
                    .child(
                        div()
                            .id(("chevron", index))
                            .w(px(12.0))
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child(if *expanded { "\u{25be}" } else { "\u{25b8}" })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_expanded(fid);
                                cx.notify();
                            })),
                    )
                    // A folder reads as a folder, not a host: a folder icon
                    // and its name in the accent colour, or gold (as the
                    // Dashboard's group headings).
                    .child(glyph.flex_shrink_0())
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(folder_colour)
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(name.clone()),
                    )
                    .child(sort_btn)
                    // Click selects; the chevron or a double click opens/closes.
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        this.selected = Some((w, node));
                        this.menu = None;
                        if e.click_count() >= 2 {
                            this.toggle_expanded(fid);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e, _, cx| {
                            this.open_menu(MenuTarget::Node(w, node), e, cx)
                        }),
                    );
                self.with_drop_line(
                    self.draggable(row, w, node, name, drag_enabled, cx),
                    place,
                    *depth,
                    theme,
                )
            }
            Row::Host {
                id,
                depth,
                name,
                protocol,
                address,
                badge,
                look,
                nested: _,
            } => {
                // Its icon (in its colour) or a dot of its colour (#103).
                let mark = match (look.icon, look.colour) {
                    (Some(i), c) => Some(crate::device_icons::host_icon(
                        i,
                        c.map_or(theme.text_muted, crate::device_icons::colour_of),
                        13.0,
                    )),
                    (None, Some(c)) => Some(
                        div()
                            .flex_shrink_0()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(crate::device_icons::colour_of(c)),
                    ),
                    (None, None) => None,
                };
                // Its tags after the address; one sets the search to it.
                let mut tags = div().flex().flex_row().gap(px(6.0)).flex_shrink_0();
                for (t, tag) in look.tags.iter().take(3).enumerate() {
                    let find = format!("#{tag}");
                    tags = tags.child(
                        div()
                            .id(("host-tag", index * 8 + t))
                            .text_size(px(11.0))
                            .text_color(theme.accent)
                            .cursor(CursorStyle::PointingHand)
                            .child(format!("#{tag}"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.search.update(cx, |f, cx| f.set_text(&find, cx));
                                cx.notify();
                            })),
                    );
                }
                let (hid, node) = (*id, NodeRef::Host(*id));
                let selected = self.selected == Some((w, node));
                let place = match hover {
                    Some((hw, DropTarget::Node(n, p))) if hw == w && n == node => Some(p),
                    _ => None,
                };
                let status = self.host_status(hid, cx);
                let metrics = self.metrics_hosts.1.contains(&hid);
                let hovered = self.hovered_host == Some((w, hid)) && !cx.has_active_drag();
                let row =
                    div()
                        .id(("host", index))
                        .relative()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .h(px(HOST_ROW_H))
                        .pl(indent(*depth))
                        .pr(px(8.0))
                        .rounded(px(6.0))
                        .text_color(theme.text)
                        .cursor(CursorStyle::PointingHand)
                        .when(selected, |d| d.bg(theme.accent_soft))
                        .when(!selected, |d| d.hover(|s| s.bg(theme.bg_input)))
                        // The full name and address when they do not fit.
                        .tooltip(tooltip(format!("{name}\n{address}")))
                        // The name, protocol and buttons on top; where the host
                        // points below, across the row's whole width.
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .children(mark)
                                // A server-run host gets a small server icon
                                // before its name, where the row's buttons
                                // never cover it (#119).
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .when(badge.is_some(), |d| {
                                            d.child(
                                                div()
                                                    .id(("host-server", index))
                                                    .flex_shrink_0()
                                                    .child(crate::device_icons::host_icon(
                                                        opnterm_core::about::Icon::Server,
                                                        theme.accent,
                                                        12.0,
                                                    ))
                                                    .tooltip(tooltip(
                                                        "Server sessions: the server runs this \
                                                         host\u{2019}s sessions when it can be \
                                                         reached",
                                                    )),
                                            )
                                        })
                                        .child(div().min_w_0().truncate().child(name.clone())),
                                )
                                .children(
                                    self.tunnels
                                        .get(&hid)
                                        .and_then(|t| tunnel_glyph(t.mark, theme)),
                                )
                                // A fixed column, so the buttons line up whatever the
                                // protocol's name.
                                .child(
                                    div()
                                        .flex()
                                        .justify_end()
                                        .w(px(40.0))
                                        .flex_shrink_0()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(protocol_label(*protocol)),
                                )
                                .children(status.map(|c| crate::chrome::status_dot(c, 7.0, theme))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(address.clone()),
                                )
                                .child(tags),
                        )
                        // The buttons show on hover or when selected, over the
                        // row's right end, so names get the whole width
                        // otherwise.
                        .when(selected || hovered, |d| {
                            d.child(self.host_buttons(
                                index, w, hid, *protocol, metrics, selected, theme, cx,
                            ))
                        })
                        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                            let now = over.then_some((w, hid));
                            // Leaving another row never clears this one.
                            if (*over || this.hovered_host == Some((w, hid)))
                                && this.hovered_host != now
                            {
                                this.hovered_host = now;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                            this.selected = Some((w, node));
                            this.menu = None;
                            if e.click_count() >= 2 {
                                this.open_host(w, hid, cx);
                            }
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, e, _, cx| {
                                this.open_menu(MenuTarget::Node(w, node), e, cx)
                            }),
                        );
                self.with_drop_line(
                    self.draggable(row, w, node, name, drag_enabled, cx),
                    place,
                    *depth,
                    theme,
                )
            }
        }
    }

    /// A host row's buttons: terminal, files (SSH) and metrics (SSH hosts
    /// that collect metrics), right-aligned over the row with its
    /// background behind them.
    #[allow(clippy::too_many_arguments)]
    fn host_buttons(
        &self,
        index: usize,
        w: WorkspaceId,
        hid: HostId,
        protocol: Protocol,
        metrics: bool,
        selected: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let node = NodeRef::Host(hid);
        let mut buttons = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .pl(px(6.0))
            .pr(px(4.0))
            .h_full()
            .rounded(px(6.0))
            .bg(if selected {
                theme.accent_soft
            } else {
                theme.bg_input
            })
            .child(
                row_button(("host-term", index), theme)
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(10.5))
                            .child(">_"),
                    )
                    .tooltip(tooltip("Open a terminal"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some((w, node));
                        this.open_host(w, hid, cx);
                        cx.notify();
                    })),
            );
        if protocol == Protocol::Ssh {
            buttons = buttons.child(
                row_button(("host-files", index), theme)
                    .child(folder_glyph(theme.text_muted))
                    .tooltip(tooltip("Open files (SFTP)"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some((w, node));
                        cx.emit(SidebarEvent::OpenFiles(w, hid));
                        cx.notify();
                    })),
            );
            buttons = buttons.child(
                row_button(("host-tmux", index), theme)
                    .child(tmux_glyph(theme.text_muted))
                    .tooltip(tooltip("tmux sessions"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some((w, node));
                        cx.emit(SidebarEvent::OpenTmux(w, hid));
                        cx.notify();
                    })),
            );
        }
        if metrics {
            buttons = buttons.child(
                row_button(("host-metrics", index), theme)
                    .child(metrics_glyph(theme.text_muted))
                    .tooltip(tooltip("Open metrics"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some((w, node));
                        cx.emit(SidebarEvent::OpenMetrics(w, hid));
                        cx.notify();
                    })),
            );
        }
        // Services (#107) and Docker (#106), for SSH hosts with the
        // feature turned on.
        let (services, docker) = self
            .data
            .read(cx)
            .snapshot(w)
            .and_then(|s| s.hosts.iter().find(|h| h.id == hid))
            .filter(|_| protocol == Protocol::Ssh)
            .map_or((false, false), |h| {
                let f = &h.settings.about.features;
                (f.services == Some(true), f.docker == Some(true))
            });
        if docker {
            buttons = buttons.child(
                row_button(("host-docker", index), theme)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("\u{25a6}"),
                    )
                    .tooltip(tooltip("Docker"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some((w, node));
                        cx.emit(SidebarEvent::OpenDocker(w, hid));
                        cx.notify();
                    })),
            );
        }
        if services {
            buttons = buttons.child(
                row_button(("host-services", index), theme)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("\u{25ce}"),
                    )
                    .tooltip(tooltip("Services"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some((w, node));
                        cx.emit(SidebarEvent::OpenServices(w, hid));
                        cx.notify();
                    })),
            );
        }
        // Opaque under a translucent selection colour, so the row's text
        // does not show through.
        div()
            .absolute()
            .top(px(4.0))
            .bottom(px(4.0))
            .right(px(4.0))
            .rounded(px(6.0))
            .bg(theme.bg_sidebar)
            .child(buttons)
    }

    fn draggable(
        &self,
        row: gpui::Stateful<gpui::Div>,
        w: WorkspaceId,
        node: NodeRef,
        name: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        // Drop positions are planned on the unfiltered tree, so dragging is
        // off while the search filter is in use.
        if !enabled {
            return row;
        }
        let item = DraggedRow {
            workspace: w,
            node,
            label: name.to_string().into(),
        };
        row.on_drag(item, |item, _, _, cx| {
            let label = item.label.clone();
            cx.new(|_| DragPreview(label))
        })
        .on_drag_move(
            cx.listener(move |this, e: &DragMoveEvent<DraggedRow>, _, cx| {
                this.drag_move(w, Some(node), e, cx)
            }),
        )
        .on_drop(cx.listener(|this, item: &DraggedRow, _, cx| this.drop_row(item, cx)))
    }

    fn with_drop_line(
        &self,
        row: gpui::Stateful<gpui::Div>,
        place: Option<DropPlace>,
        depth: u8,
        theme: &Theme,
    ) -> AnyElement {
        let line = |show: bool| {
            div()
                .h(px(2.0))
                .ml(indent(depth))
                .mr(px(8.0))
                .rounded(px(1.0))
                .when(show, |d| d.bg(theme.accent))
        };
        div()
            .flex()
            .flex_col()
            .child(line(place == Some(DropPlace::Before)))
            .child(row)
            .child(line(place == Some(DropPlace::After)))
            .into_any_element()
    }

    /// An account's section: its sign-in state as a dot, "email · host",
    /// and "Sign in" while signed out.
    #[allow(clippy::too_many_arguments)]
    fn render_account_header(
        &self,
        index: usize,
        account: AccountId,
        email: &str,
        host: &str,
        first: WorkspaceId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = self.data.read(cx).account_status(account);
        div()
            .id(("acct", index))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .pt(px(16.0))
            .pb(px(2.0))
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .children(status.map(|st| {
                let sync = crate::sync_runner::SyncRunner::status(account, cx);
                let (tone, tip) = opnterm_state::sync_dot(Some(st), sync.as_ref());
                let color = match tone {
                    opnterm_state::StatusTone::Good => theme.success,
                    opnterm_state::StatusTone::Neutral => theme.text_muted,
                    opnterm_state::StatusTone::Busy => theme.warning,
                    opnterm_state::StatusTone::Bad => theme.danger,
                };
                div()
                    .id(("acct-status", index))
                    .flex_shrink_0()
                    .child(crate::chrome::status_dot(color, 7.0, theme))
                    .tooltip(tooltip(tip))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{email} \u{b7} {host}")),
            )
            .when(
                status == Some(opnterm_state::ServerStatus::SignedOut),
                |d| {
                    d.child(
                        div()
                            .id(("acct-sign-in", index))
                            .flex_shrink_0()
                            .text_color(theme.accent)
                            .cursor(CursorStyle::PointingHand)
                            .child("Sign in")
                            .tooltip(tooltip("Signed out - sign in again"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SidebarEvent::SignInAgain(first))
                            })),
                    )
                },
            )
            .when(self.data.read(cx).is_account_unlocked(account), |d| {
                d.child(
                    div()
                        .id(("acct-new-ws", index))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(20.0))
                        .rounded(px(5.0))
                        .text_size(px(15.0))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(theme.bg_input).text_color(theme.text))
                        .child("+")
                        .tooltip(tooltip("New workspace in this account"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.new_server_workspace(account, cx)
                        })),
                )
            })
            .into_any_element()
    }

    /// The switcher at the top of the sidebar: the current scope; a click
    /// (or ⌘⇧A) lists "All", every account and "Local".
    fn render_scope_switcher(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let scope = self.scope(cx);
        let choices = scope_choices(&self.account_labels(cx));
        let label = choices
            .iter()
            .find(|(s, _)| *s == scope)
            .map_or_else(|| "All".to_string(), |(_, l)| l.clone());
        let mut root = div().relative().child(
            div()
                .id("scope-switcher")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .text_size(px(12.0))
                .text_color(theme.text)
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(theme.bg_input))
                .tooltip(tooltip(if cfg!(target_os = "macos") {
                    "Show all, one account, or this Mac (\u{21e7}\u{2318}A)"
                } else {
                    "Show all, one account, or this computer (Ctrl+Shift+A)"
                }))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(div().text_color(theme.text_muted).child("\u{25be}"))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_scope_menu(cx))),
        );
        if self.scope_menu {
            let mut list = div()
                .id("scope-menu")
                .occlude()
                .flex()
                .flex_col()
                .min_w(px(200.0))
                .p(px(4.0))
                .rounded(px(8.0))
                .bg(theme.bg_panel)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .text_color(theme.text)
                .font_family(theme.ui_font.clone())
                .text_size(theme.ui_size)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.scope_menu = false;
                    cx.notify();
                }));
            for (i, (choice, text)) in choices.into_iter().enumerate() {
                list = list.child(
                    div()
                        .id(("scope-item", i))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(5.0))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(theme.accent_soft))
                        .child(div().w(px(12.0)).child(if choice == scope {
                            "\u{2713}"
                        } else {
                            ""
                        }))
                        .child(text)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_scope(choice, cx))),
                );
            }
            root = root.child(
                div()
                    .absolute()
                    .top(px(28.0))
                    .left_0()
                    .child(deferred(anchored().snap_to_window().child(list)).with_priority(1)),
            );
        }
        root.into_any_element()
    }

    /// The workspace picker at the top of the sidebar (#101, one workspace
    /// at a time): the shown workspace's name; a click (or ⌘⇧A) lists every
    /// workspace, under "This computer" and each server account.
    fn render_workspace_picker(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let views = self.data.read(cx).views();
        let shown = self.shown(cx);
        let groups = workspace_groups(&views);
        let label = groups
            .iter()
            .flat_map(|g| g.workspaces.iter())
            .find(|(id, _)| Some(*id) == shown)
            .map_or_else(|| "No workspace".to_string(), |(_, n)| n.clone());
        let mut root = div().relative().child(
            div()
                .id("workspace-picker")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .text_size(px(12.0))
                .text_color(theme.text)
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(theme.bg_input))
                .tooltip(tooltip(if cfg!(target_os = "macos") {
                    "Switch workspace (\u{21e7}\u{2318}A)"
                } else {
                    "Switch workspace (Ctrl+Shift+A)"
                }))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(div().text_color(theme.text_muted).child("\u{25be}"))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_scope_menu(cx))),
        );
        if self.scope_menu {
            let mut list = div()
                .id("workspace-menu")
                .occlude()
                .flex()
                .flex_col()
                .min_w(px(220.0))
                .max_h(px(420.0))
                .overflow_y_scroll()
                .p(px(4.0))
                .rounded(px(8.0))
                .bg(theme.bg_panel)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .text_color(theme.text)
                .font_family(theme.ui_font.clone())
                .text_size(theme.ui_size)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.scope_menu = false;
                    cx.notify();
                }));
            let mut i = 0usize;
            for g in groups {
                list = list.child(
                    div()
                        .px(px(10.0))
                        .pt(px(6.0))
                        .pb(px(2.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(g.title),
                );
                for (id, name) in g.workspaces {
                    i += 1;
                    let locked = !self.data.read(cx).is_unlocked(id);
                    list = list.child(
                        div()
                            .id(("workspace-item", i))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(5.0))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(theme.accent_soft))
                            .child(div().w(px(12.0)).child(if Some(id) == shown {
                                "\u{2713}"
                            } else {
                                ""
                            }))
                            .child(div().flex_1().min_w_0().truncate().child(name))
                            .when(locked, |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child("locked"),
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.set_shown(id, cx))),
                    );
                }
            }
            root = root.child(
                div()
                    .absolute()
                    .top(px(28.0))
                    .left_0()
                    .child(deferred(anchored().snap_to_window().child(list)).with_priority(1)),
            );
        }
        root.into_any_element()
    }

    fn render_menu(&self, menu: &ContextMenu, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = &theme.strings;
        let items: Vec<(MenuItem, String)> = match menu.target {
            MenuTarget::Workspace(_) => vec![
                (MenuItem::NewFolder, s.get("new_folder", false).into()),
                (MenuItem::NewHost, s.get("new_host", false).into()),
                (
                    MenuItem::Credentials,
                    format!("{}\u{2026}", s.get("credentials", false)),
                ),
                (
                    MenuItem::Import,
                    format!("{}\u{2026}", s.get("import", false)),
                ),
                (MenuItem::ExportWorkspace, "Export workspace\u{2026}".into()),
                (MenuItem::ScanNetwork, "Scan network\u{2026}".into()),
                (
                    MenuItem::ImportSshConfig,
                    "Import SSH config\u{2026}".into(),
                ),
                (MenuItem::AddWorkspace, "Add workspace\u{2026}".into()),
                (MenuItem::RenameWorkspace, "Rename workspace\u{2026}".into()),
                (MenuItem::DeleteWorkspace, "Delete workspace\u{2026}".into()),
            ],
            MenuTarget::Node(_, NodeRef::Folder(_)) => vec![
                (MenuItem::NewFolder, s.get("new_folder", false).into()),
                (MenuItem::NewHost, s.get("new_host", false).into()),
                (
                    MenuItem::Rename,
                    format!("{}\u{2026}", s.get("rename", false)),
                ),
                (
                    MenuItem::Delete,
                    format!("{}\u{2026}", s.get("delete", false)),
                ),
                (
                    MenuItem::FolderSettings,
                    format!("{}\u{2026}", s.get("folder_settings", false)),
                ),
                (MenuItem::MoveTo, "Move to workspace\u{2026}".into()),
                (
                    MenuItem::Export,
                    format!("{}\u{2026}", s.get("export", false)),
                ),
                (
                    MenuItem::Import,
                    format!("{}\u{2026}", s.get("import", false)),
                ),
                (MenuItem::ScanNetwork, "Scan network\u{2026}".into()),
                (
                    MenuItem::ImportSshConfig,
                    "Import SSH config\u{2026}".into(),
                ),
                (MenuItem::RunScript, "Run script\u{2026}".into()),
            ],
            MenuTarget::Node(w, NodeRef::Host(h)) => {
                let (ssh, telnet, forwards, services, docker) = self
                    .data
                    .read(cx)
                    .snapshot(w)
                    .and_then(|s| s.hosts.iter().find(|x| x.id == h))
                    .map_or((false, false, false, false, false), |x| {
                        (
                            x.protocol == Protocol::Ssh,
                            x.protocol == Protocol::Telnet,
                            !x.settings.forwards.is_empty(),
                            x.settings.about.features.services == Some(true),
                            x.settings.about.features.docker == Some(true),
                        )
                    });
                let mut items = vec![(MenuItem::Connect, "Open terminal".to_string())];
                if ssh {
                    items.push((MenuItem::OpenFiles, "Open files".to_string()));
                    items.push((MenuItem::OpenTmux, "tmux sessions".to_string()));
                }
                if ssh && services {
                    items.push((MenuItem::OpenServices, "Services".to_string()));
                }
                if ssh && docker {
                    items.push((MenuItem::OpenDocker, "Docker".to_string()));
                }
                if self.metrics_hosts.1.contains(&h) {
                    items.push((MenuItem::OpenMetrics, "Open metrics".to_string()));
                }
                let active = self.tunnels.get(&h).is_some_and(|t| t.active);
                if active {
                    items.push((MenuItem::StopTunnels, "Stop tunnels".to_string()));
                } else if ssh && forwards {
                    items.push((MenuItem::StartTunnels, "Start tunnels".to_string()));
                }
                if ssh || telnet {
                    items.push((MenuItem::RunScript, "Run script\u{2026}".to_string()));
                }
                items.extend(host_menu_rest(s));
                items
            }
        };
        let target = menu.target;
        let mut list = div()
            .id("context-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(180.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        for (i, (item, label)) in items.into_iter().enumerate() {
            list = list.child(
                div()
                    .id(("menu-item", i))
                    .flex()
                    .items_center()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(5.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.accent_soft))
                    .when(
                        matches!(item, MenuItem::Delete | MenuItem::DeleteWorkspace),
                        |d| d.text_color(theme.danger),
                    )
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.run_menu(item, target, cx))),
            );
        }
        deferred(
            anchored()
                .position(menu.position)
                .snap_to_window()
                .child(list),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuItem {
    NewFolder,
    NewHost,
    Connect,
    OpenFiles,
    OpenTmux,
    OpenServices,
    OpenDocker,
    OpenMetrics,
    /// "Run script…" (#19) on a host or a folder's hosts.
    RunScript,
    StartTunnels,
    StopTunnels,
    Edit,
    Duplicate,
    MoveTo,
    Rename,
    Delete,
    FolderSettings,
    Export,
    ExportWorkspace,
    Import,
    ScanNetwork,
    ImportSshConfig,
    Credentials,
    AddWorkspace,
    RenameWorkspace,
    DeleteWorkspace,
}

impl Render for SidebarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        self.update_metrics_hosts(cx);
        let rows = self.rows(cx);
        let drag_enabled = self.filter(cx).trim().is_empty();
        let mut list = div()
            .id("sidebar-rows")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(8.0))
            .py(px(4.0))
            .gap(px(2.0))
            .track_focus(&self.focus)
            .key_context("Sidebar")
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    if this.menu.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            // Right-click on empty space: the workspace menu (rows with their
            // own menu stop the event first).
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e, _, cx| {
                    if let Some(w) = this.current_workspace(cx) {
                        this.open_menu(MenuTarget::Workspace(w), e, cx);
                    }
                }),
            );

        // Quick connect: the search reads as an address.
        if let Some(t) = opnterm_core::quick::parse(&self.filter(cx))
            .filter(|_| self.current_workspace(cx).is_some())
        {
            list = list.child(
                div()
                    .id("quick-connect")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .my(px(4.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_dashed()
                    .border_color(theme.accent)
                    .text_size(px(12.5))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.bg_input))
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(11.0))
                            .text_color(theme.accent)
                            .child(">_"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("Connect to {}", t.text())),
                    )
                    .tooltip(tooltip(
                        "Connect without saving a host first (Enter). File \u{203a} Save Tab as \
                         Host keeps it.",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.quick_connect(cx))),
            );
        }

        // This Mac: a local shell.
        list = list
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .child(crate::chrome::section_header("Local", &theme)),
            )
            .child(
                div()
                    .id("this-mac")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.bg_input))
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(">_"),
                    )
                    .child(THIS_COMPUTER_TITLE)
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("shell"),
                    )
                    .on_click(cx.listener(|_, e: &ClickEvent, _, cx| {
                        if e.click_count() >= 2 {
                            cx.emit(SidebarEvent::OpenLocal);
                        }
                    })),
            );

        for (i, (w, row)) in rows.iter().enumerate() {
            list = list.child(self.render_row(i, *w, row, drag_enabled, &theme, cx));
            let empty = self
                .data
                .read(cx)
                .snapshot(*w)
                .is_some_and(|s| s.hosts.is_empty() && s.folders.is_empty());
            if drag_enabled && empty && matches!(row, Row::WorkspaceHeader { .. }) {
                let server = matches!(
                    self.data.read(cx).workspace(*w).map(|w| &w.kind),
                    Some(opnterm_core::model::WorkspaceKind::Server { .. })
                );
                if server {
                    list = list.child(
                        div()
                            .px(px(8.0))
                            .py(px(6.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child("Nothing synced yet \u{2014} sync arrives in a later update."),
                    );
                } else {
                    list = list.child(self.getting_started(i, *w, &theme, cx));
                }
            }
        }
        if rows
            .iter()
            .all(|(_, r)| matches!(r, Row::WorkspaceHeader { .. } | Row::Locked { .. }))
            && !drag_enabled
        {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_color(theme.text_muted)
                    .child("No hosts match."),
            );
        }
        // The search leaves out hosts the switch hides (#90): say so, with
        // a way to show them.
        // With one workspace at a time the search looks everywhere already.
        let hidden = if self.one_workspace(cx) {
            0
        } else {
            hidden_matches(
                &self.data.read(cx).views(),
                self.scope(cx),
                &self.filter(cx),
            )
        };
        if hidden > 0 {
            list = list.child(
                div()
                    .id("hidden-matches")
                    .mx(px(8.0))
                    .my(px(6.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.bg_input).text_color(theme.text))
                    .child(format!("{hidden} more in other workspaces \u{b7} Show all"))
                    .on_click(cx.listener(|this, _, _, cx| this.set_scope(SidebarScope::All, cx))),
            );
        }

        let new_host = theme.strings.get("new_host", false).to_string();
        let creds = theme.strings.get("credentials", false).to_string();
        let settings_tip = format!(
            "{} ({})",
            theme.strings.get("settings", false),
            if cfg!(target_os = "macos") {
                "\u{2318},"
            } else {
                "Ctrl+Shift+,"
            }
        );
        let footer = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .border_t_1()
            .border_color(theme.border)
            .children(self.notice.clone().map(|n| {
                div()
                    .px(px(12.0))
                    .pt(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.warning)
                    .child(n)
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .child(
                        button(
                            "new-host",
                            format!("+  {new_host}"),
                            ButtonKind::Primary,
                            &theme,
                        )
                        .h(px(30.0))
                        .px(px(12.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(w) = this.current_workspace(cx) {
                                let folder = this.current_folder(cx);
                                this.edit_host(w, None, folder, cx);
                            }
                        })),
                    )
                    .child(div().flex_1())
                    .child(
                        button("credentials", creds, ButtonKind::Ghost, &theme).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(w) = this.current_workspace(cx) {
                                    this.credentials(w, cx);
                                }
                            }),
                        ),
                    )
                    .child(
                        // The menu bar's Settings item is easy to miss, so the
                        // sidebar offers it too.
                        button("settings", "\u{2699}", ButtonKind::Ghost, &theme)
                            .px(px(6.0))
                            .text_size(px(16.0))
                            .tooltip(tooltip(settings_tip))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(crate::OpenSettings), cx)
                            }),
                    ),
            );

        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .bg(theme.bg_sidebar)
            .border_r_1()
            .border_color(theme.border)
            // A circuit board's traces, behind the rows (Copper Circuit).
            .children(crate::chrome::board(&theme, crate::chrome::SIDEBAR_TRACES))
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(10.0))
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .map(|d| {
                        if self.one_workspace(cx) {
                            d.child(self.render_workspace_picker(&theme, cx))
                        } else if !self.data.read(cx).accounts().is_empty() {
                            d.child(self.render_scope_switcher(&theme, cx))
                        } else {
                            d
                        }
                    })
                    .child(self.search.clone()),
            )
            .child(list)
            .child(footer);
        if let Some(menu) = &self.menu {
            root = root.child(self.render_menu(menu, &theme, cx));
        }
        root
    }
}

/// A small square button on a host row; it does not select or drag the row.
fn row_button(id: impl Into<gpui::ElementId>, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(22.0))
        .rounded(px(5.0))
        .text_color(theme.text_muted)
        .cursor(CursorStyle::PointingHand)
        .hover(|s| s.bg(theme.border).text_color(theme.text))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A line-drawn folder (13 x 10), for the "Open files" button.
pub(crate) fn folder_glyph(color: Hsla) -> gpui::Div {
    div()
        .relative()
        .w(px(13.0))
        .h(px(10.0))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(px(6.0))
                .h(px(3.0))
                .border_1()
                .border_b_0()
                .border_color(color)
                .rounded_tl(px(1.5))
                .rounded_tr(px(1.5)),
        )
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left_0()
                .w(px(13.0))
                .h(px(8.0))
                .border_1()
                .border_color(color)
                .rounded(px(1.5)),
        )
}

/// Two overlapping panes (12 x 10), for the "tmux sessions" button (the
/// web's ⧉).
pub(crate) fn tmux_glyph(color: Hsla) -> gpui::Div {
    let pane = |top: f32, left: f32| {
        div()
            .absolute()
            .top(px(top))
            .left(px(left))
            .w(px(8.0))
            .h(px(7.0))
            .border_1()
            .border_color(color)
            .rounded(px(1.5))
    };
    div()
        .relative()
        .w(px(12.0))
        .h(px(10.0))
        .child(pane(0.0, 4.0))
        .child(pane(3.0, 0.0))
}

/// Three rising bars (11 x 10), for the "Open metrics" button and the
/// Metrics tab.
pub(crate) fn metrics_glyph(color: Hsla) -> gpui::Div {
    let bar = |h: f32| div().w(px(2.5)).h(px(h)).rounded(px(0.5)).bg(color);
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_end()
        .gap(px(1.5))
        .w(px(11.0))
        .h(px(10.0))
        .child(bar(4.0))
        .child(bar(7.0))
        .child(bar(10.0))
}

/// The sidebar mark for a host's tunnel: ⇄ while it runs, ⚠ when it is
/// down or a forward could not start.
fn tunnel_glyph(mark: ForwardMark, theme: &Theme) -> Option<AnyElement> {
    let (glyph, color, tip) = match mark {
        ForwardMark::None => return None,
        ForwardMark::Running => ("\u{21c4}", theme.accent, "Tunnel running"),
        ForwardMark::Warning => ("\u{26a0}", theme.warning, "Tunnel has a problem"),
        ForwardMark::Failed => ("\u{26a0}", theme.warning, "Tunnel stopped"),
    };
    Some(
        div()
            .id("tunnel-mark")
            .flex_shrink_0()
            .text_size(px(11.0))
            .text_color(color)
            .tooltip(tooltip(format!("{tip} (status bar: list)")))
            .child(glyph)
            .into_any_element(),
    )
}

/// The host menu after "Open terminal" / "Open files".
fn host_menu_rest(s: &opnterm_skin::Strings) -> Vec<(MenuItem, String)> {
    vec![
        (MenuItem::Edit, "Edit host\u{2026}".into()),
        (MenuItem::Duplicate, "Duplicate\u{2026}".into()),
        (MenuItem::MoveTo, "Move to workspace\u{2026}".into()),
        (MenuItem::NewHost, s.get("new_host", false).into()),
        (
            MenuItem::Rename,
            format!("{}\u{2026}", s.get("rename", false)),
        ),
        (
            MenuItem::Delete,
            format!("{}\u{2026}", s.get("delete", false)),
        ),
        (
            MenuItem::Export,
            format!("{}\u{2026}", s.get("export", false)),
        ),
    ]
}

/// "New workspace" in account `a`: asks for a name, creates it (it syncs).
pub fn new_workspace_dialog(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    a: AccountId,
    cx: &mut App,
) {
    let data = data.clone();
    let view = cx.new(|cx| {
        NameDialog::new(
            "New workspace",
            "Create",
            "",
            move |name, cx| {
                data.update(cx, |d, cx| {
                    let r = d.create_server_workspace(a, &name);
                    cx.notify();
                    r
                })
                .map(|_| ())
                .map_err(|e| e.to_string())
            },
            cx,
        )
    });
    modals.update(cx, |m, cx| m.show(view, cx));
}
