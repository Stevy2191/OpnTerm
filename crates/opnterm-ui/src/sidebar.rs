// SPDX-License-Identifier: GPL-3.0-or-later
//! The host list, drawn in the host drawer (mockup `DesktopHosts.dc.html`):
//! "This Mac" pinned above the filter, host cards with their buttons,
//! folders with a Custom / A–Z toggle, drag and drop, a context menu, and
//! the "New host" footer. It also keeps the title bar's workspace picker.
//! Row building and drop planning live in `opnterm-state` (`build_rows`,
//! `plan_move`).

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, CursorStyle, DragMoveEvent, Entity,
    EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred, div, prelude::*,
    px,
};
use opnterm_core::bulk_edit::BulkEdit;
use opnterm_core::files::{ClickMode, click_selection};
use opnterm_core::hub_target::server_only;
use opnterm_core::ids::{AccountId, FolderId, HostId, WorkspaceId};
use opnterm_core::main_layout::{
    CardHas, DRAWER, HostAction, LOCAL_LABEL, card_actions, fit_actions,
};
use opnterm_core::model::{Folder, Protocol};
use opnterm_core::order::NodeRef;
use opnterm_core::words::THIS_COMPUTER_TITLE;
use opnterm_state::{
    AppData, DropError, DropPlace, DropTarget, ForwardMark, Record, Row, TabKind, TabStatus,
    Workbench, WorkspaceMenuItem, build_rows, drop_place, export_file_name, export_selection,
    menu_pick, new_folder, plan_move, same_account_workspace, shown_workspace, sidebar_views,
    sort_label, subtree, target_workspace, toggled_sort, workspace_groups, workspace_menu,
};
use opnterm_sync::host_shares;

use crate::dialogs::{ConfirmDialog, NameDialog};
use crate::host_editor::HostEditor;
use crate::modal::ModalLayer;
use crate::settings::AppSettings;
use crate::ssh_config_dialog::SshConfigDialog;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::transfer::{ExportDialog, ImportDialog};
use crate::widgets::{ButtonKind, button, checkbox, tooltip};

/// What the window must do for the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarEvent {
    /// Open a tab connected to the host.
    OpenHost(WorkspaceId, HostId),
    /// Open the host in a new pane, right of or below the focused one.
    OpenInSplit(WorkspaceId, HostId, opnterm_state::SplitDir),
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
    /// Open (or reuse) the host's terminal and type a quick action's
    /// command and Enter.
    RunQuick(WorkspaceId, HostId, String),
    /// Open the host's editor (the Dashboard's row menu).
    EditHost(WorkspaceId, HostId),
    /// Open a local terminal tab.
    OpenLocal,
    /// The pin button: keep the drawer open, or let it close by itself.
    TogglePin,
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
    WorkspaceRemoved(Vec<HostId>),
    /// Sign in again to a signed-out server workspace.
    SignInAgain(WorkspaceId),
    /// Show the Discovery tab; Add as host puts new hosts in this
    /// workspace and folder first.
    OpenDiscovery(Option<(WorkspaceId, Option<FolderId>)>),
    /// Show the Nmap page with this address as its target.
    OpenNmap(String),
    /// Show the Credentials tab on this workspace.
    OpenCredentials(WorkspaceId),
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

/// A host card's buttons and the gap between them.
const CARD_BUTTON: f32 = 24.0;
const CARD_BUTTON_GAP: f32 = 4.0;
/// How many hosts "Delete 12 hosts?" names.
const DELETE_NAMES: usize = 8;
/// The host list's side padding inside the drawer.
const LIST_PAD_X: f32 = 8.0;

impl DraggedRow {
    /// The host dragged, if it is one.
    pub(crate) fn host(&self) -> Option<(WorkspaceId, HostId)> {
        match self.node {
            NodeRef::Host(h) => Some((self.workspace, h)),
            NodeRef::Folder(_) => None,
        }
    }
}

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
    /// A host card's More button: only the [`opnterm_core::main_layout::MORE_MENU`] items.
    more: bool,
}

pub struct SidebarView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workbench: Entity<Workbench>,
    search: Entity<TextField>,
    focus: FocusHandle,
    expanded: HashSet<FolderId>,
    known_folders: HashSet<FolderId>,
    /// The account of the open workspace ([`Self::keep_shown`]).
    shown_account: Option<AccountId>,
    selected: Option<(WorkspaceId, NodeRef)>,
    /// Hosts chosen together (Ctrl/Cmd-click, Shift-click or their tick
    /// boxes), all of one workspace; empty: just `selected`.
    chosen: Option<(WorkspaceId, Vec<HostId>)>,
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
    scroll: ScrollHandle,
    /// The selected row was just added or edited: scroll to it.
    show_selected: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for SidebarView {}

impl Focusable for SidebarView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Whether `row` is the one of `node`.
fn is_row(row: &Row, node: NodeRef) -> bool {
    match (row, node) {
        (Row::Host { id, .. }, NodeRef::Host(h)) => *id == h,
        (Row::Folder { id, .. }, NodeRef::Folder(f)) => *id == f,
        _ => false,
    }
}

/// Left padding of a row at `depth` (mockup: 8 px, then 18 px per level).
fn indent(depth: u8) -> Pixels {
    px(8.0 + 18.0 * f32::from(depth))
}

/// How far a host card at `depth` sits in (lines up with folder rows).
fn card_indent(depth: u8) -> Pixels {
    px(18.0 * f32::from(depth))
}

/// How many buttons fit on a host card at `depth` in the drawer (card:
/// 8 px padding and a 1 px border each side).
fn button_room(depth: u8) -> usize {
    let inner = DRAWER - 2.0 * LIST_PAD_X - f32::from(card_indent(depth)) - 18.0;
    ((inner + CARD_BUTTON_GAP) / (CARD_BUTTON + CARD_BUTTON_GAP)).max(0.0) as usize
}

