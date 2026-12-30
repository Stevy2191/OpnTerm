// SPDX-License-Identifier: GPL-3.0-or-later
//! The window around the vault, laid out as the apps' window: the sidebar
//! (search, each workspace's folder tree, New host, Credentials and the
//! Settings button), the title bar with the tabs, the page or the sessions,
//! and the status bar. Right-click (or a long press) opens the apps' menus.

use crate::app::{Ctx, Pane, Sel};
use crate::dashboard::{DashboardSide, DashboardTable, HostMetrics, Monitor};
use crate::look::{Look, word_now};
use crate::modal::{Ask, Dialog, Renaming, ask_then};
use crate::terminal::{Place, TabState, Terms, open_host};
use crate::text::{
    NOT_READY, delete_folder_text, delete_text, delete_workspace_text, notices, status_text,
    unsynced_note,
};
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::commands_panel::TITLE;
use opnterm_web_core::core::files::{ClickMode, click_selection};
use opnterm_web_core::core::hub_target::server_only;
use opnterm_web_core::core::ids::{FolderId, HostId, SnippetId, WorkspaceId};
use opnterm_web_core::core::main_layout::{HostAction, ToolKind, fit_actions};
use opnterm_web_core::core::tabs::{PaneId, SplitDir, TabColor, TabId};
use opnterm_web_core::edit::Change;
use opnterm_web_core::metrics;
use opnterm_web_core::panes;
use opnterm_web_core::settings_page::SettingsPage;
use opnterm_web_core::sync::host_shares;
use opnterm_web_core::view::{self, CopyWhat, Row};
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::JsCast;

/// The sidebar's button that hides it (and the title bar's that shows it):
/// a window with its sidebar.
pub(crate) fn sidebar_icon() -> impl IntoView {
    view! {
        <svg class="ico" viewBox="0 0 16 16" aria-hidden="true">
            <rect x="1.5" y="2.5" width="13" height="11" rx="2" fill="none" stroke="currentColor" />
            <line x1="6" y1="3" x2="6" y2="13" stroke="currentColor" />
        </svg>
    }
}

/// The Dashboard tab's mark: a grid.
fn dashboard_icon() -> impl IntoView {
    view! {
        <svg class="ico tab-glyph" viewBox="0 0 12 12" aria-hidden="true">
            <rect x="0.5" y="0.5" width="4.5" height="4.5" fill="currentColor" />
            <rect x="7" y="0.5" width="4.5" height="4.5" fill="currentColor" />
            <rect x="0.5" y="7" width="4.5" height="4.5" fill="currentColor" />
            <rect x="7" y="7" width="4.5" height="4.5" fill="currentColor" />
        </svg>
    }
}

/// What a menu is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Host(WorkspaceId, HostId),
    Folder(WorkspaceId, FolderId),
    Workspace(WorkspaceId),
    /// A session tab in the title bar.
    Tab(u32),
    /// Every tab of the row, when they do not fit.
    AllTabs,
    /// A snippet's card in the snippets panel.
    Snippet(WorkspaceId, SnippetId),
    /// The account button's menu.
    Account,
    /// The title bar's workspace picker.
    Workspaces,
}

/// An open menu: what it is for and where (the page's coordinates); `up`
/// opens it above the point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Menu {
    pub(crate) target: Target,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) up: bool,
}

impl Menu {
    fn at(target: Target, ev: &web_sys::MouseEvent) -> Menu {
        Menu {
            target,
            x: f64::from(ev.client_x()),
            y: f64::from(ev.client_y()),
            up: false,
        }
    }
}

/// Opens the menu for `target` where the pointer is, instead of the
/// browser's own.
fn context_menu(ctx: Ctx, target: Target) -> impl Fn(web_sys::MouseEvent) + Copy {
    move |ev: web_sys::MouseEvent| {
        ev.prevent_default();
        ev.stop_propagation();
        select_target(ctx, target);
        ctx.menu.set(Some(Menu::at(target, &ev)));
    }
}

fn select_target(ctx: Ctx, target: Target) {
    match target {
        Target::Host(ws, h) => {
            ctx.workspace.set(Some(ws));
            ctx.selected.set(Some(Sel::Host(h)));
        }
        Target::Folder(ws, f) => {
            ctx.workspace.set(Some(ws));
            ctx.selected.set(Some(Sel::Folder(f)));
        }
        Target::Workspace(ws) => ctx.workspace.set(Some(ws)),
        Target::Snippet(ws, _) => ctx.workspace.set(Some(ws)),
        Target::Tab(_) | Target::AllTabs | Target::Account | Target::Workspaces => {}
    }
}

/// Opens dialog `d` for workspace `ws`, closing the sidebar on a phone.
/// A starting point when a workspace has no hosts: New host, Import SSH
/// config and, when this account may scan, Discover on the server.
pub(crate) fn getting_started(ctx: Ctx, ws: WorkspaceId) -> impl IntoView {
    ctx.can_edit(ws).then(|| {
        view! {
            <div class="getting-started">
                <button
                    type="button"
                    id="start-new-host"
                    on:click=move |_| {
                        open_in(ctx, ws, Dialog::Host { id: None, folder: None })
                    }
                >
                    {word_now("new_host")}
                </button>
                <button
                    type="button"
                    class="secondary"
                    id="start-import-ssh"
                    on:click=move |_| open_in(ctx, ws, Dialog::ImportSsh(None))
                >
                    "Import SSH config\u{2026}"
                </button>
                <button
                    type="button"
                    class="secondary"
                    id="start-import"
                    on:click=move |_| open_in(ctx, ws, Dialog::Import(None))
                >
                    "Import from another app\u{2026}"
                </button>
                {ctx.disc.allowed().then(|| view! {
                    <button
                        type="button"
                        class="secondary"
                        id="start-discover"
                        on:click=move |_| crate::discovery::open(ctx, ws, None)
                    >
                        "Discovery\u{2026}"
                    </button>
                })}
            </div>
        }
    })
}

pub(crate) fn open_in(ctx: Ctx, ws: WorkspaceId, d: Dialog) {
    ctx.workspace.set(Some(ws));
    ctx.open(d);
    leave_drawer(ctx);
}

/// Shows a page (not the sessions), closing the sidebar on a phone.
pub(crate) fn show_page(ctx: Ctx, pane: Pane) {
    // Leaving Settings saves Host defaults first, and stays when they can't
    // be saved.
    if ctx.pane.get_untracked() == Pane::Settings
        && pane != Pane::Settings
        && !crate::settings::may_leave()
    {
        return;
    }
    if let Pane::Metrics(h) = pane {
        ctx.metrics_tabs.update(|t| {
            if !t.contains(&h) {
                t.push(h);
            }
        });
    }
    ctx.pane.set(pane);
    ctx.terms.show(None);
    close_drawer(ctx);
}

/// On a phone the sidebar is a drawer: it closes once something is opened
/// (a dialog too). On a wider screen dialogs keep it open.
pub(crate) fn leave_drawer(ctx: Ctx) {
    if ctx.terms.phone.get_untracked() {
        ctx.side_open.set(false);
    }
}

/// A tab or page was opened: the drawer over it closes, on any screen,
/// unless it is pinned beside the page.
pub(crate) fn close_drawer(ctx: Ctx) {
    if !pinned(ctx) {
        ctx.side_open.set(false);
    }
}

/// The drawer is pinned: never on a phone, where it covers everything.
pub(crate) fn pinned(ctx: Ctx) -> bool {
    ctx.side_pinned.get_untracked() && !ctx.terms.phone.get_untracked()
}

pub(crate) fn open_terminal(ctx: Ctx, ws: WorkspaceId, host: HostId) {
    ctx.workspace.set(Some(ws));
    ctx.selected.set(Some(Sel::Host(host)));
    open_host(ctx, ctx.terms, ws, host, Place::Here);
    close_drawer(ctx);
}

fn open_files(ctx: Ctx, ws: WorkspaceId, host: HostId) {
    show_tool(ctx, ws, host, ToolKind::Files);
}

/// Shows one of a host's tools (tmux, Services, Docker) on its tab and
/// closes the drawer.
fn open_tool(ctx: Ctx, ws: WorkspaceId, host: HostId, a: HostAction) {
    if let Some(tool) = ToolKind::of_action(a) {
        show_tool(ctx, ws, host, tool);
    }
}

/// Shows `tool` on `host`'s tab (page 6): the tool of the tab shown, else
/// of the host's first tab, switching in place; a tool the tab has not
/// shown yet opens in it. A host without a tab gets one with that tool.
/// Metrics is the host's page.
pub(crate) fn show_tool(ctx: Ctx, ws: WorkspaceId, host: HostId, tool: ToolKind) {
    let terms = ctx.terms;
    ctx.workspace.set(Some(ws));
    ctx.selected.set(Some(Sel::Host(host)));
    close_drawer(ctx);
    if tool == ToolKind::Metrics {
        show_page(ctx, Pane::Metrics(host));
        return;
    }
    let tabs = terms.tabs.get_untracked();
    // An editor (#157) is a tab of its own, not one of the host's tools.
    let mine =
        |t: &&crate::terminal::Tab| t.host == host && t.workspace == ws && t.editor.is_none();
    let host_tab = terms
        .active
        .get_untracked()
        .and_then(|a| tabs.iter().find(|t| t.id == a))
        .filter(|t| mine(t))
        .map(|t| terms.host_tab(t.id))
        .or_else(|| {
            tabs.iter()
                .find(|t| t.parent.is_none() && mine(t))
                .map(|t| t.id)
        });
    if let Some(p) = host_tab {
        if let Some(t) = terms.group(p).into_iter().find(|t| t.tool() == tool) {
            // A tool of the tab that lost its connection starts over; a
            // terminal reconnects where it is.
            if tool == ToolKind::Terminal || t.id == p || !matches!(t.state, TabState::Closed(_)) {
                terms.show(Some(t.id));
                return;
            }
            terms.close(t.id);
        }
        terms.joining.set(Some((host, p)));
    }
    open_tool_tab(ctx, ws, host, tool);
}

fn open_tool_tab(ctx: Ctx, ws: WorkspaceId, host: HostId, tool: ToolKind) {
    let terms = ctx.terms;
    match tool {
        ToolKind::Terminal => open_host(ctx, terms, ws, host, Place::Here),
        ToolKind::Files => crate::files::open_files(ctx, terms, ws, host, Place::Here),
        ToolKind::Services => crate::services::open(ctx, terms, ws, host, Place::Here),
        ToolKind::Docker => crate::docker::open(ctx, terms, ws, host, Place::Here),
        ToolKind::Tmux => crate::tmux::open(
            ctx,
            terms,
            ws,
            host,
            crate::tmux::Mode::Monitor,
            Place::Here,
        ),
        // A page can't listen on ports; Metrics is a page.
        ToolKind::Tunnels | ToolKind::Metrics => {}
    }
}

/// A host's or folder's name, for confirmations.
fn host_name(ctx: Ctx, ws: WorkspaceId, h: HostId) -> String {
    ctx.with_workspace(ws, |w| w.host(h).map(|h| h.name.clone()))
        .flatten()
        .unwrap_or_default()
}

fn delete_host(ctx: Ctx, ws: WorkspaceId, h: HostId) {
    let q = Ask::new(
        "Delete host?",
        &delete_text("host", &host_name(ctx, ws, h)),
        "Delete",
        true,
    );
    ask_then(q, move || {
        ctx.change(Change::Delete(ws, h.0), move |r| match r {
            Ok(()) => {
                if ctx.selected.get_untracked() == Some(Sel::Host(h)) {
                    ctx.selected.set(None);
                }
                ctx.close_metrics(h);
            }
            Err(e) => ctx.error.set(Some(format!("Not deleted: {e}."))),
        })
    });
}

