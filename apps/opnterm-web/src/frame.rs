// SPDX-License-Identifier: GPL-3.0-or-later
//! The window around the vault, laid out as the apps' window: the sidebar
//! (search, each workspace's folder tree, New host, Credentials and the
//! Settings button), the title bar with the tabs, the page or the sessions,
//! and the status bar. Right-click (or a long press) opens the apps' menus.

use crate::app::{Ctx, Pane, Sel};
use crate::dashboard::{DashboardSide, DashboardTable, HostMetrics, Monitor};
use crate::editors::{
    CredentialEditor, CredentialList, FolderEditor, HostEditor, SnippetEditor, SnippetList,
    WorkspacePane,
};
use crate::terminal::{Place, TabState, Terms, open_host};
use crate::text::{
    TERMINALS_OFF, delete_folder_text, delete_text, notices, status_text, unsynced_note,
};
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_web_core::core::tabs::{PaneId, SplitDir, TabId};
use opnterm_web_core::edit::Change;
use opnterm_web_core::metrics;
use opnterm_web_core::panes;
use opnterm_web_core::view::{self, CopyWhat, Row};
use std::collections::HashMap;
use std::rc::Rc;

/// The sidebar's button that hides it (and the title bar's that shows it):
/// a window with its sidebar.
fn sidebar_icon() -> impl IntoView {
    view! {
        <svg class="ico" viewBox="0 0 16 16" aria-hidden="true">
            <rect x="1.5" y="2.5" width="13" height="11" rx="2" fill="none" stroke="currentColor" />
            <line x1="6" y1="3" x2="6" y2="13" stroke="currentColor" />
        </svg>
    }
}

/// The Settings button: a gear.
fn gear_icon() -> impl IntoView {
    view! {
        <svg class="ico" viewBox="0 0 16 16" aria-hidden="true">
            <path
                d="M13.40 6.51 L15.12 6.92 L15.12 9.08 L13.40 9.49 L12.87 10.76 L13.80 12.27 L12.27 13.80 L10.76 12.87 L9.49 13.40 L9.08 15.12 L6.92 15.12 L6.51 13.40 L5.24 12.87 L3.73 13.80 L2.20 12.27 L3.13 10.76 L2.60 9.49 L0.88 9.08 L0.88 6.92 L2.60 6.51 L3.13 5.24 L2.20 3.73 L3.73 2.20 L5.24 3.13 L6.51 2.60 L6.92 0.88 L9.08 0.88 L9.49 2.60 L10.76 3.13 L12.27 2.20 L13.80 3.73 L12.87 5.24 Z"
                fill="none"
                stroke="currentColor"
                stroke-linejoin="round"
            />
            <circle cx="8" cy="8" r="2.4" fill="none" stroke="currentColor" />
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
    /// The Settings button's menu.
    Settings,
}

/// An open menu: what it is for and where (the page's coordinates); `up`
/// opens it above the point (the Settings button sits at the bottom).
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
        Target::Tab(_) | Target::Settings => {}
    }
}

/// Shows a page (not the sessions), closing the sidebar on a phone.
pub(crate) fn show_page(ctx: Ctx, pane: Pane) {
    ctx.pane.set(pane);
    ctx.terms.show(None);
    leave_drawer(ctx);
}

/// On a phone the sidebar is a drawer: it closes once something is opened.
fn leave_drawer(ctx: Ctx) {
    if ctx.terms.phone.get_untracked() {
        ctx.side_open.set(false);
    }
}

fn open_terminal(ctx: Ctx, ws: WorkspaceId, host: HostId) {
    ctx.workspace.set(Some(ws));
    ctx.selected.set(Some(Sel::Host(host)));
    open_host(ctx, ctx.terms, ws, host, Place::Here);
    leave_drawer(ctx);
}

fn open_files(ctx: Ctx, ws: WorkspaceId, host: HostId) {
    ctx.workspace.set(Some(ws));
    ctx.selected.set(Some(Sel::Host(host)));
    crate::files::open_files(ctx, ctx.terms, ws, host, Place::Here);
    leave_drawer(ctx);
}

/// A host's or folder's name, for confirmations.
fn host_name(ctx: Ctx, ws: WorkspaceId, h: HostId) -> String {
    ctx.with_workspace(ws, |w| w.host(h).map(|h| h.name.clone()))
        .flatten()
        .unwrap_or_default()
}