/// A host button's tooltip (the HostButtons board).
pub(crate) fn action_tip(a: HostAction, tunnel_on: bool) -> &'static str {
    match a {
        HostAction::Terminal => "Open a terminal",
        HostAction::Files => "Open files (SFTP)",
        HostAction::Tmux => "tmux sessions",
        HostAction::Metrics => "Open metrics",
        HostAction::Docker => "Docker",
        HostAction::Services => "Services",
        HostAction::Tunnels if tunnel_on => "Stop tunnels",
        HostAction::Tunnels => "Start tunnels",
        HostAction::More => "More: edit, duplicate, move, rename, delete, export",
    }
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
                this.keep_shown(cx);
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
            shown_account: None,
            selected: None,
            chosen: None,
            menu: None,
            scope_menu: false,
            drop_hover: None,
            notice: None,
            tunnels: HashMap::new(),
            metrics_hosts: (None, HashSet::new()),
            scroll: ScrollHandle::new(),
            show_selected: false,
            _subs: subs,
        };
        this.learn_folders(cx);
        this.keep_shown(cx);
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

    /// Whether the search field or the list has the keyboard.
    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
            || self
                .search
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx)
    }

    /// Focuses the search field (⌘K).
    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |f, cx| f.focus(window, cx));
    }

    fn filter(&self, cx: &App) -> String {
        self.search.read(cx).text().to_string()
    }

    /// The workspace that is open: the saved one while it is here, else the
    /// local one (or the first).
    fn shown(&self, cx: &App) -> Option<WorkspaceId> {
        shown_workspace(
            &self.data.read(cx).views(),
            AppSettings::get(cx).sidebar_workspace,
        )
    }

    /// Remembers the account of the open workspace. When that workspace is
    /// gone, the one that took its place is saved, so the dashboard shows it
    /// too and it is still the open one after a restart.
    fn keep_shown(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = AppSettings::get(cx).sidebar_workspace else {
            return;
        };
        let data = self.data.read(cx);
        if data.workspace(saved).is_some() {
            self.shown_account = data.account_of(saved);
            return;
        }
        let views = data.views();
        let next = self
            .shown_account
            .and_then(|a| same_account_workspace(&views, a))
            .or_else(|| shown_workspace(&views, Some(saved)))
            .filter(|w| data.is_unlocked(*w));
        if next.is_some() {
            AppSettings::update(cx, |s| s.sidebar_workspace = next);
        }
    }

    /// Picks the workspace the sidebar shows (remembered across restarts).
    fn set_shown(&mut self, w: WorkspaceId, cx: &mut Context<Self>) {
        self.scope_menu = false;
        if self.selected.is_some_and(|(sw, _)| sw != w) {
            self.selected = None;
            self.chosen = None;
        }
        AppSettings::update(cx, |s| s.sidebar_workspace = Some(w));
        self.keep_shown(cx);
        cx.notify();
    }

    /// Opens host `h` of `w`; with one workspace at a time, a host found by
    /// searching another workspace switches the picker to it.
    fn open_host(&mut self, w: WorkspaceId, h: HostId, cx: &mut Context<Self>) {
        if self.shown(cx) != Some(w) {
            AppSettings::update(cx, |s| s.sidebar_workspace = Some(w));
            self.keep_shown(cx);
        }
        cx.emit(SidebarEvent::OpenHost(w, h));
    }

    /// Opens or closes the account switcher, or the workspace picker with
    /// one workspace at a time (⌘⇧A).
    /// Escape in the host list: closes its menu, else drops the chosen
    /// hosts, else clears the search. False when there was nothing to do.
    pub fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        let took = if self.menu.take().is_some()
            || std::mem::take(&mut self.scope_menu)
            || self.chosen.take().is_some()
        {
            true
        } else {
            let searching = !self.search.read(cx).text().is_empty();
            if searching {
                self.search.update(cx, |f, cx| f.set_text("", cx));
            }
            searching
        };
        cx.notify();
        took
    }

    pub fn toggle_scope_menu(&mut self, cx: &mut Context<Self>) {
        self.scope_menu = !self.scope_menu;
        self.menu = None;
        cx.notify();
    }

    fn rows(&self, cx: &App) -> Vec<(WorkspaceId, Row)> {
        let filter = self.filter(cx);
        let views = sidebar_views(self.data.read(cx).views(), self.shown(cx), &filter);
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
            "escape" if self.chosen.is_some() => self.chosen = None,
            "f2" | "delete" => {
                let Some((w, n)) = self.selected else { return };
                if !self.data.read(cx).can_edit(w) {
                    return;
                }
                let chosen = self.chosen_in(w);
                match (e.keystroke.key.as_str(), chosen.len()) {
                    ("f2", _) => self.rename(w, n, cx),
                    (_, 0) => self.delete(w, n, cx),
                    _ => self.delete_chosen(w, chosen, cx),
                }
            }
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

    /// Selects `node` and makes sure it can be seen: its folders open, the
    /// search cleared, the list scrolled to it.
    fn reveal(&mut self, w: WorkspaceId, node: NodeRef, cx: &mut Context<Self>) {
        if self.shown(cx) != Some(w) {
            self.set_shown(w, cx);
        }
        self.learn_folders(cx);
        if let Some(snap) = self.data.read(cx).snapshot(w) {
            let mut at = match node {
                NodeRef::Host(h) => snap.hosts.iter().find(|x| x.id == h).and_then(|x| x.folder),
                NodeRef::Folder(f) => snap
                    .folders
                    .iter()
                    .find(|x| x.id == f)
                    .and_then(|x| x.parent),
            };
            // `insert` is false for a folder already open, so count instead:
            // a damaged tree with a circle must not loop.
            for _ in 0..snap.folders.len() {
                let Some(f) = at else { break };
                self.expanded.insert(f);
                at = snap
                    .folders
                    .iter()
                    .find(|x| x.id == f)
                    .and_then(|x| x.parent);
            }
        }
        self.selected = Some((w, node));
        self.chosen = None;
        let hidden = !self
            .rows(cx)
            .iter()
            .any(|(rw, r)| *rw == w && is_row(r, node));
        if hidden {
            self.search.update(cx, |f, cx| f.set_text("", cx));
        }
        self.show_selected = true;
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
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            NameDialog::new(
                title,
                "Create",
                "",
                move |name, cx| {
                    let id = data.update(cx, |d, cx| {
                        let Some(snap) = d.snapshot(w) else {
                            return Err("The workspace is locked.".to_string());
                        };
                        let folder = new_folder(snap, w, parent, &name)?;
                        let r = d.save_folder(&folder).map_err(|e| e.to_string());
                        cx.notify();
                        r.map(|()| folder.id)
                    })?;
                    // Selected, so that the next New host goes into it.
                    let _ = this.update(cx, |s, cx| s.reveal(w, NodeRef::Folder(id), cx));
                    Ok(())
                },
                cx,
            )
        });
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

    /// Imports an `.opnterm` file or another app's export into `w`, inside `folder` when given.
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

    /// New host in the current workspace, in the selected folder.
    pub fn new_host_current(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.current_workspace(cx) {
            let folder = self.current_folder(cx);
            self.edit_host(w, None, folder, cx);
        }
    }

    /// Imports `~/.ssh/config` into the current workspace, in the selected
    /// folder (or the selected host's folder).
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
        let done = move |hosts: Vec<HostId>, cx: &mut App| {
            let _ = this.update(cx, |_, cx| cx.emit(SidebarEvent::WorkspaceRemoved(hosts)));
        };
        if server {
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
                        done(hosts.clone(), cx);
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
                        done(hosts.clone(), cx);
                        Ok(())
                    },
                    cx,
                )
            });
            self.modals.update(cx, |m, cx| m.show(view, cx));
        }
    }

    fn edit_host(
        &mut self,
        w: WorkspaceId,
        host: Option<HostId>,
        folder: Option<FolderId>,
        cx: &mut Context<Self>,
    ) {
        if !self.data.read(cx).can_edit(w) {
            return self.set_notice(Some(opnterm_proto::sharing::READ_ONLY.into()), cx);
        }
        let (data, modals) = (self.data.clone(), self.modals.clone());
        let saved = self.when_saved(cx);
        let view = cx.new(|cx| HostEditor::new(data, modals, w, host, folder, cx).on_saved(saved));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// The editor of host `h`, asked for elsewhere in the window.
    pub fn edit(&mut self, w: WorkspaceId, h: HostId, cx: &mut Context<Self>) {
        self.edit_host(w, Some(h), None, cx);
    }

    /// After the host editor saved: the host is selected in the list, and
    /// opened when that was asked for.
    fn when_saved(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(WorkspaceId, HostId, bool, &mut App) + 'static {
        let this = cx.weak_entity();
        move |w, h, connect, cx| {
            let _ = this.update(cx, |s, cx| {
                s.reveal(w, NodeRef::Host(h), cx);
                if connect {
                    s.open_host(w, h, cx);
                }
            });
        }
    }

    /// A click on host `h` with Ctrl/Cmd or Shift held, or on its tick box.
    fn choose(&mut self, w: WorkspaceId, h: HostId, mode: ClickMode, cx: &mut Context<Self>) {
        let order: Vec<String> = self
            .rows(cx)
            .into_iter()
            .filter_map(|(rw, r)| match r {
                Row::Host { id, .. } if rw == w => Some(id.0.to_string()),
                _ => None,
            })
            .collect();
        // The host clicked before is the first one chosen.
        let before = match self.selected {
            Some((sw, NodeRef::Host(s))) if sw == w => Some(s),
            _ => None,
        };
        let mut chosen = self.chosen_in(w);
        if chosen.is_empty() && mode == ClickMode::Toggle {
            chosen.extend(before.filter(|b| *b != h));
        }
        let names: Vec<String> = chosen.iter().map(|h| h.0.to_string()).collect();
        let anchor = before.map(|b| b.0.to_string());
        let (now, _) = click_selection(&names, anchor.as_deref(), &order, &h.0.to_string(), mode);
        let now: Vec<HostId> = now
            .iter()
            .filter_map(|n| uuid::Uuid::parse_str(n).ok().map(HostId))
            .collect();
        // Shift-click keeps where it started.
        if mode != ClickMode::Range || before.is_none() {
            self.selected = Some((w, NodeRef::Host(h)));
        }
        self.chosen = (!now.is_empty()).then_some((w, now));
        self.menu = None;
        cx.notify();
    }

    /// The hosts of `w` chosen together that are still there.
    fn chosen_in(&self, w: WorkspaceId) -> Vec<HostId> {
        match &self.chosen {
            Some((cw, hosts)) if *cw == w => hosts.clone(),
            _ => Vec::new(),
        }
    }

    /// Edit on `host`: with others chosen, all of them together.
    fn edit_chosen(&mut self, w: WorkspaceId, hosts: Vec<HostId>, cx: &mut Context<Self>) {
        match hosts[..] {
            [] => {}
            [one] => self.edit_host(w, Some(one), None, cx),
            _ => HostEditor::show_many(self.data.clone(), self.modals.clone(), w, hosts, cx),
        }
    }

    /// "Move to workspace..." for the hosts chosen together.
    fn move_chosen(&mut self, w: WorkspaceId, hosts: Vec<HostId>, cx: &mut Context<Self>) {
        let what = format!("{} hosts", hosts.len());
        let selection = opnterm_core::export::Selection {
            folders: vec![],
            hosts,
        };
        let data = self.data.clone();
        let view = cx.new(|cx| crate::move_dialog::MoveDialog::new(data, w, selection, &what, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// "Delete 3 hosts…": asks once for all the hosts chosen together.
    fn delete_chosen(&mut self, w: WorkspaceId, hosts: Vec<HostId>, cx: &mut Context<Self>) {
        if let [one] = hosts[..] {
            return self.delete(w, NodeRef::Host(one), cx);
        }
        let mut names: Vec<String> = hosts
            .iter()
            .filter_map(|h| self.node_name(w, NodeRef::Host(*h), cx))
            .collect();
        if names.is_empty() {
            return;
        }
        let title = format!("Delete {}?", opnterm_state::hosts_text(names.len()));
        let rest = names.len().saturating_sub(DELETE_NAMES);
        names.truncate(DELETE_NAMES);
        let mut list = names.join(", ");
        if rest > 0 {
            list.push_str(&format!(" and {rest} more"));
        }
        let body = format!("{list}. This cannot be undone.");
        let action = Theme::get(cx).strings.get("delete", false).to_string();
        let (data, this) = (self.data.clone(), cx.weak_entity());
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                action,
                move |cx| {
                    data.update(cx, |d, cx| {
                        // One deleted elsewhere meanwhile is not an error.
                        let there: Vec<HostId> = d
                            .snapshot(w)
                            .map(|s| s.hosts.iter().map(|h| h.id).collect())
                            .unwrap_or_default();
                        let r = hosts
                            .iter()
                            .filter(|h| there.contains(h))
                            .try_for_each(|h| d.delete(w, h.0));
                        cx.notify();
                        r.map_err(|e| e.to_string())
                    })?;
                    let _ = this.update(cx, |s, cx| {
                        s.chosen = None;
                        s.selected = None;
                        cx.notify();
                    });
                    Ok(())
                },
                cx,
            )
        });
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
        HostEditor::show_folder(self.data.clone(), self.modals.clone(), w, f, cx);
    }

    /// Credentials of the current workspace (the rail's Credentials).
    /// With none unlocked, asks to unlock the shown one first.
    pub fn credentials_current(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.current_workspace(cx) {
            self.credentials(w, cx);
        } else if let Some(w) = self.shown(cx) {
            cx.emit(SidebarEvent::Unlock(w));
        }
    }

    fn credentials(&mut self, w: WorkspaceId, cx: &mut Context<Self>) {
        cx.emit(SidebarEvent::OpenCredentials(w));
    }

    /// The workspace "New host" and "Credentials" act on: the selection's,
    /// else the one the picker shows (one workspace at a time), else the
    /// first unlocked one.
    pub fn current_workspace(&self, cx: &App) -> Option<WorkspaceId> {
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
    /// host, the two imports and Scan network as buttons.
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
                "start-import",
                "Import from another app\u{2026}",
                MenuItem::Import,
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
            (MenuItem::SplitRight, MenuTarget::Node(w, NodeRef::Host(h))) => cx.emit(
                SidebarEvent::OpenInSplit(w, h, opnterm_state::SplitDir::Horizontal),
            ),
            (MenuItem::SplitDown, MenuTarget::Node(w, NodeRef::Host(h))) => cx.emit(
                SidebarEvent::OpenInSplit(w, h, opnterm_state::SplitDir::Vertical),
            ),
            (MenuItem::OpenFiles, MenuTarget::Node(w, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::OpenFiles(w, h))
            }
            (MenuItem::Nmap, target) => {
                if let Some(address) = self.menu_address(target, cx) {
                    cx.emit(SidebarEvent::OpenNmap(address));
                }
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
            (MenuItem::SaveConfig, MenuTarget::Node(w, NodeRef::Host(h))) => {
                crate::save_config::save_host(&self.data, &self.modals, w, h, cx)
            }
            (MenuItem::SaveConfig, MenuTarget::Node(w, NodeRef::Folder(f))) => {
                crate::save_config::save_folder(&self.data, &self.modals, w, f, cx)
            }
            (MenuItem::StopTunnels, MenuTarget::Node(_, NodeRef::Host(h))) => {
                cx.emit(SidebarEvent::StopTunnels(h))
            }
            (MenuItem::Edit, MenuTarget::Node(w, NodeRef::Host(h))) => {
                self.edit_host(w, Some(h), None, cx)
            }
            (MenuItem::Select, MenuTarget::Node(w, NodeRef::Host(h))) => {
                self.selected = None;
                self.choose(w, h, ClickMode::Toggle, cx)
            }
            (MenuItem::EditChosen, MenuTarget::Node(w, _)) => {
                self.edit_chosen(w, self.chosen_in(w), cx)
            }
            (MenuItem::MoveChosen, MenuTarget::Node(w, _)) => {
                self.move_chosen(w, self.chosen_in(w), cx)
            }
            (MenuItem::DeleteChosen, MenuTarget::Node(w, _)) => {
                self.delete_chosen(w, self.chosen_in(w), cx)
            }
            (MenuItem::Duplicate, MenuTarget::Node(w, NodeRef::Host(h))) => {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                let saved = self.when_saved(cx);
                let view =
                    cx.new(|cx| HostEditor::duplicate(data, modals, w, h, cx).on_saved(saved));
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
            (MenuItem::Members, MenuTarget::Workspace(w)) => {
                crate::members::show_members(&self.data, &self.modals, w, cx)
            }
            (MenuItem::ShareHost, MenuTarget::Node(w, NodeRef::Host(h))) => {
                crate::host_shares::show_host_shares(&self.data, &self.modals, w, h, cx)
            }
            (MenuItem::LeaveHost, MenuTarget::Node(w, NodeRef::Host(h))) => {
                crate::host_shares::ask_leave_host(&self.data, &self.modals, w, h, cx)
            }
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
            more: false,
        });
        cx.stop_propagation();
        cx.notify();
    }

    /// A host card's More button: Edit, Duplicate, Move to workspace, New
    /// host, Rename, Delete, Export ([`opnterm_core::main_layout::MORE_MENU`]).
    fn open_more_menu(
        &mut self,
        w: WorkspaceId,
        h: HostId,
        e: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(MenuTarget::Node(w, NodeRef::Host(h)), e, cx);
        if let Some(m) = &mut self.menu {
            m.more = true;
        }
    }

    /// What a host card's button does: the same as the matching menu item.
    fn host_action(
        &mut self,
        w: WorkspaceId,
        h: HostId,
        action: HostAction,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some((w, NodeRef::Host(h)));
        self.menu = None;
        match action {
            HostAction::Terminal => self.open_host(w, h, cx),
            HostAction::Files => cx.emit(SidebarEvent::OpenFiles(w, h)),
            HostAction::Tmux => cx.emit(SidebarEvent::OpenTmux(w, h)),
            HostAction::Metrics => cx.emit(SidebarEvent::OpenMetrics(w, h)),
            HostAction::Docker => cx.emit(SidebarEvent::OpenDocker(w, h)),
            HostAction::Services => cx.emit(SidebarEvent::OpenServices(w, h)),
            HostAction::Tunnels => {
                if self.tunnels.get(&h).is_some_and(|t| t.active) {
                    cx.emit(SidebarEvent::StopTunnels(h))
                } else {
                    cx.emit(SidebarEvent::StartTunnels(w, h))
                }
            }
            // Opened on mouse down, where its position is known.
            HostAction::More => {}
        }
        cx.notify();
    }

    /// The buttons a host's card shows ([`card_actions`]): its protocol's,
    /// as its Features switches and what it has allow.
    fn card_actions(
        &self,
        w: WorkspaceId,
        h: HostId,
        protocol: Protocol,
        cx: &App,
    ) -> Vec<HostAction> {
        let data = self.data.read(cx);
        let Some(host) = data
            .snapshot(w)
            .and_then(|s| s.hosts.iter().find(|x| x.id == h))
        else {
            return Vec::new();
        };
        let has = CardHas {
            forwards: !host.settings.forwards.is_empty(),
            tunnel_running: self.tunnels.get(&h).is_some_and(|t| t.active),
            metrics: self.metrics_hosts.1.contains(&h),
        };
        card_actions(protocol, &host.settings.about.features, has)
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
                    .h(px(32.0))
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
                    .child(crate::icons::icon(
                        if *expanded {
                            crate::icons::menu::CHEVRON_DOWN
                        } else {
                            crate::icons::menu::CHEVRON_RIGHT
                        },
                        16.0,
                        theme.text,
                    ))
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
                    // A click anywhere on the row selects it and opens or
                    // closes it. The second click of a double click does
                    // nothing, or it would undo the first.
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        this.selected = Some((w, node));
                        this.chosen = None;
                        this.menu = None;
                        if e.click_count() < 2 {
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
                let chosen = self.chosen_in(w);
                let ticked = chosen.contains(&hid);
                let selected = if chosen.is_empty() {
                    self.selected == Some((w, node))
                } else {
                    ticked
                };
                let place = match hover {
                    Some((hw, DropTarget::Node(n, p))) if hw == w && n == node => Some(p),
                    _ => None,
                };
                let status = self.host_status(hid, cx);
                let actions = fit_actions(
                    self.card_actions(w, hid, *protocol, cx),
                    button_room(*depth),
                );
                let tunnel_on = self.tunnels.get(&hid).is_some_and(|t| t.active);
                // On the left: its icon or colour (#103), else its tabs'
                // state; the state goes on the right when both show.
                let (lead, trail) = match (mark, status) {
                    (Some(m), s) => (m.into_any_element(), s),
                    (None, s) => (
                        crate::chrome::status_dot(s.unwrap_or(theme.border), 7.0, theme)
                            .into_any_element(),
                        None,
                    ),
                };
                let row = div()
                    .id(("host", index))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .ml(card_indent(*depth))
                    .p(px(8.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if selected { theme.accent } else { theme.border })
                    .text_color(theme.text)
                    .cursor(CursorStyle::PointingHand)
                    .when(selected, |d| d.bg(theme.accent_soft))
                    .when(!selected, |d| d.hover(|s| s.bg(theme.bg_input)))
                    // The full name and address when they do not fit.
                    // Not while a menu is open: it would cover the menu.
                    .when(self.menu.is_none(), |d| {
                        d.tooltip(tooltip(format!("{name}\n{address}")))
                    })
                    // The name on its own line, then where the host points
                    // and its protocol; the buttons underneath, so long
                    // names get the card's whole width.
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(8.0))
                            .when(!chosen.is_empty(), |d| {
                                d.child(
                                    checkbox(("host-tick", index), ticked, true, div(), theme)
                                        .flex_shrink_0()
                                        .mt(px(1.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.choose(w, hid, ClickMode::Toggle, cx)
                                        })),
                                )
                            })
                            .child(div().flex_shrink_0().mt(px(4.0)).child(lead))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(div().min_w_0().truncate().child(name.clone())),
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
                                                    .child(format!(
                                                        "{address} \u{b7} {}",
                                                        protocol_label(*protocol)
                                                    )),
                                            )
                                            .child(tags),
                                    ),
                            )
                            .children(
                                self.tunnels
                                    .get(&hid)
                                    .and_then(|t| tunnel_glyph(t.mark, theme)),
                            )
                            .children(
                                trail.map(|c| crate::chrome::status_dot(c, 7.0, theme).mt(px(4.0))),
                            ),
                    )
                    // Too narrow for every button (deep in folders): Terminal
                    // and More stay; the context menu still has them all.
                    .when(!actions.is_empty(), |d| {
                        d.child(self.host_buttons(index, w, hid, &actions, tunnel_on, theme, cx))
                    })
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        let keys = e.modifiers();
                        if keys.shift {
                            return this.choose(w, hid, ClickMode::Range, cx);
                        }
                        if keys.secondary(cx) {
                            return this.choose(w, hid, ClickMode::Toggle, cx);
                        }
                        this.chosen = None;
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

    /// A host card's button row, in [`HostAction::ORDER`]. Tunnels turns
    /// green while they run.
    #[allow(clippy::too_many_arguments)]
    fn host_buttons(
        &self,
        index: usize,
        w: WorkspaceId,
        hid: HostId,
        actions: &[HostAction],
        tunnel_on: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut row = div().flex().flex_row().gap(px(CARD_BUTTON_GAP));
        for (k, &a) in actions.iter().enumerate() {
            let on = a == HostAction::Tunnels && tunnel_on;
            let b = div()
                .id(("host-button", index * HostAction::ORDER.len() + k))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(CARD_BUTTON))
                .rounded(px(6.0))
                .border_1()
                .border_color(if on { theme.success } else { theme.border })
                .bg(theme.bg)
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(theme.bg_input))
                .when(self.menu.is_none(), |d| {
                    d.tooltip(tooltip(action_tip(a, on)))
                })
                .child(crate::icons::icon(
                    crate::icons::host_action(a),
                    14.0,
                    if on { theme.success } else { theme.text },
                ));
            // Mouse down here neither selects nor drags the card.
            row = row.child(if a == HostAction::More {
                b.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e, _, cx| this.open_more_menu(w, hid, e, cx)),
                )
            } else {
                b.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.host_action(w, hid, a, cx)
                    }))
            });
        }
        row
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
            cx.set_global(match item.node {
                NodeRef::Host(_) => crate::tabs::TabDrag::Host,
                NodeRef::Folder(_) => crate::tabs::TabDrag::None,
            });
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
    /// and "Sign in" while signed out, with a line on why its hosts still show.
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
        let signed_out = status == Some(opnterm_state::ServerStatus::SignedOut);
        let note = crate::sync_runner::SyncRunner::hand_over_note(account, cx);
        let header = div()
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
            .when(signed_out, |d| {
                d.child(
                    div()
                        .id(("acct-sign-in", index))
                        .flex_shrink_0()
                        .text_color(theme.accent)
                        .cursor(CursorStyle::PointingHand)
                        .child("Sign in")
                        .tooltip(tooltip("Sign in to the server again"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(SidebarEvent::SignInAgain(first))
                        })),
                )
            });
        div()
            .flex()
            .flex_col()
            .child(header)
            .when(signed_out, |d| {
                d.child(
                    div()
                        .px(px(8.0))
                        .pb(px(4.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(opnterm_state::signed_out_note()),
                )
            })
            // Not handed to the server yet (#131).
            .children(note.map(|(note, _)| {
                div()
                    .px(px(8.0))
                    .pb(px(4.0))
                    .text_size(px(11.0))
                    .text_color(theme.warning)
                    .child(note)
            }))
            .into_any_element()
    }

    /// The workspace picker on the left of the title bar (#101, one
    /// workspace at a time): "<name> \u{25be}"; a click (or \u{21e7}\u{2318}A)
    /// opens the switcher: the workspaces ([`workspace_menu`]), then
    /// "+ New workspace" and "Manage...". The window draws it; its state
    /// lives here.
    pub fn workspace_picker(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let views = self.data.read(cx).views();
        let shown = self.shown(cx);
        let groups = workspace_groups(&views);
        // Where each workspace lives, for the switcher's second line.
        let place = |id: WorkspaceId| {
            groups
                .iter()
                .find(|g| g.workspaces.iter().any(|(w, _)| *w == id))
                .map(|g| g.title.clone())
                .unwrap_or_default()
        };
        let name_of = |id: WorkspaceId| {
            views
                .iter()
                .find(|v| v.workspace.id == id)
                .map(|v| v.workspace.name.clone())
        };
        let label = shown
            .and_then(name_of)
            .unwrap_or_else(|| "No workspace".to_string());
        let mut root = div().relative().flex_shrink_0().child(
            div()
                .id("workspace-picker")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .h(px(28.0))
                .max_w(px(260.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .text_color(theme.text)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(theme.bg_input))
                .tooltip(tooltip(if cfg!(target_os = "macos") {
                    "Switch workspace (\u{21e7}\u{2318}A)"
                } else {
                    "Switch workspace (Ctrl+Shift+A)"
                }))
                .child(div().min_w_0().truncate().child(label))
                .child(div().text_color(theme.text_muted).child("\u{25be}"))
                // Not a drag of the window.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_scope_menu(cx)
                })),
        );
        if self.scope_menu {
            let mut list = div()
                .id("workspace-menu")
                .occlude()
                .flex()
                .flex_col()
                .w(px(300.0))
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
                .font_weight(gpui::FontWeight::NORMAL)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.scope_menu = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .px(px(10.0))
                        .pt(px(6.0))
                        .pb(px(4.0))
                        .text_size(px(10.0))
                        .text_color(theme.text_muted)
                        .child("SWITCH WORKSPACE"),
                );
            let entry = |i: usize| {
                div()
                    .id(("workspace-item", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.accent_soft))
            };
            let mut divided = false;
            for (i, item) in workspace_menu(&views).into_iter().enumerate() {
                let pick = menu_pick(&views, &item);
                if let Some(p) = pick {
                    let id = p.workspace;
                    let open = Some(id) == shown;
                    let second = match item {
                        WorkspaceMenuItem::Local => format!("{THIS_COMPUTER_TITLE} only"),
                        _ => place(id),
                    };
                    let state = if p.unlock {
                        "locked"
                    } else if open {
                        "open \u{2713}"
                    } else {
                        ""
                    };
                    list = list.child(
                        entry(i)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .when(open, |d| {
                                                d.font_weight(gpui::FontWeight::SEMIBOLD)
                                            })
                                            .child(name_of(id).unwrap_or_default()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .child(second),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .text_color(if open { theme.accent } else { theme.text_muted })
                                    .child(state),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_shown(id, cx);
                                // Locked: ask to unlock it, once (the window
                                // keeps a second request from asking again).
                                if p.unlock {
                                    cx.emit(SidebarEvent::Unlock(id));
                                }
                            })),
                    );
                    continue;
                }
                if !divided {
                    divided = true;
                    list = list.child(div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(theme.border));
                }
                let (text, manage) = match item {
                    WorkspaceMenuItem::Manage => ("Manage workspaces and accounts\u{2026}", true),
                    _ => ("+ New workspace", false),
                };
                list = list.child(entry(i).child(text).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.scope_menu = false;
                        cx.notify();
                        if manage {
                            window.dispatch_action(Box::new(crate::ManageWorkspaces), cx);
                        } else {
                            cx.emit(SidebarEvent::AddWorkspace);
                        }
                    },
                )));
            }
            root = root.child(
                div()
                    .absolute()
                    .top(px(32.0))
                    .left_0()
                    .child(deferred(anchored().snap_to_window().child(list)).with_priority(1)),
            );
        }
        root.into_any_element()
    }

    /// The address of the host a menu is on; `None` for a serial line.
    fn menu_address(&self, target: MenuTarget, cx: &App) -> Option<String> {
        let MenuTarget::Node(w, NodeRef::Host(id)) = target else {
            return None;
        };
        let snap = self.data.read(cx).snapshot(w)?;
        let h = snap.hosts.iter().find(|h| h.id == id)?;
        let address = h.address.trim();
        (h.protocol != Protocol::Serial && !address.is_empty()).then(|| address.to_string())
    }

    /// `items` without what does not go for workspace `w`: Members and
    /// sharing a host for a Local one, what no device can do with a host
    /// someone else shared, what the person's role can't do in a shared one, and
    /// deleting that, which Members has.
    fn allowed(
        &self,
        w: WorkspaceId,
        items: Vec<(MenuItem, String)>,
        cx: &App,
    ) -> Vec<(MenuItem, String)> {
        let d = self.data.read(cx);
        let server = d.account_of(w).is_some();
        let shared = d.shared_mark(w).is_some();
        let edit = d.can_edit(w);
        let manage = server && d.role(w).can_manage();
        let guest = server_only(w);
        items
            .into_iter()
            .filter(|(i, _)| match i {
                MenuItem::Members => server && !guest,
                MenuItem::ShareHost => manage,
                MenuItem::LeaveHost => guest,
                MenuItem::RunScript | MenuItem::SaveConfig | MenuItem::Export => !guest,
                MenuItem::ExportWorkspace => !guest,
                MenuItem::DeleteWorkspace => !shared,
                i => edit || !i.edits(),
            })
            .collect()
    }

    fn render_menu(&self, menu: &ContextMenu, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = &theme.strings;
        let word = |key: &str| s.get(key, false).to_string();
        let more = |key: &str| format!("{}\u{2026}", s.get(key, false));
        let target = menu.target;
        let items: Vec<(MenuItem, String)> = match target {
            MenuTarget::Workspace(_) => vec![
                (MenuItem::NewHost, word("new_host")),
                (MenuItem::NewFolder, word("new_folder")),
                LINE,
                (MenuItem::Import, more("import")),
                (
                    MenuItem::ImportSshConfig,
                    "Import SSH config\u{2026}".into(),
                ),
                (MenuItem::ScanNetwork, "Scan network\u{2026}".into()),
                LINE,
                (MenuItem::Credentials, more("credentials")),
                (MenuItem::Members, "Members\u{2026}".into()),
                (MenuItem::ExportWorkspace, "Export workspace\u{2026}".into()),
                (MenuItem::RenameWorkspace, "Rename workspace\u{2026}".into()),
                (MenuItem::AddWorkspace, "Add workspace\u{2026}".into()),
                LINE,
                (MenuItem::DeleteWorkspace, "Delete workspace\u{2026}".into()),
            ],
            MenuTarget::Node(_, NodeRef::Folder(_)) => vec![
                (MenuItem::NewHost, word("new_host")),
                (MenuItem::NewFolder, word("new_folder")),
                LINE,
                (MenuItem::RunScript, "Run script\u{2026}".into()),
                (MenuItem::SaveConfig, "Save configs\u{2026}".into()),
                LINE,
                (MenuItem::FolderSettings, more("folder_settings")),
                (MenuItem::Rename, more("rename")),
                (MenuItem::MoveTo, "Move to workspace\u{2026}".into()),
                (MenuItem::Export, more("export")),
                LINE,
                (MenuItem::Import, more("import")),
                (
                    MenuItem::ImportSshConfig,
                    "Import SSH config\u{2026}".into(),
                ),
                (MenuItem::ScanNetwork, "Scan network\u{2026}".into()),
                LINE,
                (MenuItem::Delete, more("delete")),
            ],
            MenuTarget::Node(w, NodeRef::Host(h))
                if !menu.more && self.chosen_in(w).len() > 1 && self.chosen_in(w).contains(&h) =>
            {
                let n = self.chosen_in(w).len();
                vec![
                    (
                        MenuItem::EditChosen,
                        format!("{}\u{2026}", BulkEdit::title(n)),
                    ),
                    (
                        MenuItem::MoveChosen,
                        format!("Move {n} hosts to workspace\u{2026}"),
                    ),
                    LINE,
                    (MenuItem::DeleteChosen, format!("Delete {n} hosts\u{2026}")),
                ]
            }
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
                let mut items = Vec::new();
                // The card's More button leaves out what the card's other
                // buttons do.
                if !menu.more {
                    items.push((MenuItem::Connect, "Open terminal".to_string()));
                    let wb = self.workbench.read(cx);
                    if wb.has_room(wb.focused(), opnterm_state::SplitDir::Horizontal) {
                        items.push((MenuItem::SplitRight, "Open in split: right".to_string()));
                    }
                    if wb.has_room(wb.focused(), opnterm_state::SplitDir::Vertical) {
                        items.push((MenuItem::SplitDown, "Open in split: below".to_string()));
                    }
                    items.push(LINE);
                    if ssh {
                        items.push((MenuItem::OpenFiles, "Files".to_string()));
                        items.push((MenuItem::OpenTmux, "tmux sessions".to_string()));
                    }
                    if ssh && services {
                        items.push((MenuItem::OpenServices, "Services".to_string()));
                    }
                    if ssh && docker {
                        items.push((MenuItem::OpenDocker, "Docker".to_string()));
                    }
                    if self.metrics_hosts.1.contains(&h) {
                        items.push((MenuItem::OpenMetrics, "Metrics".to_string()));
                    }
                    if self.tunnels.get(&h).is_some_and(|t| t.active) {
                        items.push((MenuItem::StopTunnels, "Stop tunnels".to_string()));
                    } else if ssh && forwards {
                        items.push((MenuItem::StartTunnels, "Start tunnels".to_string()));
                    }
                    items.push(LINE);
                    if ssh || telnet {
                        items.push((MenuItem::RunScript, "Run script\u{2026}".to_string()));
                    }
                }
                if crate::save_config::offered(self.data.read(cx), w, h) {
                    items.push((MenuItem::SaveConfig, "Save config".to_string()));
                }
                if self.menu_address(target, cx).is_some() {
                    items.push((MenuItem::Nmap, "Scan with nmap".to_string()));
                }
                items.push(LINE);
                items.extend(host_menu_rest(s));
                items
            }
        };
        let w = match target {
            MenuTarget::Workspace(w) | MenuTarget::Node(w, _) => w,
        };
        let items = tidy_lines(self.allowed(w, items, cx));
        let mut list = div()
            .id("context-menu")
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
                this.menu = None;
                cx.notify();
            }));
        for (i, (item, label)) in items.into_iter().enumerate() {
            if item == MenuItem::Line {
                list = list.child(
                    div()
                        .h(px(1.0))
                        .mx(px(6.0))
                        .my(px(4.0))
                        .flex_shrink_0()
                        .bg(theme.border),
                );
                continue;
            }
            let danger = matches!(
                item,
                MenuItem::Delete | MenuItem::DeleteChosen | MenuItem::DeleteWorkspace
            );
            list = list.child(
                div()
                    .id(("menu-item", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(5.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.accent_soft))
                    .when(danger, |d| d.text_color(theme.danger))
                    .child(crate::icons::icon(
                        item.icon(),
                        14.0,
                        if danger {
                            theme.danger
                        } else {
                            theme.text_muted
                        },
                    ))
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
    /// Not an item: the line between two groups.
    Line,
    NewFolder,
    NewHost,
    Connect,
    SplitRight,
    SplitDown,
    OpenFiles,
    OpenTmux,
    OpenServices,
    OpenDocker,
    OpenMetrics,
    /// "Run script…" (#19) on a host or a folder's hosts.
    RunScript,
    /// "Save config" (#161) on a switch, or on a folder's.
    SaveConfig,
    /// "Scan with nmap": the Nmap page on the host's address.
    Nmap,
    StartTunnels,
    StopTunnels,
    Edit,
    /// "Select": shows the tick boxes, with this host ticked.
    Select,
    /// "Edit 3 hosts", "Move 3 hosts" and "Delete 3 hosts" on one of
    /// several chosen.
    EditChosen,
    MoveChosen,
    DeleteChosen,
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
    /// "Members…" of a server workspace (#131).
    Members,
    /// "Share host…" on a host of one, and its end on a host someone else
    /// shared.
    ShareHost,
    LeaveHost,
    AddWorkspace,
    RenameWorkspace,
    DeleteWorkspace,
}

/// The line between two groups of a menu.
const LINE: (MenuItem, String) = (MenuItem::Line, String::new());

/// `items` without a line at an end or two together, which is what is left
/// of a group nothing in it goes for.
fn tidy_lines(mut items: Vec<(MenuItem, String)>) -> Vec<(MenuItem, String)> {
    let line = |i: &(MenuItem, String)| i.0 == MenuItem::Line;
    items.dedup_by(|a, b| line(a) && line(b));
    items.pop_if(|i| line(i));
    if items.first().is_some_and(line) {
        items.remove(0);
    }
    items
}

impl MenuItem {
    fn icon(self) -> &'static [u8] {
        use crate::icons::{host_action, layout_preset, menu, rail_item};
        use opnterm_core::main_layout::RailItem;
        use opnterm_core::tabs::LayoutPreset;
        match self {
            MenuItem::Connect => host_action(HostAction::Terminal),
            MenuItem::SplitRight => layout_preset(LayoutPreset::SideBySide),
            MenuItem::SplitDown => layout_preset(LayoutPreset::Stacked),
            MenuItem::OpenFiles => host_action(HostAction::Files),
            MenuItem::OpenTmux => host_action(HostAction::Tmux),
            MenuItem::OpenServices => host_action(HostAction::Services),
            MenuItem::OpenDocker => host_action(HostAction::Docker),
            MenuItem::OpenMetrics => host_action(HostAction::Metrics),
            MenuItem::StartTunnels | MenuItem::StopTunnels => host_action(HostAction::Tunnels),
            MenuItem::RunScript => menu::SCRIPT,
            MenuItem::SaveConfig => menu::CONFIG,
            MenuItem::Nmap => rail_item(RailItem::Nmap),
            MenuItem::Edit | MenuItem::EditChosen => menu::EDIT,
            MenuItem::Rename | MenuItem::RenameWorkspace => menu::RENAME,
            MenuItem::Duplicate => menu::DUPLICATE,
            MenuItem::Select => menu::SELECT,
            MenuItem::MoveTo | MenuItem::MoveChosen => menu::MOVE,
            MenuItem::Export | MenuItem::ExportWorkspace => menu::EXPORT,
            MenuItem::Import | MenuItem::ImportSshConfig => menu::IMPORT,
            MenuItem::Delete | MenuItem::DeleteChosen | MenuItem::DeleteWorkspace => menu::DELETE,
            MenuItem::NewHost => menu::NEW_HOST,
            MenuItem::NewFolder => menu::NEW_FOLDER,
            MenuItem::FolderSettings => rail_item(RailItem::Settings),
            MenuItem::ScanNetwork => rail_item(RailItem::Discovery),
            MenuItem::Credentials => rail_item(RailItem::Credentials),
            MenuItem::Members | MenuItem::ShareHost => menu::SHARE,
            MenuItem::LeaveHost => menu::LEAVE,
            MenuItem::AddWorkspace | MenuItem::Line => menu::PLUS,
        }
    }

    /// Whether it changes the workspace.
    fn edits(self) -> bool {
        matches!(
            self,
            MenuItem::NewFolder
                | MenuItem::NewHost
                | MenuItem::Edit
                | MenuItem::Select
                | MenuItem::EditChosen
                | MenuItem::MoveChosen
                | MenuItem::DeleteChosen
                | MenuItem::Duplicate
                | MenuItem::MoveTo
                | MenuItem::Rename
                | MenuItem::Delete
                | MenuItem::FolderSettings
                | MenuItem::Import
                | MenuItem::ScanNetwork
                | MenuItem::ImportSshConfig
                | MenuItem::RenameWorkspace
                | MenuItem::DeleteWorkspace
        )
    }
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
            .track_scroll(&self.scroll)
            .px(px(LIST_PAD_X))
            .py(px(4.0))
            .gap(px(4.0))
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

        // Its place among the list's children, counted as they are added.
        let mut at = 0;
        // Quick connect: the search reads as an address.
        if let Some(t) = opnterm_core::quick::parse(&self.filter(cx))
            .filter(|_| self.current_workspace(cx).is_some())
        {
            at += 1;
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

        for (i, (w, row)) in rows.iter().enumerate() {
            if self.show_selected
                && self
                    .selected
                    .is_some_and(|(sw, n)| sw == *w && is_row(row, n))
            {
                self.show_selected = false;
                self.scroll.scroll_to_item(at);
            }
            at += 1;
            list = list.child(self.render_row(i, *w, row, drag_enabled, &theme, cx));
            let empty = self
                .data
                .read(cx)
                .snapshot(*w)
                .is_some_and(|s| s.hosts.is_empty() && s.folders.is_empty());
            if drag_enabled && empty && matches!(row, Row::WorkspaceHeader { .. }) {
                at += 1;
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
                            .child("No hosts yet."),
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
        let new_host = theme.strings.get("new_host", false).to_string();
        // Credentials and Settings are on the icon rail.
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
            .children(self.chosen.clone().map(|(w, hosts)| {
                let n = hosts.len();
                let moved = hosts.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .pt(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(format!("{n} selected"))
                            .child(
                                div()
                                    .id("chosen-clear")
                                    .text_color(theme.accent)
                                    .cursor(CursorStyle::PointingHand)
                                    .child("Clear")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.chosen = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(
                                button(
                                    "chosen-edit",
                                    "Edit\u{2026}",
                                    ButtonKind::Secondary,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.edit_chosen(w, hosts.clone(), cx),
                                )),
                            )
                            .child(
                                button(
                                    "chosen-move",
                                    "Move to workspace\u{2026}",
                                    ButtonKind::Secondary,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.move_chosen(w, moved.clone(), cx),
                                )),
                            ),
                    )
            }))
            .child(
                div().flex().flex_row().px(px(12.0)).py(px(10.0)).child(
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
                ),
            );
        // This Mac, the local shell: pinned above the filter, in no
        // workspace.
        let this_mac = div()
            .id("this-mac")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(7.0))
            .rounded(px(7.0))
            .border_b_1()
            .border_color(theme.border)
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(theme.bg_input))
            .tooltip(tooltip("Open a local shell (double-click)"))
            .child(
                div()
                    .font_family(theme.mono_font.clone())
                    .text_color(theme.accent)
                    .child(">_"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(THIS_COMPUTER_TITLE),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(LOCAL_LABEL),
            )
            .on_click(cx.listener(|_, e: &ClickEvent, _, cx| {
                if e.click_count() >= 2 {
                    cx.emit(SidebarEvent::OpenLocal);
                }
            }));

        let pinned = AppSettings::get(cx).hosts_pinned;
        let pin = div()
            .id("hosts-pin")
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(px(24.0))
            .rounded(px(6.0))
            .cursor(CursorStyle::PointingHand)
            .when(pinned, |d| d.bg(theme.accent_soft))
            .when(!pinned, |d| d.hover(|s| s.bg(theme.bg_input)))
            .tooltip(tooltip(if pinned {
                "Stop keeping this panel open"
            } else {
                "Keep this panel open"
            }))
            .child(crate::icons::icon(
                crate::icons::PIN,
                15.0,
                if pinned {
                    theme.accent
                } else {
                    theme.text_muted
                },
            ))
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::TogglePin);
            }));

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
                    .px(px(10.0))
                    .pt(px(12.0))
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .pl(px(2.0))
                            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Hosts"))
                            .child(pin),
                    )
                    .child(this_mac)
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