fn delete_folder(ctx: Ctx, ws: WorkspaceId, f: FolderId) {
    let Some((name, (folders, hosts))) = ctx
        .with_workspace(ws, |w| {
            w.folder(f).map(|x| {
                (
                    x.name.clone(),
                    opnterm_web_core::editing::folder_contents(w, f),
                )
            })
        })
        .flatten()
    else {
        return;
    };
    let q = Ask::new(
        "Delete folder?",
        &delete_folder_text(&name, folders, hosts),
        "Delete",
        true,
    );
    ask_then(q, move || {
        ctx.change(Change::DeleteFolder(ws, f), move |r| match r {
            Ok(()) => {
                if ctx.selected.get_untracked() == Some(Sel::Folder(f)) {
                    ctx.selected.set(None);
                }
            }
            Err(e) => ctx.error.set(Some(format!("Not deleted: {e}."))),
        })
    });
}

/// Delete workspace… (#96): after a confirmation naming what goes with
/// it, every record and its name are deleted (every device removes it), and
/// its tabs here close.
pub(crate) fn delete_workspace(ctx: Ctx, ws: WorkspaceId) {
    let Some((name, hosts, folders, snippets)) = ctx.with_workspace(ws, |w| {
        (
            w.name().to_string(),
            w.hosts.len(),
            w.folders.len(),
            w.snippets.len(),
        )
    }) else {
        return;
    };
    let q = Ask::new(
        &format!("Delete {name}?"),
        &delete_workspace_text(&name, hosts, folders, snippets),
        "Delete",
        true,
    );
    ask_then(q, move || {
        ctx.change(Change::DeleteWorkspace(ws), move |r| match r {
            Ok(()) => {
                let terms = ctx.terms;
                let tabs: Vec<u32> = terms.tabs.with_untracked(|t| {
                    t.iter()
                        .filter(|t| t.workspace == ws)
                        .map(|t| t.id)
                        .collect()
                });
                for id in tabs {
                    terms.close_choosing(id, None);
                }
                ctx.selected.set(None);
                if ctx.workspace.get_untracked() == Some(ws) {
                    ctx.workspace.set(None);
                }
            }
            Err(e) => ctx.error.set(Some(format!("Not deleted: {e}."))),
        })
    });
}

/// Add workspace…: a new workspace of this account (#96).
fn add_workspace(ctx: Ctx) {
    ctx.open(Dialog::Rename(Renaming::NewWorkspace));
    leave_drawer(ctx);
}

fn delete_snippet(ctx: Ctx, ws: WorkspaceId, id: SnippetId) {
    let name = ctx
        .with_workspace(ws, |w| {
            w.snippets
                .iter()
                .find(|s| s.id == id)
                .map(|s| s.name.clone())
        })
        .flatten()
        .unwrap_or_default();
    let q = Ask::new(
        "Delete snippet?",
        &delete_text("snippet", &name),
        "Delete",
        true,
    );
    ask_then(q, move || {
        ctx.change(Change::Delete(ws, id.0), move |r| {
            if let Err(e) = r {
                ctx.error.set(Some(format!("Not deleted: {e}.")));
            }
        })
    });
}

/// Opens tab `id`'s host again beside or below it.
/// Splits the shown session tab's pane (Ctrl+Shift+D, Ctrl+Shift+E).
pub(crate) fn split_active(ctx: Ctx, dir: SplitDir) {
    if ctx.terms.phone.get_untracked() {
        return;
    }
    if let Some(id) = ctx.terms.active.get_untracked() {
        split(ctx, id, dir);
    }
}

/// A tab of the title bar's strip.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Strip {
    Dashboard,
    Metrics(HostId),
    Discovery,
    Server,
    Scripts,
    Runs,
    Notices,
    Credentials,
    Settings,
    Session(u32),
}

/// Shows the strip's next (`step` 1) or previous (-1) tab, round.
pub(crate) fn cycle_tab(ctx: Ctx, step: i32) {
    let terms = ctx.terms;
    let one = terms.phone.get_untracked();
    let pane = terms.bench.with_untracked(|b| b.focused());
    let (ids, _) = terms
        .bench
        .with_untracked(|b| panes::pane_tabs(b, pane, one));
    // One stop per host tab (its tools are the strip's).
    let ids: Vec<TabId> = ids
        .into_iter()
        .filter(|t| terms.host_tab(t.0 as u32) == t.0 as u32)
        .collect();
    let mut strip = vec![Strip::Dashboard];
    strip.extend(
        ctx.metrics_tabs
            .get_untracked()
            .into_iter()
            .map(Strip::Metrics),
    );
    if ctx.disc.open.get_untracked().is_some() {
        strip.push(Strip::Discovery);
    }
    if ctx.pane.get_untracked() == Pane::Server {
        strip.push(Strip::Server);
    }
    if ctx.pane.get_untracked() == Pane::Scripts {
        strip.push(Strip::Scripts);
    }
    if ctx.pane.get_untracked() == Pane::Runs {
        strip.push(Strip::Runs);
    }
    if ctx.pane.get_untracked() == Pane::Notices {
        strip.push(Strip::Notices);
    }
    if ctx.pane.get_untracked() == Pane::Credentials {
        strip.push(Strip::Credentials);
    }
    if ctx.pane.get_untracked() == Pane::Settings {
        strip.push(Strip::Settings);
    }
    strip.extend(ids.into_iter().map(|t| Strip::Session(t.0 as u32)));
    let now = match (terms.active.get_untracked(), ctx.pane.get_untracked()) {
        (Some(id), _) => Strip::Session(terms.host_tab(id)),
        (None, Pane::Metrics(h)) => Strip::Metrics(h),
        (None, Pane::Discovery) => Strip::Discovery,
        (None, Pane::Server) => Strip::Server,
        (None, Pane::Scripts) => Strip::Scripts,
        (None, Pane::Runs) => Strip::Runs,
        (None, Pane::Notices) => Strip::Notices,
        (None, Pane::Credentials) => Strip::Credentials,
        (None, Pane::Settings) => Strip::Settings,
        (None, _) => Strip::Dashboard,
    };
    let at = strip.iter().position(|s| *s == now).unwrap_or(0) as i32;
    let n = strip.len() as i32;
    match strip[(at + step).rem_euclid(n) as usize] {
        Strip::Dashboard => {
            ctx.pane.set(Pane::Dashboard);
            terms.show(None);
        }
        Strip::Metrics(h) => ctx.show_metrics(h),
        Strip::Discovery => {
            ctx.pane.set(Pane::Discovery);
            terms.show(None);
        }
        Strip::Server => crate::server_page::open(ctx),
        Strip::Scripts => crate::scripts::open(ctx),
        Strip::Runs => crate::runs::open(ctx, None),
        Strip::Notices => show_page(ctx, Pane::Notices),
        Strip::Credentials => crate::credentials::open(ctx),
        Strip::Settings => show_page(ctx, Pane::Settings),
        Strip::Session(id) => terms.show_host_tab(id),
    }
}

fn split(ctx: Ctx, id: u32, dir: SplitDir) {
    let terms = ctx.terms;
    // At most four panes (`MAX_PANES`).
    if !terms.bench.with_untracked(|b| b.can_split()) {
        return;
    }
    let Some(t) = terms.tabs.get_untracked().into_iter().find(|t| t.id == id) else {
        return;
    };
    let Some(pane) = terms
        .bench
        .with_untracked(|b| b.pane_of(TabId(u64::from(id))))
    else {
        return;
    };
    if t.files {
        crate::files::open_files(ctx, terms, t.workspace, t.host, Place::Split(pane, dir));
    } else if t.services {
        crate::services::open(ctx, terms, t.workspace, t.host, Place::Split(pane, dir));
    } else if t.docker {
        crate::docker::open(ctx, terms, t.workspace, t.host, Place::Split(pane, dir));
    } else if t.tmux_list.is_some() {
        let mode = crate::tmux::Mode::Monitor;
        crate::tmux::open(
            ctx,
            terms,
            t.workspace,
            t.host,
            mode,
            Place::Split(pane, dir),
        );
    } else {
        open_host(ctx, terms, t.workspace, t.host, Place::Split(pane, dir));
    }
}

/// One line of a menu.
enum Item {
    Act {
        label: String,
        danger: bool,
        /// It changes the workspace: not for a User of a shared one.
        edits: bool,
        act: Rc<dyn Fn()>,
    },
    /// Who or what the menu is about, on its first line.
    Head(String),
    /// Shown, but can't be picked now.
    Off(String),
    /// One of a list to pick from, the current one ticked.
    Pick {
        label: String,
        on: bool,
        act: Rc<dyn Fn()>,
    },
    /// The colors a tab can be marked with, and none.
    Colors(Option<TabColor>, Rc<dyn Fn(Option<TabColor>)>),
    Line,
}

fn act(label: impl Into<String>, f: impl Fn() + 'static) -> Item {
    Item::Act {
        label: label.into(),
        danger: false,
        edits: false,
        act: Rc::new(f),
    }
}

/// [`act`] that changes the workspace.
fn edit(label: impl Into<String>, f: impl Fn() + 'static) -> Item {
    Item::Act {
        label: label.into(),
        danger: false,
        edits: true,
        act: Rc::new(f),
    }
}

fn danger(label: impl Into<String>, f: impl Fn() + 'static) -> Item {
    Item::Act {
        label: label.into(),
        danger: true,
        edits: true,
        act: Rc::new(f),
    }
}

/// The menu of `target`, without what the person's role can't do.
fn items(ctx: Ctx, target: Target) -> Vec<Item> {
    let mut items = all_items(ctx, target);
    let ws = match target {
        Target::Host(ws, _)
        | Target::Folder(ws, _)
        | Target::Workspace(ws)
        | Target::Snippet(ws, _) => ws,
        Target::Tab(_) | Target::AllTabs | Target::Account | Target::Workspaces => return items,
    };
    if !ctx.can_edit(ws) {
        items.retain(|i| !matches!(i, Item::Act { edits: true, .. }));
        // No line at an end, and never two together.
        items.dedup_by(|a, b| matches!((a, b), (Item::Line, Item::Line)));
        items.pop_if(|i| matches!(i, Item::Line));
        if matches!(items.first(), Some(Item::Line)) {
            items.remove(0);
        }
    }
    items
}