fn delete_host(ctx: Ctx, ws: WorkspaceId, h: HostId) {
    if !browser::confirm(&delete_text("host", &host_name(ctx, ws, h))) {
        return;
    }
    ctx.change(Change::Delete(ws, h.0), move |r| match r {
        Ok(()) => {
            if ctx.selected.get_untracked() == Some(Sel::Host(h)) {
                ctx.selected.set(None);
            }
            if matches!(ctx.pane.get_untracked(), Pane::EditHost { id: Some(x), .. } | Pane::Metrics(x) if x == h)
            {
                ctx.pane.set(Pane::Empty);
            }
        }
        Err(e) => ctx.error.set(Some(format!("Not deleted: {e}."))),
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
    if !browser::confirm(&delete_folder_text(&name, folders, hosts)) {
        return;
    }
    ctx.change(Change::DeleteFolder(ws, f), move |r| match r {
        Ok(()) => {
            if ctx.selected.get_untracked() == Some(Sel::Folder(f)) {
                ctx.selected.set(None);
            }
            if matches!(ctx.pane.get_untracked(), Pane::EditFolder { id: Some(x), .. } if x == f) {
                ctx.pane.set(Pane::Empty);
            }
        }
        Err(e) => ctx.error.set(Some(format!("Not deleted: {e}."))),
    });
}

/// Opens tab `id`'s host again beside or below it.
fn split(ctx: Ctx, id: u32, dir: SplitDir) {
    let terms = ctx.terms;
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
    } else {
        open_host(ctx, terms, t.workspace, t.host, Place::Split(pane, dir));
    }
}

/// One line of a menu.
enum Item {
    Act {
        label: String,
        danger: bool,
        act: Rc<dyn Fn()>,
    },
    Text(String),
    Skin,
    Line,
}

fn act(label: impl Into<String>, f: impl Fn() + 'static) -> Item {
    Item::Act {
        label: label.into(),
        danger: false,
        act: Rc::new(f),
    }
}

fn danger(label: impl Into<String>, f: impl Fn() + 'static) -> Item {
    Item::Act {
        label: label.into(),
        danger: true,
        act: Rc::new(f),
    }
}

fn items(ctx: Ctx, target: Target) -> Vec<Item> {
    let terms = ctx.terms;
    let terminals = ctx.server.get_untracked().browser_terminals();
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
            }
            out.push(act("Open metrics", move || {
                ctx.workspace.set(Some(ws));
                show_page(ctx, Pane::Metrics(h));
            }));
            out.push(Item::Line);
            out.push(act("Edit\u{2026}", move || {
                ctx.workspace.set(Some(ws));
                show_page(
                    ctx,
                    Pane::EditHost {
                        id: Some(h),
                        folder: None,
                    },
                );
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
            out.push(Item::Line);
            out.push(danger("Delete\u{2026}", move || delete_host(ctx, ws, h)));
            out
        }
        Target::Folder(ws, f) => vec![
            act("New host", move || {
                ctx.workspace.set(Some(ws));
                show_page(
                    ctx,
                    Pane::EditHost {
                        id: None,
                        folder: Some(f),
                    },
                );
            }),
            act("New folder", move || {
                ctx.workspace.set(Some(ws));
                show_page(
                    ctx,
                    Pane::EditFolder {
                        id: None,
                        parent: Some(f),
                    },
                );
            }),
            act("Folder settings\u{2026}", move || {
                ctx.workspace.set(Some(ws));
                show_page(
                    ctx,
                    Pane::EditFolder {
                        id: Some(f),
                        parent: None,
                    },
                );
            }),
            Item::Line,
            danger("Delete\u{2026}", move || delete_folder(ctx, ws, f)),
        ],
        Target::Workspace(ws) => vec![
            act("New host", move || {
                ctx.workspace.set(Some(ws));
                show_page(
                    ctx,
                    Pane::EditHost {
                        id: None,
                        folder: None,
                    },
                );
            }),
            act("New folder", move || {
                ctx.workspace.set(Some(ws));
                show_page(
                    ctx,
                    Pane::EditFolder {
                        id: None,
                        parent: None,
                    },
                );
            }),
            act("Workspace settings\u{2026}", move || {
                ctx.workspace.set(Some(ws));
                show_page(ctx, Pane::Workspace);
            }),
        ],
        Target::Tab(id) => {
            let mut out = Vec::new();
            if !terms.phone.get_untracked() {
                out.push(act("Split right", move || {
                    split(ctx, id, SplitDir::Horizontal)
                }));
                out.push(act("Split down", move || {
                    split(ctx, id, SplitDir::Vertical)
                }));
            }
            out.push(act("Pick for snippets (Ctrl-click)", move || {
                terms.toggle_selected(id)
            }));
            out.push(Item::Line);
            out.push(act("Close", move || terms.close(id)));
            out
        }
        Target::Settings => {
            let admin = ctx
                .account
                .with_value(|a| a.as_ref().is_some_and(|a| a.user().is_admin));
            let email = ctx
                .account
                .with_value(|a| a.as_ref().map(|a| a.user().email))
                .unwrap_or_default();
            let mut out = vec![
                Item::Text(email),
                act("Account\u{2026}", move || ctx.account_open.set(true)),
                act("Passkey\u{2026}", move || ctx.passkey_open.set(true)),
                act("Snippets\u{2026}", move || show_page(ctx, Pane::Snippets)),
                act("Workspace settings\u{2026}", move || {
                    show_page(ctx, Pane::Workspace)
                }),
            ];
            if admin {
                out.push(act("Server admin\u{2026}", move || {
                    show_page(ctx, Pane::Admin)
                }));
            }
            out.push(Item::Skin);
            out.push(act("Sync now", move || {
                leptos::task::spawn_local(ctx.sync())
            }));
            out.push(Item::Line);
            out.push(act("Lock", move || ctx.lock()));
            out.push(act("Sign out", move || {
                leptos::task::spawn_local(ctx.sign_out())
            }));
            out.push(Item::Text(format!(
                "OpnTerm Web {}",
                opnterm_web_core::VERSION
            )));
            out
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
                Item::Skin => 40.0,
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
                Item::Act { label, danger, act } => view! {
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
                Item::Text(t) => view! { <div class="menu-text">{t}</div> }.into_any(),
                Item::Skin => view! {
                    <label class="menu-skin">
                        "Skin"
                        <crate::look::SkinPicker />
                    </label>
                }
                .into_any(),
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
                    .map(|r| (r.host, if r.stale { "warn" } else { r.badge.tone() }))
                    .collect()
            })
            .unwrap_or_default(),
        _ => HashMap::new(),
    })
}