/// The host menu's last groups: changing the host, then deleting it. New
/// host is not here: it is the button under the list, on its header's
/// **+** and on folders.
fn host_menu_rest(s: &opnterm_skin::Strings) -> Vec<(MenuItem, String)> {
    let more = |key: &str| format!("{}\u{2026}", s.get(key, false));
    vec![
        (MenuItem::Edit, "Edit host\u{2026}".into()),
        (MenuItem::Rename, more("rename")),
        (MenuItem::Duplicate, "Duplicate\u{2026}".into()),
        (MenuItem::Select, "Select several".into()),
        (MenuItem::MoveTo, "Move to workspace\u{2026}".into()),
        (MenuItem::ShareHost, host_shares::MENU.into()),
        (MenuItem::Export, more("export")),
        LINE,
        (MenuItem::LeaveHost, host_shares::LEAVE_MENU.into()),
        (MenuItem::Delete, more("delete")),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_cards_keep_terminal_and_more() {
        let all = HostAction::ORDER.len();
        // Every button fits at the top level and one folder down.
        assert!(button_room(0) >= all);
        assert!(button_room(1) >= all);
        // Deeper, fewer fit, but Terminal and More always stay.
        assert!(button_room(2) < all);
        let deep = fit_actions(HostAction::ORDER.to_vec(), button_room(9));
        assert_eq!(deep.first(), Some(&HostAction::Terminal));
        assert_eq!(deep.last(), Some(&HostAction::More));
        assert!(deep.len() <= button_room(9).max(2));
    }

    /// The menu has what the shared list says, in its order, but New host,
    /// which is not about this host. Select only this list has, and sharing
    /// a host (#131) shows for its Owners or for who it is shared with.
    #[test]
    fn a_cards_more_menu_follows_the_shared_list() {
        let theme = opnterm_skin::Strings::default();
        let names: Vec<String> = host_menu_rest(&theme)
            .into_iter()
            .filter(|(i, _)| {
                !matches!(
                    i,
                    MenuItem::Line | MenuItem::Select | MenuItem::ShareHost | MenuItem::LeaveHost
                )
            })
            .map(|(_, t)| t)
            .collect();
        let shared: Vec<&str> = opnterm_core::main_layout::MORE_MENU
            .into_iter()
            .filter(|s| *s != "New host")
            .collect();
        assert_eq!(names.len(), shared.len(), "{names:?}");
        for (name, shared) in names.iter().zip(shared) {
            assert!(name.starts_with(shared), "{name} is not {shared}");
        }
    }

    #[test]
    fn a_menu_group_with_nothing_in_it_leaves_no_line() {
        let item = |i| (i, String::new());
        let left = |items: Vec<(MenuItem, String)>| -> Vec<MenuItem> {
            tidy_lines(items).into_iter().map(|(i, _)| i).collect()
        };
        assert_eq!(
            left(vec![
                LINE,
                item(MenuItem::Connect),
                LINE,
                LINE,
                LINE,
                item(MenuItem::Edit),
                LINE,
            ]),
            [MenuItem::Connect, MenuItem::Line, MenuItem::Edit]
        );
        assert!(left(vec![LINE, LINE]).is_empty());
        // Delete is the last one, after a line.
        let rest = left(host_menu_rest(&opnterm_skin::Strings::default()));
        assert_eq!(rest.last(), Some(&MenuItem::Delete));
        assert!(rest.contains(&MenuItem::Line));
    }
}