fn all_items(ctx: Ctx, target: Target) -> Vec<Item> {
    let terms = ctx.terms;
    let terminals = ctx.server.get_untracked().is_ready();
    match target {
        Target::Host(ws, h) => {
            let Some(d) = ctx
                .with_workspace(ws, |w| view::host_details(w, h))
                .flatten()
            else {
                return Vec::new();
            };
            let mut out = Vec::new();
            if d.connectable && terminals {
                out.push(act("Open terminal", move || open_terminal(ctx, ws, h)));
            }
            if d.has_files && terminals {
                out.push(act("Open files", move || open_files(ctx, ws, h)));
                out.push(act("tmux sessions", move || {
                    open_tool(ctx, ws, h, HostAction::Tmux)
                }));
            }
            if d.has_services && terminals {
                out.push(act("Services", move || {
                    open_tool(ctx, ws, h, HostAction::Services)
                }));
            }
            if d.has_docker && terminals {
                out.push(act("Docker", move || {
                    open_tool(ctx, ws, h, HostAction::Docker)
                }));
            }
            let running = ctx
                .on_server
                .running
                .with_untracked(|r| crate::server_page::running_terminal(r.as_ref(), h));
            if let Some(id) = running.filter(|_| terminals) {
                out.push(act("Attach to the session on the server", move || {
                    crate::terminal::attach_running(ctx, terms, ws, h, id)
                }));
            }
            if terminals
                && !server_only(ws)
                && ctx.with_workspace(ws, |w| crate::save_config::offered(w, h)) == Some(true)
            {
                out.push(act("Save config", move || {
                    crate::save_config::save_host(ctx, ws, h)
                }));
            }
            out.push(act("Open metrics", move || {
                ctx.workspace.set(Some(ws));
                show_page(ctx, Pane::Metrics(h));
            }));
            out.push(Item::Line);
            out.push(edit("Edit\u{2026}", move || {
                open_in(
                    ctx,
                    ws,
                    Dialog::Host {
                        id: Some(h),
                        folder: None,
                    },
                )
            }));
            out.push(edit("Select", move || {
                ctx.selected.set(None);
                choose(ctx, ws, h, ClickMode::Toggle)
            }));
            out.push(edit("Duplicate\u{2026}", move || {
                open_in(ctx, ws, Dialog::Duplicate(h))
            }));
            out.push(act("Copy address", move || ctx.copy(h, CopyWhat::Address)));
            if d.username.is_some() {
                out.push(act("Copy username", move || {
                    ctx.copy(h, CopyWhat::Username)
                }));
            }
            if d.has_password {
                out.push(act("Copy password", move || {
                    ctx.copy(h, CopyWhat::Password)
                }));
            }
            if d.has_key {
                out.push(act("Copy private key", move || {
                    ctx.copy(h, CopyWhat::PrivateKey)
                }));
            }
            if ctx.with_vault(|v| v.role(ws).can_manage()) == Some(true) {
                out.push(act(host_shares::MENU, move || {
                    open_in(ctx, ws, Dialog::ShareHost(ws, h))
                }));
            }
            out.push(Item::Line);
            out.push(edit("Rename\u{2026}", move || {
                open_in(ctx, ws, Dialog::Rename(Renaming::Host(ws, h)))
            }));
            out.push(danger("Delete\u{2026}", move || delete_host(ctx, ws, h)));
            if server_only(ws) {
                out.push(act(host_shares::LEAVE_MENU, move || {
                    crate::host_shares::ask_leave(ctx, ws, h)
                }));
            }
            out
        }
        Target::Folder(ws, f) => {
            let mut v = vec![
                edit(word_now("new_host"), move || {
                    open_in(
                        ctx,
                        ws,
                        Dialog::Host {
                            id: None,
                            folder: Some(f),
                        },
                    )
                }),
                edit(word_now("new_folder"), move || {
                    open_in(
                        ctx,
                        ws,
                        Dialog::Folder {
                            id: None,
                            parent: Some(f),
                        },
                    )
                }),
                edit("Folder settings\u{2026}", move || {
                    open_in(
                        ctx,
                        ws,
                        Dialog::Folder {
                            id: Some(f),
                            parent: None,
                        },
                    )
                }),
                Item::Line,
                edit(format!("{}\u{2026}", word_now("import")), move || {
                    open_in(ctx, ws, Dialog::Import(Some(f)))
                }),
                edit("Import SSH config\u{2026}", move || {
                    open_in(ctx, ws, Dialog::ImportSsh(Some(f)))
                }),
                Item::Line,
            ];
            if terminals {
                v.push(act("Save configs\u{2026}", move || {
                    crate::save_config::save_folder(ctx, ws, f)
                }));
            }
            if ctx.disc.allowed() {
                v.push(edit("Scan network\u{2026}", move || {
                    crate::discovery::open(ctx, ws, Some(f))
                }));
            }
            if terminals || ctx.disc.allowed() {
                v.push(Item::Line);
            }
            v.push(edit("Rename\u{2026}", move || {
                open_in(ctx, ws, Dialog::Rename(Renaming::Folder(ws, f)))
            }));
            v.push(danger("Delete\u{2026}", move || delete_folder(ctx, ws, f)));
            v
        }
        Target::Workspace(ws) => {
            // Other people's hosts: nothing to manage or take out.
            if server_only(ws) {
                return vec![act("Add workspace\u{2026}", move || add_workspace(ctx))];
            }
            let mut v = vec![
                edit(word_now("new_host"), move || {
                    open_in(
                        ctx,
                        ws,
                        Dialog::Host {
                            id: None,
                            folder: None,
                        },
                    )
                }),
                edit(word_now("new_folder"), move || {
                    open_in(
                        ctx,
                        ws,
                        Dialog::Folder {
                            id: None,
                            parent: None,
                        },
                    )
                }),
                act("Workspace settings\u{2026}", move || {
                    ctx.workspace.set(Some(ws));
                    ctx.settings(SettingsPage::Workspaces);
                    leave_drawer(ctx);
                }),
                act("Members\u{2026}", move || {
                    ctx.workspace.set(Some(ws));
                    ctx.open(Dialog::Members(ws));
                    leave_drawer(ctx);
                }),
                // The defaults moved to their own page: Workspaces keeps the
                // name, members and removal.
                edit("Host defaults\u{2026}", move || {
                    ctx.workspace.set(Some(ws));
                    ctx.settings(SettingsPage::HostDefaults);
                    leave_drawer(ctx);
                }),
                Item::Line,
                edit(format!("{}\u{2026}", word_now("import")), move || {
                    open_in(ctx, ws, Dialog::Import(None))
                }),
                act("Export workspace\u{2026}", move || {
                    open_in(ctx, ws, Dialog::Export)
                }),
                edit("Import SSH config\u{2026}", move || {
                    open_in(ctx, ws, Dialog::ImportSsh(None))
                }),
            ];
            if ctx.disc.allowed() {
                v.push(Item::Line);
                v.push(edit("Scan network\u{2026}", move || {
                    crate::discovery::open(ctx, ws, None)
                }));
            }
            v.push(Item::Line);
            v.push(act("Add workspace\u{2026}", move || add_workspace(ctx)));
            v
        }
        Target::Snippet(ws, id) => vec![
            act(
                if terms.commands.pins.with_untracked(|p| p.contains(&id)) {
                    "Unpin"
                } else {
                    "Pin to the top"
                },
                move || terms.commands.pin(id),
            ),
            act("Send and save output\u{2026}", move || {
                terms.commands.tab.set(Default::default());
                terms.show_commands(true);
                terms.save_snippet.set(Some(id));
            }),
            edit("Edit\u{2026}", move || {
                open_in(ctx, ws, Dialog::Snippet(Some(id)))
            }),
            Item::Line,
            danger("Delete\u{2026}", move || delete_snippet(ctx, ws, id)),
        ],
        Target::AllTabs => {
            let row = terms.active.get_untracked().or_else(|| {
                terms
                    .bench
                    .with_untracked(|b| b.active_tab())
                    .map(|t| t.0 as u32)
            });
            let row = row.map(|id| terms.row_of(terms.host_tab(id)));
            let shown = terms.active.get_untracked().map(|id| terms.host_tab(id));
            let tabs = terms.tabs.get_untracked();
            row.unwrap_or_default()
                .into_iter()
                .filter_map(|id| {
                    let t = tabs.iter().find(|t| t.id == id)?;
                    Some(Item::Pick {
                        label: tab_name(ctx, t),
                        on: shown == Some(id),
                        act: Rc::new(move || terms.show_host_tab(id)),
                    })
                })
                .collect()
        }
        Target::Tab(id) => {
            let tab = terms.tabs.get_untracked().into_iter().find(|t| t.id == id);
            let Some(tab) = tab else { return Vec::new() };
            let mut out = vec![
                act("Rename\u{2026}", move || {
                    ctx.open(Dialog::Rename(Renaming::Tab(id)))
                }),
                Item::Colors(
                    untrack(|| terms.color(id)),
                    Rc::new(move |c| terms.set_color(id, c)),
                ),
                Item::Line,
            ];
            if tab.is_terminal() {
                let (ws, host) = (tab.workspace, tab.host);
                out.push(act("Open again in a new tab", move || {
                    open_host(ctx, terms, ws, host, Place::Here)
                }));
                if tab.state != TabState::Connecting {
                    out.push(act("Reconnect", move || {
                        crate::terminal::connect_again(ctx, terms, id)
                    }));
                }
            }
            if !terms.phone.get_untracked() {
                if terms.bench.with_untracked(|b| b.can_split()) {
                    out.push(act("Split right", move || {
                        split(ctx, id, SplitDir::Horizontal)
                    }));
                    out.push(act("Split down", move || {
                        split(ctx, id, SplitDir::Vertical)
                    }));
                } else {
                    out.push(Item::Off("Split right".into()));
                    out.push(Item::Off("Split down".into()));
                }
            }
            // A quick-connect tab whose host is not saved yet.
            let quick = terms
                .tabs
                .with_untracked(|t| t.iter().find(|t| t.id == id).map(|t| (t.workspace, t.host)))
                .filter(|(ws, h)| {
                    ctx.quick.with_untracked(|q| q.contains_key(h))
                        && ctx
                            .with_workspace(*ws, |w| w.host(*h).is_none())
                            .unwrap_or(false)
                });
            if let Some((ws, h)) = quick {
                out.push(act("Save as host\u{2026}", move || {
                    open_in(ctx, ws, Dialog::SaveQuick(h))
                }));
            }
            out.push(Item::Line);
            out.push(act("Close", move || terms.close(id)));
            // A tab that runs on the server (#116).
            let on_server = terms.tabs.with_untracked(|t| {
                t.iter()
                    .any(|t| t.id == id && t.server.is_some() && t.is_terminal())
            });
            if on_server {
                out.push(act("Close and end session", move || {
                    terms.close_choosing(id, Some(true))
                }));
                out.push(act("Close, keep running", move || {
                    terms.close_choosing(id, Some(false))
                }));
            }
            let row = terms.row_of(id);
            if row.len() > 1 {
                out.push(act("Close other tabs", move || {
                    terms.close_others(id, false)
                }));
                if row.last() != Some(&id) {
                    out.push(act("Close tabs to the right", move || {
                        terms.close_others(id, true)
                    }));
                }
            }
            if terms.closed.with_untracked(|c| !c.is_empty()) {
                out.push(act("Reopen closed tab", move || {
                    crate::terminal::reopen_closed(ctx, terms)
                }));
            }
            out
        }
        Target::Workspaces => {
            let shown = shown_workspace(ctx);
            let mut v: Vec<Item> = ctx
                .with_vault(|v| {
                    v.workspaces
                        .iter()
                        .map(|w| (w.id(), w.name().to_string()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
                .into_iter()
                .map(|(id, name)| Item::Pick {
                    label: name,
                    on: shown == Some(id),
                    act: Rc::new(move || pick_workspace(ctx, id)),
                })
                .collect();
            v.push(Item::Line);
            v.push(act("+ New workspace\u{2026}", move || add_workspace(ctx)));
            v.push(act("Manage\u{2026}", move || {
                ctx.settings(SettingsPage::Workspaces)
            }));
            v
        }
        Target::Account => {
            // Tracked: just after unlocking it comes a moment later.
            let me = ctx.me.get();
            let page =
                |at: SettingsPage| act(format!("{}\u{2026}", at.label()), move || ctx.settings(at));
            let mut v: Vec<Item> = me.iter().map(|m| Item::Head(m.name.clone())).collect();
            v.push(page(SettingsPage::Security));
            if me.is_some_and(|m| m.admin) {
                v.push(page(SettingsPage::UsersInvites));
                v.push(page(SettingsPage::ServerUpdates));
            }
            v.push(Item::Line);
            v.push(act(word_now("lock"), move || ctx.lock()));
            v.push(act("Sign out", move || {
                leptos::task::spawn_local(ctx.sign_out())
            }));
            v
        }
    }
}

/// The open menu, over everything; a click outside or Esc closes it.
#[component]
pub(crate) fn MenuView() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let close = move || ctx.menu.set(None);
    window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" && ctx.menu.get_untracked().is_some() {
            close();
        }
    });
    move || {
        let m = ctx.menu.get()?;
        let list = items(ctx, m.target);
        if list.is_empty() {
            return None;
        }
        // Kept on screen: a menu opened near the right or bottom edge
        // opens to the left or above.
        let (w, h) = web_sys::window()
            .map(|w| {
                (
                    w.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(1e4),
                    w.inner_height()
                        .ok()
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1e4),
                )
            })
            .unwrap_or((1e4, 1e4));
        let tall = list
            .iter()
            .map(|i| match i {
                Item::Line => 9.0,
                _ => 28.0,
            })
            .sum::<f64>()
            + 10.0;
        let x = m.x.min(w - 236.0).max(4.0);
        let (top, bottom) = if m.up || m.y + tall > h {
            (None, Some(format!("{}px", (h - m.y).max(4.0))))
        } else {
            (Some(format!("{}px", m.y)), None)
        };
        let rows = list
            .into_iter()
            .map(|i| match i {
                Item::Act { label, danger, act, .. } => view! {
                    <button
                        type="button"
                        role="menuitem"
                        class="menu-item"
                        class:danger=danger
                        on:click=move |_| {
                            close();
                            act();
                        }
                    >
                        {label}
                    </button>
                }
                .into_any(),
                Item::Pick { label, on, act } => view! {
                    <button
                        type="button"
                        role="menuitemradio"
                        class="menu-item pick"
                        aria-checked=on.to_string()
                        on:click=move |_| {
                            close();
                            act();
                        }
                    >
                        <span class="menu-check" aria-hidden="true">{if on { "\u{2713}" } else { "" }}</span>
                        {label}
                    </button>
                }
                .into_any(),
                Item::Head(label) => view! { <div class="menu-head" title=label.clone()>{label.clone()}</div> }
                    .into_any(),
                Item::Off(label) => view! {
                    <button type="button" role="menuitem" class="menu-item" disabled=true>
                        {label}
                    </button>
                }
                .into_any(),
                Item::Colors(now, pick) => {
                    let choice = |c: Option<TabColor>| {
                        let pick = pick.clone();
                        let label = c.map_or("No color", TabColor::label);
                        view! {
                            <button
                                type="button"
                                role="menuitemradio"
                                class=format!("color-pick {}", mark_class(c))
                                aria-checked=(c == now).to_string()
                                title=label
                                aria-label=label
                                on:click=move |_| {
                                    close();
                                    pick(c);
                                }
                            ></button>
                        }
                    };
                    view! {
                        <div class="menu-colors" role="group" aria-label="Color">
                            <span>"Color"</span>
                            {choice(None)}
                            {TabColor::ALL.map(|c| choice(Some(c))).into_iter().collect_view()}
                        </div>
                    }
                    .into_any()
                }
                Item::Line => view! { <div class="menu-line" role="separator"></div> }.into_any(),
            })
            .collect_view();
        Some(view! {
            <div class="menu-backdrop" on:click=move |_| close() on:contextmenu=move |ev| {
                ev.prevent_default();
                close();
            }></div>
            <div
                class="menu"
                role="menu"
                style:left=format!("{x}px")
                style:top=top
                style:bottom=bottom
            >
                {rows}
            </div>
        })
    }
}