/// The sidebar: the title and its hide button, the search, every
/// workspace's tree, and New host, Credentials and Settings at the foot.
#[component]
pub(crate) fn Sidebar() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let monitor = expect_context::<Monitor>();
    crate::dashboard::poll(ctx, monitor);
    let terms = ctx.terms;
    let sections = move || {
        let filter = ctx.filter.get();
        let expanded = ctx.expanded.get();
        ctx.with_vault(|v| {
            v.workspaces
                .iter()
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
    let terminals = move || ctx.server.get().browser_terminals();
    let shortcut = if browser::is_mac() {
        "Search hosts  \u{21e7}\u{2318}K"
    } else {
        "Search hosts  Ctrl+Shift+K"
    };
    // No keyboard shortcut to show on a phone.
    let placeholder = move || {
        if terms.phone.get() {
            "Search hosts"
        } else {
            shortcut
        }
    };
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
            <div class="side-title">
                <span class="brand">"OpnTerm"</span>
                <span class="spacer"></span>
                <button
                    type="button"
                    class="icon-btn"
                    title="Hide the sidebar"
                    aria-label="Hide the sidebar"
                    on:click=move |_| ctx.side_open.set(false)
                >
                    {sidebar_icon()}
                </button>
            </div>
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
            <div class="side-tree" role="tree">
                {move || {
                    let terminals = terminals();
                    sections()
                        .into_iter()
                        .map(|(ws, name, rows)| section(ctx, ws, name, rows, tones, terminals))
                        .collect_view()
                }}
                <Show when=move || sections().iter().all(|(_, _, r)| r.is_empty())>
                    <p class="side-empty">
                        {move || {
                            if ctx.busy.get() {
                                "Loading\u{2026}"
                            } else if ctx.filter.get().trim().is_empty() {
                                "No hosts yet. Add one with New host."
                            } else {
                                "No hosts match."
                            }
                        }}
                    </p>
                </Show>
                <crate::running::RunningOnServer />
                <crate::kept::KeptOnServer />
                <Show when=move || !terminals()>
                    <p class="side-note terminals-off">{TERMINALS_OFF}</p>
                </Show>
                {move || {
                    notes()
                        .into_iter()
                        .map(|n| view! { <p class="side-note">{n}</p> })
                        .collect_view()
                }}
            </div>
            <div class="side-foot">
                <button
                    type="button"
                    class="new-host"
                    on:click=move |_| show_page(ctx, Pane::EditHost { id: None, folder: here() })
                >
                    "+ New host"
                </button>
                <button
                    type="button"
                    class="ghost"
                    class:current=move || {
                        terms.active.get().is_none()
                            && matches!(ctx.pane.get(), Pane::Credentials | Pane::Credential(_))
                    }
                    on:click=move |_| show_page(ctx, Pane::Credentials)
                >
                    "Credentials"
                </button>
                <span class="spacer"></span>
                <button
                    type="button"
                    class="icon-btn settings"
                    title="Settings"
                    aria-label="Settings"
                    aria-haspopup="menu"
                    on:click=move |ev: web_sys::MouseEvent| {
                        ev.stop_propagation();
                        let (x, y) = anchor(&ev);
                        ctx.menu.set(Some(Menu { target: Target::Settings, x, y, up: true }));
                    }
                >
                    {gear_icon()}
                </button>
            </div>
        </aside>
    }
}

/// The top-left corner of the clicked element.
fn anchor(ev: &web_sys::MouseEvent) -> (f64, f64) {
    use wasm_bindgen::JsCast;
    ev.current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .map(|e| {
            let r = e.get_bounding_client_rect();
            (r.left(), r.top() - 4.0)
        })
        .unwrap_or((0.0, 0.0))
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
    }
}

fn indent(depth: u8) -> String {
    format!("{}px", 8 + 18 * u32::from(depth))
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
                on:click=move |_| {
                    ctx.workspace.set(Some(ws));
                    show_page(ctx, Pane::EditFolder { id: None, parent: None });
                }
            >
                "+"
            </button>
        </div>
        <ul class="side-list" role="group">
            {rows
                .into_iter()
                .map(|r| match r {
                    Row::Folder { id, depth, name, expanded, sort } => {
                        folder_row(ctx, ws, id, depth, name, expanded, sort).into_any()
                    }
                    Row::Host { id, depth, name, address, protocol, badge } => host_row(
                        ctx, ws, id, depth, name, address, protocol, badge, tones, terminals,
                    )
                    .into_any(),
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

fn folder_row(
    ctx: Ctx,
    ws: WorkspaceId,
    id: FolderId,
    depth: u8,
    name: String,
    expanded: bool,
    sort: &'static str,
) -> impl IntoView {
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
            <span class="glyph-folder"></span>
            <span class="folder-name">{name}</span>
            <span class="sort">{sort}</span>
        </li>
    }
}

/// A menu for a keyboard's Menu key: at the focused row.
fn key_menu(ev: &web_sys::KeyboardEvent, target: Target) -> Menu {
    use wasm_bindgen::JsCast;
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
    badge: Option<&'static str>,
    tones: Memo<HashMap<HostId, &'static str>>,
    terminals: bool,
) -> impl IntoView {
    let menu = context_menu(ctx, Target::Host(ws, id));
    let selected = move || ctx.selected.get() == Some(Sel::Host(id));
    let connectable = terminals && (protocol == "SSH" || protocol == "Telnet");
    let files = terminals && protocol == "SSH";
    let monitored = move || tones.with(|t| t.contains_key(&id));
    let dot = move || {
        tones
            .with(|t| t.get(&id).copied())
            .map(|tone| view! { <span class=format!("dot {tone}")></span> })
    };
    let title = format!("{name}\n{address}");
    view! {
        <li
            class="host-row"
            role="treeitem"
            tabindex="0"
            class:selected=selected
            title=title
            style:padding-left=indent(depth)
            on:click=move |_| {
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
                <span class="name">{name}</span>
                {badge.map(|b| view! {
                    <span
                        class="tag-server"
                        title="Server sessions: the server runs this host\u{2019}s sessions when it can be reached"
                    >
                        {b}
                    </span>
                })}
                <span class="proto">{protocol}</span>
                {dot}
            </div>
            <div class="addr">{address}</div>
            <div class="row-btns">
                {connectable.then(|| view! {
                    <button
                        type="button"
                        class="rb term-btn"
                        tabindex="-1"
                        title="Open a terminal"
                        aria-label="Open a terminal"
                        on:click=move |ev| {
                            ev.stop_propagation();
                            open_terminal(ctx, ws, id);
                        }
                    >
                        ">_"
                    </button>
                })}
                {files.then(|| view! {
                    <button
                        type="button"
                        class="rb files-btn"
                        tabindex="-1"
                        title="Open files (SFTP)"
                        aria-label="Open files"
                        on:click=move |ev| {
                            ev.stop_propagation();
                            open_files(ctx, ws, id);
                        }
                    >
                        <span class="glyph-folder"></span>
                    </button>
                })}
                <Show when=monitored>
                    <button
                        type="button"
                        class="rb metrics-btn"
                        tabindex="-1"
                        title="Open metrics"
                        aria-label="Open metrics"
                        on:click=move |ev| {
                            ev.stop_propagation();
                            ctx.workspace.set(Some(ws));
                            show_page(ctx, Pane::Metrics(id));
                        }
                    >
                        <span class="glyph-metrics"></span>
                    </button>
                </Show>
            </div>
        </li>
    }
}

/// The page tab's title: what the page shows.
fn page_title(ctx: Ctx) -> String {
    match ctx.pane.get() {
        Pane::Empty | Pane::Dashboard => "Dashboard".into(),
        Pane::Metrics(h) => ctx
            .with_ws_tracked(|w| w.host(h).map(|h| h.name.clone()))
            .flatten()
            .map_or_else(|| "Metrics".into(), |n| format!("{n} \u{b7} Metrics")),
        Pane::EditHost { id: Some(_), .. } => "Edit host".into(),
        Pane::EditHost { id: None, .. } => "New host".into(),
        Pane::EditFolder { id: Some(_), .. } => "Folder settings".into(),
        Pane::EditFolder { id: None, .. } => "New folder".into(),
        Pane::Credentials | Pane::Credential(_) => "Credentials".into(),
        Pane::Snippets | Pane::Snippet(_) => "Snippets".into(),
        Pane::Workspace => "Workspace settings".into(),
        Pane::Admin => "Server admin".into(),
    }
}

/// The title bar: the page's tab, the focused pane's session tabs, the
/// new-tab button, and Snippets.
#[component]
pub(crate) fn TitleBar() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = ctx.terms;
    let tabs = move || {
        let one = terms.phone.get();
        let pane = terms.bench.with(|b| b.focused());
        let (ids, active) = terms.bench.with(|b| panes::pane_tabs(b, pane, one));
        let selected = terms.bench.with(|b| b.selected());
        let shown = terms.active.get().is_some();
        let all = terms.tabs.get();
        ids.into_iter()
            .filter_map(|t| {
                all.iter()
                    .find(|x| TabId(u64::from(x.id)) == t)
                    .map(|x| (x.clone(), shown && active == Some(t), selected.contains(&t)))
            })
            .collect::<Vec<_>>()
    };
    let page_shown = move || terms.active.get().is_none();
    let sessions = move || !terms.tabs.with(Vec::is_empty);
    view! {
        <div class="titlebar">
            <Show when=move || !ctx.side_open.get() || terms.phone.get()>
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
            <nav class="tabstrip" aria-label="Tabs">
                <button
                    type="button"
                    class="tab page-tab"
                    class:current=page_shown
                    title="The page; click again for the Dashboard"
                    on:click=move |_| {
                        if page_shown() {
                            ctx.pane.set(Pane::Dashboard);
                        } else {
                            terms.show(None);
                        }
                    }
                >
                    {dashboard_icon()}
                    <span class="tab-title">{move || page_title(ctx)}</span>
                </button>
                <For
                    each=tabs
                    key=|(t, a, s)| (t.id, t.title.clone(), t.state.clone(), *a, *s)
                    children=move |(t, active, picked)| session_tab(ctx, t, active, picked)
                />
                <button
                    type="button"
                    class="tab-new"
                    title="Open a host: search the sidebar (Ctrl+Shift+K)"
                    aria-label="Open a host"
                    on:click=move |_| focus_search(ctx)
                >
                    "+"
                </button>
            </nav>
            <Show when=sessions>
                <button
                    type="button"
                    class="titlebar-btn snippets-toggle"
                    class:on=move || terms.snippets_open.get() && !page_shown()
                    aria-pressed=move || (terms.snippets_open.get() && !page_shown()).to_string()
                    on:click=move |_| {
                        if page_shown() {
                            terms.snippets_open.set(true);
                            terms.show_sessions();
                        } else {
                            terms.snippets_open.update(|o| *o = !*o);
                        }
                    }
                >
                    "</> Snippets"
                </button>
            </Show>
        </div>
    }
}

/// Shows the sidebar and puts the cursor in its search.
pub(crate) fn focus_search(ctx: Ctx) {
    use wasm_bindgen::JsCast;
    ctx.side_open.set(true);
    set_timeout(
        || {
            if let Some(el) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id("host-search"))
                .and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
            {
                let _ = el.focus();
                el.select();
            }
        },
        std::time::Duration::from_millis(0),
    );
}

fn session_tab(ctx: Ctx, t: crate::terminal::Tab, active: bool, picked: bool) -> impl IntoView {
    let terms = ctx.terms;
    let id = t.id;
    let dot = match t.state {
        TabState::Connecting => "dot busy",
        TabState::Open => "dot ok",
        TabState::Closed(_) => "dot off",
    };
    let label = format!("Close {}", t.title);
    let menu = context_menu(ctx, Target::Tab(id));
    view! {
        <div
            class="tab"
            class:current=active
            class:picked=picked
            draggable="true"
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
                <span class="tab-title">{t.title.clone()}</span>
                {t.files.then(|| view! { <span class="tab-badge">"FILES"</span> })}
                {t.server.is_some().then(|| view! {
                    <span
                        class="tag-server"
                        title="Runs on the server: closing this tab leaves it running"
                    >
                        "Server"
                    </span>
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
                            style:top=format!("{}%", r.y)
                            style:width=format!("{}%", r.w)
                            style:height=format!("{}%", r.h)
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
        let kind = if t.files { "SFTP" } else { proto };
        let mut s = if address.is_empty() {
            kind.to_string()
        } else {
            format!("{kind} \u{b7} {address}")
        };
        if t.server.is_some() {
            s.push_str(" \u{b7} on the server");
        }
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
        if tab().is_some_and(|t| t.files) {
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
                    title="Changes sync could not combine: see Workspace settings"
                    on:click=move |_| {
                        if let (_, Some(ws)) = conflicts() {
                            ctx.workspace.set(Some(ws));
                        }
                        show_page(ctx, Pane::Workspace);
                    }
                >
                    {move || match conflicts().0 {
                        1 => "1 conflict".to_string(),
                        n => format!("{n} conflicts"),
                    }}
                </button>
            </Show>
            {move || size().map(|s| view! {
                <span class="status-item">{s}</span>
                <span class="status-item">"UTF-8"</span>
            })}
            <Show when=move || terms.active.get().is_none()>
                <span class="status-item" title=server>{sync}</span>
            </Show>
        </footer>
    }
}

/// The page shown when no session tab is: the Dashboard, a host's
/// Metrics, an editor, Credentials, Snippets, Workspace settings or the
/// admin area.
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
        Pane::Metrics(id) => view! {
            <div class="page-body">
                <section class="card details">
                    <HostMetrics id=id />
                </section>
            </div>
        }
        .into_any(),
        Pane::EditHost { id, folder } => view! {
            <div class="page-body">
                <section class="card details editor-card">
                    <HostEditor id=id folder=folder />
                </section>
            </div>
        }
        .into_any(),
        Pane::EditFolder { id, parent } => view! {
            <div class="page-body">
                <section class="card details editor-card">
                    <FolderEditor id=id parent=parent />
                </section>
            </div>
        }
        .into_any(),
        Pane::Credentials | Pane::Credential(_) => view! {
            <div class="page-body split-page">
                <aside class="card list">
                    <h2>"Credentials"</h2>
                    <CredentialList />
                </aside>
                <section class="card details">
                    {move || match ctx.pane.get() {
                        Pane::Credential(id) => view! { <CredentialEditor id=id /> }.into_any(),
                        _ => view! {
                            <p class="muted">"Choose a credential to edit it, or add a new one."</p>
                        }
                        .into_any(),
                    }}
                </section>
            </div>
        }
        .into_any(),
        Pane::Snippets | Pane::Snippet(_) => view! {
            <div class="page-body split-page">
                <aside class="card list">
                    <h2>"Snippets"</h2>
                    <SnippetList />
                </aside>
                <section class="card details">
                    {move || match ctx.pane.get() {
                        Pane::Snippet(id) => view! { <SnippetEditor id=id /> }.into_any(),
                        _ => view! {
                            <p class="muted">"Choose a snippet to edit it, or add a new one."</p>
                        }
                        .into_any(),
                    }}
                </section>
            </div>
        }
        .into_any(),
        Pane::Workspace => view! {
            <div class="page-body">
                <section class="card details editor-card">
                    <WorkspacePane />
                </section>
            </div>
        }
        .into_any(),
        Pane::Admin => view! {
            <div class="page-body">
                <crate::admin::AdminArea />
            </div>
        }
        .into_any(),
    }
}