/// Each host's status from the server's checks, as a dot's tone.
fn host_tones(ctx: Ctx, monitor: Monitor) -> HashMap<HostId, &'static str> {
    let now = browser::unix_ms();
    monitor.data.with(|d| match d {
        Some(Ok(m)) => ctx
            .with_vault(|v| {
                v.workspaces
                    .iter()
                    .flat_map(|w| metrics::dashboard(w, m, "", now).rows)
                    .map(|r| {
                        let tone = match r.badge.tone() {
                            "ok" if r.stale || !r.attention.is_empty() => "warn",
                            t => t,
                        };
                        (r.host, tone)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        _ => HashMap::new(),
    })
}

/// The host drawer's title on a wider screen, with its pin and close
/// buttons.
#[component]
fn DrawerHead() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let on = move || ctx.side_pinned.get();
    let tip = move || {
        if on() {
            "Unpin: close by itself again"
        } else {
            "Keep this panel open beside the page"
        }
    };
    view! {
        <div class="drawer-head">
            "Hosts"
            <span class="spacer"></span>
            <button
                type="button"
                class="icon-btn drawer-pin"
                class:on=on
                title=tip
                aria-label="Keep open"
                aria-pressed=move || on().to_string()
                on:click=move |_| crate::nav::toggle_pin(ctx)
            >
                <span class="mask-ico i-pin" aria-hidden="true"></span>
            </button>
            <button
                type="button"
                class="icon-btn drawer-close"
                title="Close (Ctrl+Shift+B)"
                aria-label="Close the hosts panel"
                on:click=move |_| ctx.side_open.set(false)
            >
                "\u{d7}"
            </button>
        </div>
    }
}

/// The sidebar: the title (on a phone with the menu's tiles), the search,
/// every workspace's tree, and New host at the foot.
#[component]
pub(crate) fn Sidebar() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    crate::dashboard::poll(ctx, monitor);
    crate::discovery::watch(ctx);
    crate::server_page::watch(ctx);
    let terms = ctx.terms;
    // The drawer lists one workspace at a time (#99): the title bar's
    // picker chooses it; on a phone the drawer's own.
    let picking = RwSignal::new(false);
    let choice = move || shown_workspace(ctx);
    let sections = move || {
        let filter = ctx.filter.get();
        let expanded = ctx.expanded.get();
        let chosen = shown_workspace(ctx);
        ctx.with_vault(|v| {
            v.workspaces
                .iter()
                // As on a phone: the chosen workspace, every one while
                // searching.
                .filter(|w| view::drawer_shows(w.id(), chosen, true, &filter))
                .map(|w| {
                    (
                        w.id(),
                        w.name().to_string(),
                        view::rows(w, &filter, &expanded),
                    )
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    let tones = Memo::new(move |_| host_tones(ctx, monitor));
    let notes = move || {
        ctx.with_vault(|v| {
            let mut n = notices(v.unreadable, v.newer);
            n.extend(unsynced_note(v.pending));
            n
        })
        .unwrap_or_default()
    };
    let terminals = move || ctx.server.get().is_ready();
    let look = expect_context::<Look>();
    let placeholder = move || look.word("search_hosts").to_string();
    // New hosts go in the selected folder, or the selected host's.
    let here = move || match ctx.selected.get_untracked() {
        Some(Sel::Folder(f)) => Some(f),
        Some(Sel::Host(h)) => ctx.with_ws(|w| w.host(h).and_then(|h| h.folder)).flatten(),
        None => None,
    };
    view! {
        <Show when=move || ctx.side_open.get() && terms.phone.get()>
            <div class="side-backdrop" on:click=move |_| ctx.side_open.set(false)></div>
        </Show>
        <aside class="sidebar" class:hidden=move || !ctx.side_open.get() aria-label="Hosts">
            // The title bar has the version and notifications on a wider
            // screen.
            <Show
                when=move || terms.phone.get()
                fallback=move || view! { <DrawerHead /> }
            >
                <div class="side-title">
                    <span class="brand">"OpnTerm"</span>
                    <crate::admin::VersionBadge />
                    <span class="spacer"></span>
                    <crate::notices::Bell />
                    <crate::nav::AccountButton />
                    <button
                        type="button"
                        class="icon-btn hide-side"
                        title="Hide the sidebar"
                        aria-label="Hide the sidebar"
                        on:click=move |_| ctx.side_open.set(false)
                    >
                        {sidebar_icon()}
                    </button>
                </div>
                <crate::nav::Tiles />
            </Show>
            <div class="side-search">
                <input
                    id="host-search"
                    type="search"
                    placeholder=placeholder
                    aria-label="Search hosts"
                    autocomplete="off"
                    prop:value=move || ctx.filter.get()
                    on:input=move |ev| ctx.filter.set(event_target_value(&ev))
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if ev.key() == "Enter" {
                            open_first_match(ctx);
                        } else if ev.key() == "Escape" {
                            ctx.filter.set(String::new());
                        }
                    }
                />
            </div>
            <Show when=move || terms.phone.get() && ctx.with_vault(|_| ()).is_some()>
                <WorkspacePicker picking choice=Signal::derive(choice) />
            </Show>
            <div class="side-tree" role="tree">
                {move || {
                    quick_target(ctx).filter(|_| terminals()).map(|t| {
                        let text = t.text();
                        view! {
                            <button
                                type="button"
                                class="quick-connect"
                                title="Connect without saving a host first (Enter). Save as host, in the tab\u{2019}s menu, keeps it."
                                on:click=move |_| quick_connect_typed(ctx)
                            >
                                <span class="mono">">_"</span>
                                {format!("Connect to {text}")}
                            </button>
                        }
                    })
                }}
                {move || {
                    let terminals = terminals();
                    sections()
                        .into_iter()
                        .map(|(ws, name, rows)| {
                            section(ctx, ws, name, rows, tones, terminals)
                        })
                        .collect_view()
                }}
                <Show when=move || sections().iter().all(|(_, _, r)| r.is_empty())>
                    {move || {
                        if ctx.busy.get() {
                            view! { <p class="side-empty">"Loading\u{2026}"</p> }.into_any()
                        } else if !ctx.filter.get().trim().is_empty() {
                            view! { <p class="side-empty">"No hosts match."</p> }.into_any()
                        } else if let Some(ws) = sections().first().map(|(ws, ..)| *ws) {
                            view! {
                                <div class="side-empty">
                                    <p>"No hosts yet."</p>
                                    {getting_started(ctx, ws)}
                                </div>
                            }
                            .into_any()
                        } else {
                            view! { <p class="side-empty">"No hosts yet."</p> }.into_any()
                        }
                    }}
                </Show>
                <Show when=move || !terminals()>
                    <p class="side-note terminals-off">{NOT_READY}</p>
                </Show>
                {move || {
                    notes()
                        .into_iter()
                        .map(|n| view! { <p class="side-note">{n}</p> })
                        .collect_view()
                }}
            </div>
            {chosen_bar(ctx)}
            <div class="side-foot">
                // Not in a shared workspace the person can't change (#131).
                <Show when=move || {
                    let ws = shown_workspace(ctx);
                    ctx.with_vault(|v| ws.is_none_or(|ws| v.can_edit(ws))) != Some(false)
                }>
                <button
                    type="button"
                    class="new-host"
                    on:click=move |_| {
                        // Into the workspace the drawer shows.
                        let shown = untrack(|| shown_workspace(ctx));
                        match shown {
                            Some(ws) if untrack(|| ctx.workspace_id()) != Some(ws) => {
                                open_in(ctx, ws, Dialog::Host { id: None, folder: None });
                            }
                            _ => {
                                ctx.open(Dialog::Host { id: None, folder: here() });
                                leave_drawer(ctx);
                            }
                        }
                    }
                >
                    {move || format!("+ {}", look.word("new_host"))}
                </button>
                </Show>
            </div>
        </aside>
    }
}

/// Where the drawer's workspace choice is kept between visits.
const DRAWER_KEY: &str = "opnterm.drawer-workspace";

/// The drawer's workspace as kept (`None`: nothing kept, "all" from an
/// older version, or a workspace that is gone).
fn drawer_choice(ctx: Ctx) -> Option<WorkspaceId> {
    let ids = ctx
        .with_vault(|v| v.workspaces.iter().map(|w| w.id()).collect::<Vec<_>>())
        .unwrap_or_default();
    view::drawer_choice(ctx.drawer_ws.get().as_deref(), &ids)
}

/// The one workspace the title bar's picker shows and the drawer lists:
/// the kept choice, else the one last used (or the first).
pub(crate) fn shown_workspace(ctx: Ctx) -> Option<WorkspaceId> {
    drawer_choice(ctx).or_else(|| ctx.workspace_id())
}

/// Shows workspace `ws` in the drawer, kept for the next visit; new hosts
/// and editors go there.
fn pick_workspace(ctx: Ctx, ws: WorkspaceId) {
    let key = view::drawer_key(Some(ws));
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(DRAWER_KEY, &key);
    }
    ctx.drawer_ws.set(Some(key));
    if untrack(|| ctx.workspace_id()) != Some(ws) {
        ctx.selected.set(None);
        ctx.chosen.set(None);
    }
    ctx.workspace.set(Some(ws));
}

pub(crate) fn kept_drawer_choice() -> Option<String> {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(DRAWER_KEY).ok().flatten())
}

/// The phone drawer's workspace button and its list: each workspace, the
/// shown one checked (#99).
#[component]
fn WorkspacePicker(picking: RwSignal<bool>, choice: Signal<Option<WorkspaceId>>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let names = move || {
        ctx.with_vault(|v| {
            v.workspaces
                .iter()
                .map(|w| (w.id(), w.name().to_string()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    let label = move || {
        let c = choice.get();
        names()
            .into_iter()
            .find(|(id, _)| Some(*id) == c)
            .map_or_else(String::new, |(_, n)| n)
    };
    let pick = move |ws: WorkspaceId| {
        picking.set(false);
        pick_workspace(ctx, ws);
    };
    view! {
        <div class="ws-picker">
            <button
                type="button"
                class="ws-pick"
                aria-haspopup="listbox"
                aria-expanded=move || picking.get().to_string()
                title="Choose the workspace"
                on:click=move |_| picking.update(|p| *p = !*p)
            >
                <span class="ws-pick-name">{label}</span>
                <span class="ws-pick-arrow" aria-hidden="true">"\u{25be}"</span>
            </button>
            <Show when=move || picking.get()>
                <ul class="ws-choices" role="listbox" aria-label="Workspaces">
                    {move || {
                        let c = choice.get();
                        names()
                            .into_iter()
                            .map(|(id, name)| {
                                let current = Some(id) == c;
                                view! {
                                    <li
                                        class="ws-choice"
                                        class:current=current
                                        role="option"
                                        aria-selected=current.to_string()
                                        on:click=move |_| pick(id)
                                    >
                                        <span class="ws-check" aria-hidden="true">
                                            {if current { "\u{2713}" } else { "" }}
                                        </span>
                                        {name}
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                    <li
                        class="ws-choice ws-new"
                        role="option"
                        aria-selected="false"
                        on:click=move |_| {
                            picking.set(false);
                            add_workspace(ctx);
                        }
                    >
                        "+ New workspace\u{2026}"
                    </li>
                </ul>
            </Show>
        </div>
    }
}

/// Enter in the search: the first host that matches gets a terminal.
fn open_first_match(ctx: Ctx) {
    let filter = ctx.filter.get_untracked();
    let expanded = ctx.expanded.get_untracked();
    let first = ctx.current_view().and_then(|v| {
        v.workspaces.iter().find_map(|w| {
            view::rows(w, &filter, &expanded)
                .into_iter()
                .find_map(|r| match r {
                    Row::Host { id, protocol, .. } if protocol == "SSH" || protocol == "Telnet" => {
                        Some((w.id(), id))
                    }
                    _ => None,
                })
        })
    });
    if let Some((ws, h)) = first {
        open_terminal(ctx, ws, h);
        return;
    }
    // No host matches an address: quick connect to it.
    quick_connect_typed(ctx);
}

/// What the search would quick-connect to, if it reads as an address.
fn quick_target(ctx: Ctx) -> Option<opnterm_web_core::core::quick::QuickTarget> {
    opnterm_web_core::core::quick::parse(&ctx.filter.get())
}

/// Quick connect to the search's address, in the sidebar's workspace.
fn quick_connect_typed(ctx: Ctx) {
    let Some(t) = opnterm_web_core::core::quick::parse(&ctx.filter.get_untracked()) else {
        return;
    };
    let Some(ws) = ctx.workspace_id() else { return };
    if !ctx.server.get_untracked().is_ready() {
        ctx.error.set(Some(crate::text::NOT_READY.into()));
        return;
    }
    ctx.filter.set(String::new());
    crate::terminal::quick_connect(ctx, ctx.terms, ws, &t, Place::Here);
    close_drawer(ctx);
}

/// A click on host `h` with Ctrl/Cmd or Shift held, or on its tick box.
fn choose(ctx: Ctx, ws: WorkspaceId, h: HostId, mode: ClickMode) {
    let (filter, expanded) = (ctx.filter.get_untracked(), ctx.expanded.get_untracked());
    let order: Vec<String> = untrack(|| {
        ctx.with_workspace(ws, |w| {
            view::rows(w, &filter, &expanded)
                .into_iter()
                .filter_map(|r| match r {
                    Row::Host { id, .. } => Some(id.0.to_string()),
                    _ => None,
                })
                .collect()
        })
    })
    .unwrap_or_default();
    // The host clicked before is the first one chosen.
    let before = match ctx.selected.get_untracked() {
        Some(Sel::Host(s)) => Some(s),
        _ => None,
    };
    let mut names: Vec<String> = ctx
        .chosen
        .get_untracked()
        .filter(|(w, _)| *w == ws)
        .map(|(_, l)| l.iter().map(|h| h.0.to_string()).collect())
        .unwrap_or_default();
    if names.is_empty() && mode == ClickMode::Toggle {
        names.extend(before.filter(|b| *b != h).map(|b| b.0.to_string()));
    }
    let anchor = before.map(|b| b.0.to_string());
    let (now, _) = click_selection(&names, anchor.as_deref(), &order, &h.0.to_string(), mode);
    let now: Vec<HostId> = now
        .iter()
        .filter_map(|n| uuid::Uuid::parse_str(n).ok().map(HostId))
        .collect();
    ctx.workspace.set(Some(ws));
    // Shift-click keeps where it started.
    if mode != ClickMode::Range || before.is_none() {
        ctx.selected.set(Some(Sel::Host(h)));
    }
    ctx.chosen.set((!now.is_empty()).then_some((ws, now)));
}

/// Edit for the chosen hosts: one opens as itself.
fn edit_chosen(ctx: Ctx) {
    let Some((ws, hosts)) = ctx.chosen.get_untracked() else {
        return;
    };
    let dialog = match hosts[..] {
        [one] => Dialog::Host {
            id: Some(one),
            folder: None,
        },
        _ => Dialog::Chosen,
    };
    open_in(ctx, ws, dialog);
}

/// "3 selected", Edit and Clear, over New host.
fn chosen_bar(ctx: Ctx) -> impl IntoView {
    let n = move || ctx.chosen.with(|c| c.as_ref().map_or(0, |(_, l)| l.len()));
    view! {
        <Show when=move || n() != 0>
            <div class="chosen-bar" role="group" aria-label="Selected hosts">
                <span class="caption">{move || format!("{} selected", n())}</span>
                <button type="button" class="secondary" on:click=move |_| edit_chosen(ctx)>
                    "Edit\u{2026}"
                </button>
                <button type="button" class="link" on:click=move |_| ctx.chosen.set(None)>
                    "Clear"
                </button>
            </div>
        </Show>
    }
}

/// A folder row's indent; host cards are indented as much
/// (`view::CARD_INDENT` per level).
fn indent(depth: u8) -> String {
    format!("{}px", 8.0 + view::CARD_INDENT * f32::from(depth))
}

/// A workspace's heading and its tree.
fn section(
    ctx: Ctx,
    ws: WorkspaceId,
    name: String,
    rows: Vec<Row>,
    tones: Memo<HashMap<HostId, &'static str>>,
    terminals: bool,
) -> impl IntoView {
    let menu = context_menu(ctx, Target::Workspace(ws));
    let label = format!("New folder in {name}");
    view! {
        <div class="ws-head" on:contextmenu=menu>
            <span class="ws-name">{name}</span>
            <button
                type="button"
                class="icon-btn plus"
                title="New folder"
                aria-label=label
                on:click=move |_| open_in(ctx, ws, Dialog::Folder { id: None, parent: None })
            >
                "+"
            </button>
        </div>
        <ul class="side-list" role="group">
            {rows
                .into_iter()
                .map(|r| match r {
                    Row::Folder { id, depth, name, expanded, sort, look } => {
                        folder_row(ctx, ws, id, depth, name, expanded, sort, look).into_any()
                    }
                    Row::Host { id, depth, name, address, protocol, look, .. } => {
                        host_row(
                            ctx, ws, id, depth, name, address, protocol, look, tones,
                            terminals,
                        )
                        .into_any()
                    }
                })
                .collect_view()}
        </ul>
    }
}

fn toggle(ctx: Ctx, id: FolderId) {
    ctx.expanded.update(|e| {
        if !e.remove(&id) {
            e.insert(id);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn folder_row(
    ctx: Ctx,
    ws: WorkspaceId,
    id: FolderId,
    depth: u8,
    name: String,
    expanded: bool,
    sort: &'static str,
    look: opnterm_web_core::core::about::RowLook,
) -> impl IntoView {
    // Its own colour and icon (#103).
    let tint = look.colour.map(crate::about::css);
    let glyph = match look.icon {
        Some(i) => crate::about::icon_svg(i, tint.clone().unwrap_or_default()).into_any(),
        None => view! { <span class="glyph-folder" style:color=tint.clone()></span> }.into_any(),
    };
    let menu = context_menu(ctx, Target::Folder(ws, id));
    let selected = move || ctx.selected.get() == Some(Sel::Folder(id));
    view! {
        <li
            class="folder-row"
            role="treeitem"
            tabindex="0"
            aria-expanded=expanded.to_string()
            class:selected=selected
            style:padding-left=indent(depth)
            on:click=move |_| {
                ctx.workspace.set(Some(ws));
                ctx.selected.set(Some(Sel::Folder(id)));
            }
            on:dblclick=move |_| toggle(ctx, id)
            on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                "Enter" | " " => {
                    ev.prevent_default();
                    toggle(ctx, id);
                }
                "ContextMenu" => {
                    ev.prevent_default();
                    ctx.menu.set(Some(key_menu(&ev, Target::Folder(ws, id))));
                }
                _ => {}
            }
            on:contextmenu=menu
        >
            <button
                type="button"
                class="chev"
                tabindex="-1"
                aria-label=if expanded { "Close folder" } else { "Open folder" }
                on:click=move |ev| {
                    ev.stop_propagation();
                    toggle(ctx, id);
                }
            >
                {if expanded { "\u{25be}" } else { "\u{25b8}" }}
            </button>
            {glyph}
            <span class="folder-name" style:color=tint>{name}</span>
            <span class="sort">{sort}</span>
        </li>
    }
}

/// A menu for a keyboard's Menu key: at the focused row.
fn key_menu(ev: &web_sys::KeyboardEvent, target: Target) -> Menu {
    let (x, y) = ev
        .current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .map(|e| {
            let r = e.get_bounding_client_rect();
            (r.left() + 24.0, r.bottom())
        })
        .unwrap_or((0.0, 0.0));
    Menu {
        target,
        x,
        y,
        up: false,
    }
}

#[allow(clippy::too_many_arguments)]
fn host_row(
    ctx: Ctx,
    ws: WorkspaceId,
    id: HostId,
    depth: u8,
    name: String,
    address: String,
    protocol: &'static str,
    look: opnterm_web_core::core::about::RowLook,
    tones: Memo<HashMap<HostId, &'static str>>,
    terminals: bool,
) -> impl IntoView {
    // Its icon or colour, and its tags (#103); a tag searches for it.
    let mark = crate::about::mark(&look);
    let tags = look
        .tags
        .iter()
        .take(3)
        .map(|t| {
            let find = format!("#{t}");
            view! {
                <button
                    type="button"
                    class="row-tag"
                    tabindex="-1"
                    title=format!("Show hosts tagged {t}")
                    on:click=move |ev| {
                        ev.stop_propagation();
                        ctx.filter.set(find.clone());
                    }
                >
                    {format!("#{t}")}
                </button>
            }
        })
        .collect_view();
    let menu = context_menu(ctx, Target::Host(ws, id));
    let choosing = move || ctx.chosen.with(Option::is_some);
    let ticked = move || {
        ctx.chosen
            .with(|c| c.as_ref().is_some_and(|(_, l)| l.contains(&id)))
    };
    let selected = move || {
        if choosing() {
            ticked()
        } else {
            ctx.selected.get() == Some(Sel::Host(id))
        }
    };
    let tick_label = format!("Select {name}");
    let connectable = terminals && (protocol == "SSH" || protocol == "Telnet");
    let (proto, features) = ctx
        .with_workspace(ws, |w| {
            w.host(id)
                .map(|h| (h.protocol, h.settings.about.features.clone()))
        })
        .flatten()
        .unzip();
    let monitored = move || tones.with(|t| t.contains_key(&id));
    // The card's buttons, in the locked order, as many as fit.
    let buttons = move || {
        let (Some(proto), Some(features)) = (proto, features.as_ref()) else {
            return Vec::new();
        };
        fit_actions(
            view::card_buttons(proto, features, monitored(), terminals),
            view::card_button_room(depth),
        )
    };
    // One dot: the server's view of the host (amber when it needs
    // attention). What runs on the server is on the Server page.
    let dot = move || {
        tones.with(|t| t.get(&id).copied()).map(|tone| {
            let title = match tone {
                "ok" => "Online",
                "err" => "Down, or its host key changed",
                _ => "Needs attention: open its metrics",
            };
            view! { <span class=format!("dot {tone}") title=title aria-label=title></span> }
        })
    };
    let title = format!("{name}\n{address}");
    let sub = format!("{address} \u{b7} {protocol}");
    view! {
        <li
            class="host-row host-card"
            role="treeitem"
            tabindex="0"
            class:selected=selected
            title=title
            style:margin-left=format!("{}px", view::CARD_INDENT * f32::from(depth))
            on:click=move |ev: web_sys::MouseEvent| {
                if ev.shift_key() {
                    return choose(ctx, ws, id, ClickMode::Range);
                }
                if ev.ctrl_key() || ev.meta_key() {
                    return choose(ctx, ws, id, ClickMode::Toggle);
                }
                ctx.chosen.set(None);
                ctx.workspace.set(Some(ws));
                ctx.selected.set(Some(Sel::Host(id)));
            }
            on:dblclick=move |_| {
                if connectable {
                    open_terminal(ctx, ws, id);
                }
            }
            on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                "Enter" if connectable => open_terminal(ctx, ws, id),
                "ContextMenu" => {
                    ev.prevent_default();
                    ctx.menu.set(Some(key_menu(&ev, Target::Host(ws, id))));
                }
                _ => {}
            }
            on:contextmenu=menu
        >
            <div class="line">
                <Show when=choosing>
                    <input
                        type="checkbox"
                        class="host-tick"
                        aria-label=tick_label.clone()
                        prop:checked=ticked
                        on:click=move |ev: web_sys::MouseEvent| ev.stop_propagation()
                        on:dblclick=move |ev: web_sys::MouseEvent| ev.stop_propagation()
                        on:change=move |_| choose(ctx, ws, id, ClickMode::Toggle)
                    />
                </Show>
                {mark}
                <span class="name">{name}</span>
                {dot}
            </div>
            <div class="line sub">
                <div class="addr">{sub}</div>
                <span class="row-tags">{tags}</span>
            </div>
            <div class="card-btns">
                {move || {
                    buttons()
                        .into_iter()
                        .map(|a| card_button(ctx, ws, id, a))
                        .collect_view()
                }}
            </div>
        </li>
    }
}

/// A host card's button: its icon in the text colour, its name as the
/// tooltip (the HostButtons board).
pub(crate) fn card_button(ctx: Ctx, ws: WorkspaceId, id: HostId, a: HostAction) -> impl IntoView {
    // The class names are the browser tests' hooks.
    let (tip, icon, hook) = match a {
        HostAction::Terminal => ("Open a terminal", "i-terminal", "term-btn"),
        HostAction::Files => ("Open files (SFTP)", "i-files", "files-btn"),
        HostAction::Tmux => ("tmux sessions", "i-tmux", "tmux-btn"),
        HostAction::Metrics => ("Open metrics", "i-metrics", "metrics-btn"),
        HostAction::Docker => ("Docker", "i-docker", "docker-btn"),
        HostAction::Services => ("Services", "i-services", "services-btn"),
        HostAction::Tunnels => ("Start tunnels", "i-tunnels", "tunnels-btn"),
        HostAction::More => ("More", "i-more", "more-btn"),
    };
    view! {
        <button
            type="button"
            class=format!("rb {hook}")
            tabindex="-1"
            title=tip
            aria-label=tip
            aria-haspopup=(a == HostAction::More).then_some("menu")
            on:click=move |ev: web_sys::MouseEvent| {
                ev.stop_propagation();
                match a {
                    HostAction::Terminal => show_tool(ctx, ws, id, ToolKind::Terminal),
                    HostAction::Files => open_files(ctx, ws, id),
                    HostAction::Metrics => show_tool(ctx, ws, id, ToolKind::Metrics),
                    HostAction::Tmux | HostAction::Docker | HostAction::Services => {
                        open_tool(ctx, ws, id, a)
                    }
                    // A page can't listen on ports (not offered here).
                    HostAction::Tunnels => {}
                    // The host's menu, under the button; the drawer stays.
                    HostAction::More => {
                        select_target(ctx, Target::Host(ws, id));
                        let (x, y) = below(&ev);
                        ctx.menu.set(Some(Menu { target: Target::Host(ws, id), x, y, up: false }));
                    }
                }
            }
        >
            <span class=format!("mask-ico {icon}") aria-hidden="true"></span>
        </button>
    }
}

/// The bottom-left corner of the clicked element (a menu opens below it).
pub(crate) fn below(ev: &web_sys::MouseEvent) -> (f64, f64) {
    ev.current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .map(|e| {
            let r = e.get_bounding_client_rect();
            (r.left(), r.bottom() + 4.0)
        })
        .unwrap_or((0.0, 0.0))
}

/// The title bar: the workspace picker, the connect box (the palette,
/// which connects to `user@host` too) and, on the right, notifications, the
/// version and the account menu.
#[component]
pub(crate) fn TitleBar() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let name = move || {
        shown_workspace(ctx)
            .and_then(|ws| ctx.with_workspace(ws, |w| w.name().to_string()))
            .unwrap_or_else(|| "Workspace".into())
    };
    let key = if browser::is_mac() {
        "\u{2318}K"
    } else {
        "Ctrl K"
    };
    view! {
        <header class="appbar">
            <button
                type="button"
                class="ws-switch"
                title="Switch workspace"
                aria-haspopup="menu"
                on:click=move |ev: web_sys::MouseEvent| {
                    ev.stop_propagation();
                    let (x, y) = below(&ev);
                    ctx.menu.set(Some(Menu { target: Target::Workspaces, x, y, up: false }));
                }
            >
                <span class="ws-switch-name">{name}</span>
                <span class="ws-pick-arrow" aria-hidden="true">"\u{25be}"</span>
            </button>
            <div class="connect-wrap">
                <button
                    type="button"
                    class="connect-box"
                    title="Connect to a host or user@host, or open a tab or page"
                    on:click=move |_| crate::palette::open(ctx)
                >
                    <span class="mask-ico i-search" aria-hidden="true"></span>
                    <span class="connect-text">"Connect to a host or user@host"</span>
                    <kbd class="connect-key">{key}</kbd>
                </button>
            </div>
            <div class="appbar-end">
                <crate::notices::Bell />
                <crate::admin::VersionBadge />
                <crate::nav::AccountButton />
            </div>
        </header>
    }
}

/// The page tab's title: what the page shows.
fn page_title(ctx: Ctx) -> String {
    match ctx.pane.get() {
        Pane::Empty | Pane::Dashboard => "Dashboard".into(),
        Pane::Discovery => "Discovery".into(),
        Pane::Server => "Server".into(),
        Pane::Scripts => "Scripts".into(),
        Pane::Runs => "Runs".into(),
        Pane::Notices => "Notifications".into(),
        Pane::Credentials => "Credentials".into(),
        Pane::Settings => "Settings".into(),
        Pane::Metrics(h) => ctx
            .with_ws_tracked(|w| w.host(h).map(|h| h.name.clone()))
            .flatten()
            .map_or_else(|| "Metrics".into(), |n| format!("{n} \u{b7} Metrics")),
    }
}

/// The class that colors a tab's mark.
fn mark_class(c: Option<TabColor>) -> &'static str {
    match c {
        None => "",
        Some(TabColor::Red) => "mark-red",
        Some(TabColor::Yellow) => "mark-yellow",
        Some(TabColor::Green) => "mark-green",
        Some(TabColor::Blue) => "mark-blue",
        Some(TabColor::Purple) => "mark-purple",
    }
}

/// The name a session tab shows. A host tab that is not a terminal is named
/// by its host.
pub(crate) fn tab_name(ctx: Ctx, t: &crate::terminal::Tab) -> String {
    if t.is_terminal() || t.editor.is_some() {
        return ctx.terms.label(t);
    }
    let given = ctx.terms.given(t.id);
    given.unwrap_or_else(|| host_name(ctx, t.workspace, t.host))
}

/// A session tab as its row draws it.
#[derive(Clone)]
struct Drawn {
    tab: crate::terminal::Tab,
    current: bool,
    name: String,
    color: Option<TabColor>,
}

impl Drawn {
    fn key(&self) -> (u32, String, TabState, bool, bool, Option<TabColor>) {
        let t = &self.tab;
        (
            t.id,
            self.name.clone(),
            t.state.clone(),
            t.unsaved,
            self.current,
            self.color,
        )
    }
}

/// The session tabs of `pane` (on a phone every pane's) and which is
/// current; in the tab row (`row`) none is while a page is shown.
fn pane_sessions(ctx: Ctx, pane: PaneId, row: bool) -> Vec<Drawn> {
    let terms = ctx.terms;
    let one = terms.phone.get();
    let (ids, active) = terms.bench.with(|b| panes::pane_tabs(b, pane, one));
    let shown = !row || terms.active.get().is_some();
    let all = terms.tabs.get();
    // A host's tools are one tab: the host tab's (the strip switches).
    let active = active.and_then(|t| {
        all.iter()
            .find(|x| TabId(u64::from(x.id)) == t)
            .map(|x| x.parent.unwrap_or(x.id))
    });
    ids.into_iter()
        .filter_map(|t| {
            all.iter()
                .find(|x| TabId(u64::from(x.id)) == t && x.parent.is_none())
                .map(|x| Drawn {
                    tab: x.clone(),
                    current: shown && active == Some(x.id),
                    name: tab_name(ctx, x),
                    color: terms.color(x.id),
                })
        })
        .collect()
}

/// The tabs of `pane`, in its header (#135).
pub(crate) fn pane_tabs(ctx: Ctx, pane: PaneId) -> impl IntoView {
    let terms = ctx.terms;
    view! {
        <nav
            class="pane-tabs"
            aria-label="Tabs of this pane"
            on:wheel=scroll_sideways
            on:dragover=move |ev: web_sys::DragEvent| {
                if terms.dragging.get_untracked().is_some() {
                    ev.prevent_default();
                }
            }
            on:drop=move |ev: web_sys::DragEvent| {
                if let Some(id) = terms.dragging.get_untracked() {
                    ev.prevent_default();
                    terms.dragging.set(None);
                    terms.move_to(id, pane);
                }
            }
        >
            <For
                each=move || pane_sessions(ctx, pane, false)
                key=Drawn::key
                children=move |t| session_tab(ctx, t)
            />
        </nav>
    }
}

/// The tab row: the page's tab, the focused pane's session tabs, the
/// new-tab button, then the Server button, Shared keyboard, the layout
/// picker and Snippets. On a phone it is the whole title bar, with the
/// drawer's button first.
#[component]
pub(crate) fn TabRow() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = ctx.terms;
    // With a split each pane shows its own tabs, and the row names it.
    let split = move || {
        terms
            .bench
            .with(|b| panes::cards(b, terms.phone.get()).then(|| b.split_title()))
            .flatten()
    };
    let tabs = move || {
        if split().is_some() {
            return Vec::new();
        }
        pane_sessions(ctx, terms.bench.with(|b| b.focused()), true)
    };
    let page_shown = move || terms.active.get().is_none();
    let strip: NodeRef<leptos::html::Nav> = NodeRef::new();
    // How many tabs the strip has no room for.
    let hidden = RwSignal::new(0usize);
    let count = move || {
        if let Some(nav) = strip.get_untracked() {
            let n = out_of_view(&nav);
            if n != hidden.get_untracked() {
                hidden.set(n);
            }
        }
    };
    window_event_listener(leptos::ev::resize, move |_| count());
    // The current tab stays in view when the strip is wider than the
    // window (a phone, many tabs).
    Effect::new(move |_| {
        terms.active.track();
        ctx.pane.track();
        terms.tabs.track();
        terms.bench.track();
        hidden.track();
        request_animation_frame(move || {
            for row in tab_rows() {
                show_current_tab(&row);
            }
            count();
        });
    });
    view! {
        <div class="titlebar tabrow">
            <Show when=move || terms.phone.get()>
                <button
                    type="button"
                    class="icon-btn show-side"
                    title="Show the sidebar"
                    aria-label="Show the sidebar"
                    on:click=move |_| ctx.side_open.set(true)
                >
                    {sidebar_icon()}
                </button>
            </Show>
            <nav
                class="tabstrip"
                aria-label="Tabs"
                node_ref=strip
                on:wheel=scroll_sideways
                on:scroll=move |_| count()
            >
                <button
                    type="button"
                    class="tab page-tab"
                    class:current=move || page_shown() && matches!(ctx.pane.get(), Pane::Empty | Pane::Dashboard)
                    title="Dashboard (Ctrl+Shift+0)"
                    on:click=move |_| {
                        ctx.pane.set(Pane::Dashboard);
                        terms.show(None);
                    }
                >
                    {dashboard_icon()}
                    <span class="tab-title">"Dashboard"</span>
                </button>
                <For
                    each=move || ctx.metrics_tabs.get()
                    key=|h| *h
                    children=move |h| metrics_tab(ctx, h)
                />
                <Show when=move || ctx.disc.open.get().is_some()>
                    {discovery_tab(ctx)}
                </Show>
                <Show when=move || split().is_some()>
                    <div class="tab split-tab" class:current=move || !page_shown()>
                        <button
                            type="button"
                            class="tab-name"
                            title="The split terminals"
                            on:click=move |_| terms.show_sessions()
                        >
                            <span class="mask-ico i-side-by-side" aria-hidden="true"></span>
                            <span class="tab-title">{move || split().unwrap_or_default()}</span>
                        </button>
                    </div>
                </Show>
                <For
                    each=tabs
                    key=Drawn::key
                    children=move |t| session_tab(ctx, t)
                />
                <button
                    type="button"
                    class="tab-new"
                    title="Open a host in a new tab"
                    aria-label="Open a host"
                    on:click=move |_| crate::palette::open_new_tab(ctx)
                >
                    "+"
                </button>
            </nav>
            <Show when=move || { hidden.get() > 0 }>
                <button
                    type="button"
                    class="row-btn all-tabs"
                    title="All tabs"
                    aria-label="All tabs"
                    aria-haspopup="menu"
                    on:click=move |ev: web_sys::MouseEvent| {
                        ctx.menu.set(Some(Menu::at(Target::AllTabs, &ev)));
                    }
                >
                    {move || format!("+{} \u{25be}", hidden.get())}
                </button>
            </Show>
            // On a wider screen Server is in the menu.
            <Show when=move || terms.phone.get()>
                <crate::server_page::ServerButton menu=false />
            </Show>
            <crate::terminal::SplitButton />
            <crate::terminal::SharedButton />
            <crate::terminal::LayoutPicker />
            <button
                type="button"
                class="titlebar-btn snippets-toggle"
                class:on=move || terms.commands_shown()
                title="Commands: snippets, scripts and history (Ctrl+Alt+S)"
                aria-label=TITLE
                aria-pressed=move || terms.commands_shown().to_string()
                on:click=move |_| terms.toggle_commands()
            >
                <span class="snippets-glyph" aria-hidden="true">"</>"</span>
                // Only the glyph on a phone.
                <span class="snippets-label">{TITLE}</span>
            </button>
        </div>
    }
}

/// The tab rows on the page: the title bar's and each pane's.
fn tab_rows() -> Vec<web_sys::Element> {
    let found = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.query_selector_all(".tabstrip, .pane-tabs").ok());
    let Some(list) = found else { return Vec::new() };
    (0..list.length())
        .filter_map(|i| list.item(i)?.dyn_into().ok())
        .collect()
}

/// A mouse wheel over a row of tabs moves it sideways.
fn scroll_sideways(ev: web_sys::WheelEvent) {
    let row = ev
        .current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
    if let Some(row) = row
        && ev.delta_x() == 0.0
        && row.scroll_width() > row.client_width()
    {
        ev.prevent_default();
        row.set_scroll_left(row.scroll_left() + ev.delta_y().round() as i32);
    }
}

/// How many session tabs of the strip are not wholly in view.
fn out_of_view(nav: &web_sys::Element) -> usize {
    let row = nav.get_bounding_client_rect();
    let Ok(tabs) = nav.query_selector_all(".session-tab") else {
        return 0;
    };
    (0..tabs.length())
        .filter_map(|i| tabs.item(i)?.dyn_into::<web_sys::Element>().ok())
        .map(|t| t.get_bounding_client_rect())
        .filter(|t| t.left() < row.left() - 2.0 || t.right() > row.right() + 2.0)
        .count()
}

/// Scrolls the tab strip so its current tab is wholly in view.
fn show_current_tab(nav: &web_sys::Element) {
    let Ok(Some(tab)) = nav.query_selector(".tab.current") else {
        return;
    };
    let (n, t) = (
        nav.get_bounding_client_rect(),
        tab.get_bounding_client_rect(),
    );
    let by = if t.left() < n.left() {
        t.left() - n.left()
    } else if t.right() > n.right() {
        t.right() - n.right()
    } else {
        return;
    };
    nav.set_scroll_left(nav.scroll_left() + by.round() as i32);
}

/// A host's Metrics tab: its name, and a close button.
fn metrics_tab(ctx: Ctx, h: HostId) -> impl IntoView {
    let terms = ctx.terms;
    let name = move || {
        ctx.with_ws_tracked(|w| w.host(h).map(|h| h.name.clone()))
            .flatten()
            .unwrap_or_else(|| "Metrics".into())
    };
    let current = move || terms.active.get().is_none() && ctx.pane.get() == Pane::Metrics(h);
    view! {
        <div class="tab metrics-tab" class:current=current>
            <button type="button" class="tab-name" on:click=move |_| ctx.show_metrics(h)>
                {metrics_icon()}
                <span class="tab-title">{name}</span>
                <span class="tab-badge">"METRICS"</span>
            </button>
            <button
                type="button"
                class="tab-close"
                aria-label=move || format!("Close {}", name())
                on:click=move |_| ctx.close_metrics(h)
            >
                "\u{d7}"
            </button>
        </div>
    }
}

/// The Discovery tab: its name, and a close button.
fn discovery_tab(ctx: Ctx) -> impl IntoView {
    let terms = ctx.terms;
    let current = move || terms.active.get().is_none() && ctx.pane.get() == Pane::Discovery;
    view! {
        <div class="tab discovery-tab" class:current=current>
            <button
                type="button"
                class="tab-name"
                on:click=move |_| {
                    ctx.pane.set(Pane::Discovery);
                    terms.show(None);
                }
            >
                {discovery_icon()}
                <span class="tab-title">"Discovery"</span>
            </button>
            <button
                type="button"
                class="tab-close"
                aria-label="Close Discovery"
                on:click=move |_| crate::discovery::close(ctx)
            >
                "\u{d7}"
            </button>
        </div>
    }
}

/// The Discovery tab's mark: a node and its neighbours.
fn discovery_icon() -> impl IntoView {
    view! {
        <svg class="ico tab-glyph" viewBox="0 0 12 12" aria-hidden="true">
            <circle cx="6" cy="6" r="2" fill="currentColor" />
            <circle cx="1.5" cy="1.5" r="1.3" fill="currentColor" />
            <circle cx="10.5" cy="1.5" r="1.3" fill="currentColor" />
            <circle cx="6" cy="10.8" r="1.2" fill="currentColor" />
            <path d="M2.4 2.4 L4.6 4.6 M9.6 2.4 L7.4 4.6 M6 8 L6 9.6" stroke="currentColor" stroke-width="1" />
        </svg>
    }
}

fn metrics_icon() -> impl IntoView {
    view! {
        <svg class="ico tab-glyph" viewBox="0 0 11 10" aria-hidden="true">
            <rect x="0" y="6" width="2.5" height="4" rx="0.5" fill="currentColor" />
            <rect x="4" y="3" width="2.5" height="7" rx="0.5" fill="currentColor" />
            <rect x="8" y="0" width="2.5" height="10" rx="0.5" fill="currentColor" />
        </svg>
    }
}

fn session_tab(ctx: Ctx, drawn: Drawn) -> impl IntoView {
    let Drawn {
        tab: t,
        current,
        name: title,
        color,
    } = drawn;
    let terms = ctx.terms;
    let id = t.id;
    let dot = match t.state {
        TabState::Connecting => "dot busy",
        TabState::Open => "dot ok",
        TabState::Closed(_) => "dot off",
    };
    // An editor (#157): the file's name, then the host's.
    let file = t.editor.clone();
    let host = file.is_some().then(|| host_name(ctx, t.workspace, t.host));
    // Its host too, when the name does not say it.
    let own = host_name(ctx, t.workspace, t.host);
    let tip = file.clone().unwrap_or_else(|| {
        if title.starts_with(&own) {
            title.clone()
        } else {
            format!("{title} \u{b7} {own}")
        }
    });
    let over = RwSignal::new(false);
    let mark = format!("tab session-tab {}", mark_class(color));
    let label = format!("Close {title}");
    let menu = context_menu(ctx, Target::Tab(id));
    view! {
        <div
            class=mark
            class:current=current
            class:marked=color.is_some()
            class:drop-here=move || over.get()
            draggable="true"
            on:dragover=move |ev: web_sys::DragEvent| {
                if terms.dragging.get_untracked().is_some_and(|d| d != id) {
                    ev.prevent_default();
                    over.set(true);
                }
            }
            on:dragleave=move |_| over.set(false)
            on:drop=move |ev: web_sys::DragEvent| {
                over.set(false);
                if let Some(d) = terms.dragging.get_untracked() {
                    ev.prevent_default();
                    ev.stop_propagation();
                    terms.dragging.set(None);
                    terms.drop_on(d, id);
                }
            }
            on:dragstart=move |ev: web_sys::DragEvent| {
                if let Some(d) = ev.data_transfer() {
                    let _ = d.set_data("application/x-opnterm-tab", &id.to_string());
                }
                terms.dragging.set(Some(id));
            }
            on:dragend=move |_| terms.dragging.set(None)
            on:contextmenu=menu
        >
            <button
                type="button"
                class="tab-name"
                on:click=move |_| terms.show_host_tab(id)
                on:dblclick=move |_| ctx.open(Dialog::Rename(Renaming::Tab(id)))
            >
                {if file.is_some() {
                    view! { <span class="tab-lines" aria-hidden="true">"\u{2261}"</span> }.into_any()
                } else {
                    view! { <span class=dot></span> }.into_any()
                }}
                <span class="tab-title" title=tip>{title.clone()}</span>
                {host.map(|h| view! { <span class="tab-host">{h}</span> })}
                {t.unsaved.then(|| view! {
                    <span class="tab-unsaved" title="Not saved" role="img" aria-label="Not saved"></span>
                })}
            </button>
            <button
                type="button"
                class="tab-close"
                aria-label=label
                title="Close"
                on:click=move |_| terms.close(id)
            >
                "\u{d7}"
            </button>
        </div>
    }
}

/// The header of a host's tab (page 6): the host's name and address, and
/// its tool strip. A tool shows in place; the strip scrolls sideways on a
/// narrow screen.
#[component]
pub(crate) fn HostStrip() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = ctx.terms;
    // The shown tab's host and tool, or the host whose Metrics are shown.
    let shown = move || -> Option<(WorkspaceId, HostId, ToolKind, Option<TabState>)> {
        match terms.active.get() {
            Some(id) => terms.tabs.with(|ts| {
                let t = ts.iter().find(|t| t.id == id && t.editor.is_none())?;
                let host_tab = t.parent.unwrap_or(t.id);
                let state = ts
                    .iter()
                    .find(|x| x.id == host_tab)
                    .map(|x| x.state.clone());
                Some((t.workspace, t.host, t.tool(), state))
            }),
            None => match ctx.pane.get() {
                Pane::Metrics(h) => Some((ctx.workspace.get()?, h, ToolKind::Metrics, None)),
                _ => None,
            },
        }
    };
    move || {
        let (ws, host, now, state) = shown()?;
        let terminals = ctx.server.get().is_ready();
        ctx.rev.track();
        let (name, address, tools) = ctx
            .with_workspace(ws, |w| {
                w.host(host).map(|h| {
                    (
                        h.name.clone(),
                        h.address.clone(),
                        view::tool_strip(h.protocol, &h.settings.about.features, true, terminals),
                    )
                })
            })
            .flatten()?;
        if tools.is_empty() {
            return None;
        }
        let dot = match state {
            Some(TabState::Connecting) => "dot busy",
            Some(TabState::Closed(_)) => "dot off",
            _ => "dot ok",
        };
        let label = format!("Tools of {name}");
        Some(view! {
            <div class="host-strip">
                <div class="host-id">
                    <span class=dot></span>
                    <b>{name}</b>
                    <span class="muted small host-address">{address}</span>
                </div>
                <nav class="tool-strip" aria-label=label>
                    {tools
                        .into_iter()
                        .map(|t| view! {
                            <button
                                type="button"
                                class="tool"
                                class:on=t == now
                                aria-current=(t == now).then_some("page")
                                data-tool=t.label()
                                on:click=move |_| show_tool(ctx, ws, host, t)
                            >
                                {t.label()}
                            </button>
                        })
                        .collect_view()}
                </nav>
            </div>
        })
    }
}

/// Where a dragged tab can go: each pane, while a tab is dragged.
#[component]
pub(crate) fn PaneDrops() -> impl IntoView {
    let terms = expect_context::<Terms>();
    let rects = move || {
        terms
            .bench
            .with(|b| panes::shown_rects(b, terms.phone.get()))
            .into_iter()
            .map(|(p, r)| (p.0, r))
            .collect::<Vec<_>>()
    };
    move || {
        terms.dragging.get()?;
        // Under a pane's header: its tabs take a tab dropped on them.
        let split = terms.bench.with(|b| panes::cards(b, terms.phone.get()));
        let head = if split {
            "var(--pane-header-h) + var(--pane-gap) / 2"
        } else {
            "0px"
        };
        Some(
            rects()
                .into_iter()
                .map(|(p, r)| {
                    let over = RwSignal::new(false);
                    view! {
                        <div
                            class="pane-drop"
                            class:over=move || over.get()
                            style:left=format!("{}%", r.x)
                            style:top=format!("calc({}% + {head})", r.y)
                            style:width=format!("{}%", r.w)
                            style:height=format!("calc({}% - {head})", r.h)
                            on:dragover=move |ev: web_sys::DragEvent| {
                                ev.prevent_default();
                                over.set(true);
                            }
                            on:dragleave=move |_| over.set(false)
                            on:drop=move |ev: web_sys::DragEvent| {
                                ev.prevent_default();
                                terms.dragging.set(None);
                                let id = ev
                                    .data_transfer()
                                    .and_then(|d| d.get_data("application/x-opnterm-tab").ok())
                                    .and_then(|v| v.parse::<u32>().ok());
                                if let Some(id) = id {
                                    terms.move_to(id, PaneId(p));
                                }
                            }
                        ></div>
                    }
                })
                .collect_view(),
        )
    }
}

/// The status bar: the shown tab's connection, highlighting and size, or
/// the page's name; sync state and notes on the right.
#[component]
pub(crate) fn StatusBar() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = ctx.terms;
    let tab = move || {
        let id = terms.active.get()?;
        terms.tabs.with(|t| t.iter().find(|t| t.id == id).cloned())
    };
    let connection = move || {
        let t = tab()?;
        let host = ctx
            .with_workspace(t.workspace, |w| {
                w.host(t.host)
                    .map(|h| (view::protocol_label(h.protocol), h.address.clone()))
            })
            .flatten();
        let (proto, address) = host.unwrap_or(("", String::new()));
        let kind = if t.files {
            "SFTP"
        } else if t.editor.is_some() {
            "Editor"
        } else if t.tmux_list.is_some() {
            "tmux sessions"
        } else if t.services {
            "systemd services"
        } else if t.docker {
            "Docker"
        } else {
            proto
        };
        let mut s = if address.is_empty() {
            kind.to_string()
        } else {
            format!("{kind} \u{b7} {address}")
        };
        if let TabState::Closed(_) = t.state {
            s.push_str(" \u{b7} disconnected");
        }
        Some(s)
    };
    let device = move || {
        let id = terms.active.get()?;
        terms
            .styling
            .with(|s| s.get(&id).and_then(|s| s.label.clone()))
            .map(|l| l.trim_start_matches("Highlighting: ").to_string())
    };
    let size = move || {
        let id = terms.active.get()?;
        if tab().is_some_and(|t| !t.is_terminal()) {
            return None;
        }
        terms
            .sizes
            .with(|s| s.get(&id).copied())
            .map(|(c, r)| format!("{c}\u{d7}{r}"))
    };
    let sync = move || {
        if ctx.busy.get() {
            return "Syncing\u{2026}".to_string();
        }
        ctx.with_vault(|v| unsynced_note(v.pending))
            .flatten()
            .unwrap_or_else(|| "Synced".into())
    };
    let server = move || status_text(&ctx.server.get());
    // The front terminal's host: CPU, memory and `/` (#115), asked for
    // every 3 s while the setting is on.
    let look = expect_context::<crate::look::Look>();
    start_host_stats(terms, look);
    let stats = move || {
        if !look.term.get().host_stats {
            return None;
        }
        let id = terms.active.get()?;
        terms.stats.with(|m| m.get(&id).cloned())
    };
    // What sync could not combine, by workspace (the first one's settings
    // list them).
    let conflicts = move || {
        ctx.with_vault(|v| (v.notices.len(), v.notices.first().map(|n| n.workspace)))
            .unwrap_or((0, None))
    };
    view! {
        <footer class="statusbar">
            {move || match connection() {
                Some(c) => view! {
                    <span class="status-item">{c}</span>
                    {device().map(|d| view! { <span class="status-item accent">{d}</span> })}
                }
                .into_any(),
                None => view! { <span class="status-item">{move || page_title(ctx)}</span> }.into_any(),
            }}
            <span class="spacer"></span>
            <Show when=move || ctx.note.get().is_some()>
                <span class="status-item ok" role="status">{move || ctx.note.get()}</span>
            </Show>
            <Show when=move || { conflicts().0 > 0 }>
                <button
                    type="button"
                    class="status-item status-link conflicts"
                    title="Changes sync could not combine: see Settings, Workspaces"
                    on:click=move |_| {
                        if let (_, Some(ws)) = conflicts() {
                            ctx.workspace.set(Some(ws));
                        }
                        ctx.settings(SettingsPage::Workspaces);
                    }
                >
                    {move || match conflicts().0 {
                        1 => "1 conflict".to_string(),
                        n => format!("{n} conflicts"),
                    }}
                </button>
            </Show>
            {move || stats().map(|s| view! {
                <span class="status-item host-stats" title="The host\u{2019}s CPU, memory and root disk">{s}</span>
            })}
            {move || size().map(|s| view! {
                <span class="status-item">{s}</span>
                <span class="status-item">"UTF-8"</span>
            })}
            <Show when=move || terms.active.get().is_none()>
                <span class="status-item" title=server>{sync}</span>
            </Show>
            <a
                class="status-item status-link check-page"
                id="check-page"
                href=crate::text::CHECK_PAGE_URL
                target="_blank"
                rel="noopener noreferrer"
                title="Check from your own computer that this server serves an official build \
                       of this page"
            >
                "Check this page"
            </a>
        </footer>
    }
}

/// Starts asking the front terminal's host for its figures, once for the
/// page's life.
fn start_host_stats(terms: Terms, look: crate::look::Look) {
    thread_local! {
        static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if STARTED.with(|s| s.replace(true)) {
        return;
    }
    leptos::task::spawn_local(async move {
        loop {
            opnterm_web_core::browser::sleep_ms(1_000).await;
            if look.term.get_untracked().host_stats {
                terms.poll_host_stats();
            }
        }
    });
}

/// The page shown when no session tab is: the Dashboard, a host's
/// Metrics or the admin area.
#[component]
pub(crate) fn Page() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    move || match ctx.pane.get() {
        Pane::Empty | Pane::Dashboard => view! {
            <div class="page-body dashboard-page">
                <h1>"Dashboard"</h1>
                <DashboardSide />
                <section class="card dash-hosts">
                    <DashboardTable />
                </section>
            </div>
        }
        .into_any(),
        Pane::Discovery => view! { <crate::discovery::DiscoveryPage /> }.into_any(),
        Pane::Server => view! { <crate::server_page::ServerPage /> }.into_any(),
        Pane::Scripts => view! { <crate::scripts::ScriptsPage /> }.into_any(),
        Pane::Runs => view! { <crate::runs::RunsPage /> }.into_any(),
        Pane::Notices => view! { <crate::notices::NoticesPage /> }.into_any(),
        Pane::Credentials => view! { <crate::credentials::CredentialsPage /> }.into_any(),
        Pane::Settings => view! { <crate::settings::SettingsPageView /> }.into_any(),
        Pane::Metrics(id) => view! {
            <div class="page-host">
                <HostStrip />
                <div class="page-body">
                    <section class="card details metrics-page">
                        <HostMetrics id=id />
                    </section>
                </div>
            </div>
        }
        .into_any(),
    }
}
