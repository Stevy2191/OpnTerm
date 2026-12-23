// SPDX-License-Identifier: GPL-3.0-or-later
//! The split-pane area. Each pane shows its active tab's terminal, or a
//! placeholder (the tab's title, or why it could not start) until one exists.
//! With several panes each is a card with a header (mockups
//! `DesktopSplit.dc.html`, `SharedKeyboard.dc.html`), and while the shared
//! keyboard is on a reminder strip sits above them.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, CursorStyle, DragMoveEvent, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, SharedString, Styled,
    Window, div, prelude::*, px, relative,
};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::main_layout::{PANE_GAP, PANE_HEADER, PANE_RADIUS};
use opnterm_state::{Layout, PaneId, SharedNote, SplitDir, Tab, TabId, TabKind, Workbench};

use crate::files::FilesView;
use crate::terminal_view::TerminalView;
use crate::theme::Theme;

/// Terminal and Files views by tab, and messages for tabs that have none.
#[derive(Clone, Default)]
pub struct PaneContent {
    pub terminals: HashMap<TabId, Entity<TerminalView>>,
    pub files: HashMap<TabId, Entity<FilesView>>,
    /// Pickers of new panes (#133).
    pub choosers: HashMap<TabId, Entity<crate::palette::Palette>>,
    /// A host dropped from the list on a pane: opens there.
    pub on_host_drop: Option<OnHostDrop>,
    pub tmux: HashMap<TabId, Entity<crate::tmux_view::TmuxView>>,
    /// Services tabs (#107).
    pub services: HashMap<TabId, Entity<crate::services_view::ServicesView>>,
    /// Docker tabs (#106).
    pub docker: HashMap<TabId, Entity<crate::docker_view::DockerView>>,
    pub messages: HashMap<TabId, String>,
    /// Each tab's page, as a place for the keyboard: a page without one of
    /// its own (Settings, say) is focused here, and the window can tell
    /// whether the keyboard is inside a page.
    pub page_focus: HashMap<TabId, FocusHandle>,
    /// The tool strips of host tabs, by the tab each entry leads with.
    pub strips: HashMap<TabId, crate::tool_strip::ToolStrip>,
    /// What picking a tool in a strip does (the Shell shows or opens it).
    pub on_tool: Option<crate::tool_strip::OnTool>,
    /// The window's Dashboard (shown by its Dashboard tab).
    pub dashboard: Option<Entity<crate::dashboard::DashboardView>>,
    /// Metrics tabs' pages by tab.
    pub metrics: HashMap<TabId, Entity<crate::metrics_page::MetricsView>>,
    /// The Discovery tab's view (one per window), by tab.
    pub discovery: HashMap<TabId, Entity<crate::discovery::DiscoveryView>>,
    /// The Nmap tab's page (one per window), by tab.
    pub nmap: HashMap<TabId, Entity<crate::nmap_view::NmapView>>,
    /// The Server tab's view (one per window), by tab (#86).
    pub server: HashMap<TabId, Entity<crate::workspace_settings::WorkspacesPane>>,
    /// The Scripts tab's view (one per window), by tab (#18).
    pub scripts: HashMap<TabId, Entity<crate::library_view::LibraryView>>,
    /// The Runs tab's view (one per window), by tab (#19).
    pub runs: HashMap<TabId, Entity<crate::runs_view::RunsView>>,
    /// The Credentials tab's page (one per window), by tab.
    pub credentials: HashMap<TabId, Entity<crate::credentials::CredentialsView>>,
    /// The Settings tab's page (one per window), by tab.
    pub settings: HashMap<TabId, Entity<crate::settings::SettingsView>>,
}

/// Opens a host in a pane: as a tab of it, or in a new pane on the side
/// given (`true`: before it).
pub type OnHostDrop = Rc<dyn Fn(WorkspaceId, HostId, PaneId, Option<(SplitDir, bool)>, &mut App)>;

/// What is dragged over the panes.
#[derive(Clone, Copy)]
enum Dragging {
    Tab(TabId),
    Host,
}

impl PaneContent {
    /// The focus handle of tab `t`'s own view, if its kind has one.
    pub fn view_focus(&self, t: TabId, wb: &Workbench, cx: &App) -> Option<FocusHandle> {
        if let Some(v) = self.terminals.get(&t) {
            return Some(v.focus_handle(cx));
        }
        if wb.tab(t).is_some_and(|t| t.kind == TabKind::Dashboard) {
            return self.dashboard.as_ref().map(|v| v.focus_handle(cx));
        }
        self.files
            .get(&t)
            .map(|v| v.focus_handle(cx))
            .or_else(|| self.choosers.get(&t).map(|v| v.focus_handle(cx)))
            .or_else(|| self.metrics.get(&t).map(|v| v.focus_handle(cx)))
            .or_else(|| self.discovery.get(&t).map(|v| v.focus_handle(cx)))
            .or_else(|| self.nmap.get(&t).map(|v| v.focus_handle(cx)))
    }
}

/// Where the keyboard is, for [`moves_to_page`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardAt {
    /// On the window or a page's background: typing goes nowhere.
    Nowhere,
    /// On something in the active tab's page.
    InPage,
    /// On something else: a panel's field, or another tab's page.
    Elsewhere,
}

/// Whether the keyboard moves to the active tab's page: always from
/// nowhere, and from elsewhere when the active tab changed. What was
/// clicked in the page (a field in another pane) keeps it.
pub fn moves_to_page(tab_changed: bool, at: KeyboardAt) -> bool {
    match at {
        KeyboardAt::Nowhere => true,
        KeyboardAt::InPage => false,
        KeyboardAt::Elsewhere => tab_changed,
    }
}

/// Renders a [`Workbench`] layout: pane cards 6 px apart, or one pane.
#[derive(IntoElement)]
pub struct PaneView {
    workbench: Entity<Workbench>,
    content: Rc<PaneContent>,
}

impl PaneView {
    pub fn new(workbench: Entity<Workbench>, content: Rc<PaneContent>) -> Self {
        PaneView { workbench, content }
    }
}

struct Ctx<'a> {
    wb: &'a Workbench,
    entity: &'a Entity<Workbench>,
    theme: &'a Theme,
    split: bool,
    content: &'a PaneContent,
    /// The panes in the shared keyboard group.
    group: Vec<PaneId>,
    /// The pane that fills the window, if one does.
    full: Option<PaneId>,
    /// Pane headers show the shared keyboard badge (more than two
    /// terminal panes, sharing on).
    badges: bool,
    /// The tab being dragged from the tab row, if any: panes show where
    /// it can be dropped.
    drag: Option<Dragging>,
}

fn render_layout(l: &Layout, cx: &Ctx) -> AnyElement {
    match l {
        Layout::Split { dir, ratio, a, b } => {
            let first = div().flex().min_w_0().min_h_0().flex_shrink_0();
            let first = match dir {
                SplitDir::Horizontal => first.h_full().w(relative(*ratio)),
                SplitDir::Vertical => first.w_full().h(relative(*ratio)),
            };
            // Pane cards sit apart on the sidebar colour; the gap between
            // them is dragged to resize.
            let after = opnterm_state::first_pane(b);
            let dir = *dir;
            let entity = cx.entity.clone();
            let container = div()
                .relative()
                .on_drag_move(move |e: &DragMoveEvent<DraggedDivider>, _, cx| {
                    if e.drag(cx).0 != after {
                        return;
                    }
                    let at = e.event.position - e.bounds.origin;
                    let (at, total) = match dir {
                        SplitDir::Horizontal => (at.x, e.bounds.size.width),
                        SplitDir::Vertical => (at.y, e.bounds.size.height),
                    };
                    entity.update(cx, |w, cx| {
                        w.drag_divider(after, f32::from(at), f32::from(total));
                        cx.notify();
                    });
                })
                .flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .gap(px(PANE_GAP));
            let container = match dir {
                SplitDir::Horizontal => container.flex_row(),
                SplitDir::Vertical => container.flex_col(),
            };
            container
                .child(first.child(render_layout(a, cx)))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(render_layout(b, cx)),
                )
                .child(divider(dir, *ratio, after, cx))
                .into_any_element()
        }
        Layout::Pane { id, active, .. } => {
            let body = with_strip(pane_body(*id, *active, cx), *active, cx);
            let pane = if cx.split && !cx.wb.page_is_full() {
                pane_card(*id, *active, body, cx)
            } else {
                body
            };
            match cx.drag {
                Some(Dragging::Tab(tab)) => with_drop_zones(*id, tab, pane, cx),
                Some(Dragging::Host) => with_host_zones(*id, pane, cx),
                None => pane,
            }
        }
    }
}

/// The divider before this pane, being dragged.
struct DraggedDivider(PaneId);

/// What follows the pointer while a divider is dragged: nothing.
struct NoPreview;

impl gpui::Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

/// How far the divider's handle reaches over the panes on both sides.
const DIVIDER_REACH: f32 = 2.0;

/// The handle in the gap before the pane `after`: dragged it resizes both
/// sides, double-clicked it makes them equal.
fn divider(dir: SplitDir, ratio: f32, after: PaneId, cx: &Ctx) -> AnyElement {
    let accent = cx.theme.accent;
    let entity = cx.entity.clone();
    let thick = px(PANE_GAP + 2.0 * DIVIDER_REACH);
    let (cursor, handle) = match dir {
        SplitDir::Horizontal => (
            CursorStyle::ResizeLeftRight,
            div()
                .left(relative(ratio))
                .ml(px(-DIVIDER_REACH))
                .top_0()
                .h_full()
                .w(thick),
        ),
        SplitDir::Vertical => (
            CursorStyle::ResizeUpDown,
            div()
                .top(relative(ratio))
                .mt(px(-DIVIDER_REACH))
                .left_0()
                .w_full()
                .h(thick),
        ),
    };
    handle
        .id(("pane-divider", after.0))
        .absolute()
        .occlude()
        .rounded(px(3.0))
        .cursor(cursor)
        .hover(|s| s.bg(accent.opacity(0.35)))
        .on_drag(DraggedDivider(after), |_, _, _, cx| {
            // Not a tab: the panes show no drop zones.
            cx.set_global(crate::tabs::TabDrag::None);
            cx.new(|_| NoPreview)
        })
        .on_click(move |ev, _, cx| {
            cx.stop_propagation();
            if ev.click_count() == 2 {
                entity.update(cx, |w, cx| {
                    w.even_divider(after);
                    cx.notify();
                });
            }
        })
        .into_any_element()
}

/// Where a dragged tab lands in a pane: the middle moves it into the pane,
/// an edge splits the pane there and puts the tab in the new half.
#[derive(Clone, Copy, PartialEq)]
enum Zone {
    Middle,
    Left,
    Right,
    Top,
    Bottom,
}

/// `pane` with its drop zones for the dragged `tab` over it (#122). Only
/// the zones a drop would change something in are shown: the middle of
/// another pane, and the edges when there is room for one more pane (or
/// the tab's own pane goes away as it leaves).
fn with_drop_zones(pane: PaneId, tab: TabId, body: AnyElement, cx: &Ctx) -> AnyElement {
    let wb = cx.wb;
    let Some(from) = wb.pane_of(tab) else {
        return body;
    };
    let entry_len = wb.entry_of(tab).map_or(1, |e| e.members.len());
    let empties_from = wb.pane(from).is_some_and(|(t, _)| t.len() == entry_len);
    let can_move = from != pane;
    let fits = |dir| {
        if from == pane {
            !empties_from && wb.has_room(pane, dir)
        } else {
            empties_from || wb.has_room(pane, dir)
        }
    };
    let can_split = (fits(SplitDir::Horizontal), fits(SplitDir::Vertical));
    let entity = cx.entity.clone();
    drop_zones::<crate::tabs::DraggedTab>(
        pane,
        body,
        can_move,
        can_split,
        cx,
        Rc::new(move |item, at, cx| {
            let tab = item.tab;
            entity.update(cx, |w, cx| {
                match at {
                    None => w.move_entry(tab, pane),
                    Some((dir, before)) => {
                        w.split_moving(tab, pane, dir, before);
                    }
                }
                cx.notify();
            });
        }),
    )
}

/// `pane` with its drop zones for a host dragged from the list (#133): the
/// middle opens it as a tab there, an edge in a new pane on that side.
fn with_host_zones(pane: PaneId, body: AnyElement, cx: &Ctx) -> AnyElement {
    let Some(open) = cx.content.on_host_drop.clone() else {
        return body;
    };
    drop_zones::<crate::sidebar::DraggedRow>(
        pane,
        body,
        true,
        (
            cx.wb.has_room(pane, SplitDir::Horizontal),
            cx.wb.has_room(pane, SplitDir::Vertical),
        ),
        cx,
        Rc::new(move |item, at, cx| {
            if let Some((ws, host)) = item.host() {
                open(ws, host, pane, at, cx);
            }
        }),
    )
}

/// What a drop of a `D` does: `None` in the middle, else the side.
type OnDrop<D> = Rc<dyn Fn(&D, Option<(SplitDir, bool)>, &mut App)>;

/// The zones a drop would do something in: `can_split` side by side, and
/// one above the other.
fn drop_zones<D: 'static>(
    pane: PaneId,
    body: AnyElement,
    can_move: bool,
    can_split: (bool, bool),
    cx: &Ctx,
    act: OnDrop<D>,
) -> AnyElement {
    let mut zones = Vec::new();
    if can_split.0 {
        zones.extend([Zone::Left, Zone::Right]);
    }
    if can_split.1 {
        zones.extend([Zone::Top, Zone::Bottom]);
    }
    if can_move {
        zones.push(Zone::Middle);
    }
    if zones.is_empty() {
        return body;
    }
    let accent = cx.theme.accent;
    let mut overlay = div().absolute().inset_0().occlude();
    for zone in zones {
        let edge = relative(0.25);
        let band = relative(0.3);
        let z = div().absolute();
        let z = match zone {
            Zone::Left => z.top_0().bottom_0().left_0().w(edge),
            Zone::Right => z.top_0().bottom_0().right_0().w(edge),
            // With the middle shown, the top and bottom bands stop at the
            // side bands; without it they meet in the middle.
            Zone::Top => {
                z.left(edge)
                    .right(edge)
                    .top_0()
                    .h(if can_move { band } else { relative(0.5) })
            }
            Zone::Bottom => {
                z.left(edge)
                    .right(edge)
                    .bottom_0()
                    .h(if can_move { band } else { relative(0.5) })
            }
            Zone::Middle => z.left(edge).right(edge).top(band).bottom(band),
        };
        let act = act.clone();
        overlay = overlay.child(
            z.id(("drop-zone", pane.0 * 8 + zone as u64))
                .rounded(px(PANE_RADIUS))
                .drag_over::<D>(move |st, _, _, _| {
                    st.bg(accent.opacity(0.22)).border_2().border_color(accent)
                })
                .on_drop(move |item: &D, window, cx| {
                    cx.set_global(crate::tabs::TabDrag::None);
                    let at = match zone {
                        Zone::Middle => None,
                        Zone::Left => Some((SplitDir::Horizontal, true)),
                        Zone::Right => Some((SplitDir::Horizontal, false)),
                        Zone::Top => Some((SplitDir::Vertical, true)),
                        Zone::Bottom => Some((SplitDir::Vertical, false)),
                    };
                    act(item, at, cx);
                    window.refresh();
                }),
        );
    }
    div()
        .relative()
        .flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        .child(body)
        .child(overlay)
        .into_any_element()
}

/// A host tab's body under its tool strip.
fn with_strip(body: AnyElement, active: Option<TabId>, cx: &Ctx) -> AnyElement {
    let Some(tab) = active else { return body };
    let Some(entry) = cx.wb.entry_of(tab) else {
        return body;
    };
    let Some(strip) = cx.content.strips.get(&entry.lead) else {
        return body;
    };
    let t = cx.wb.tab(tab);
    let status = cx
        .wb
        .tab(entry.lead)
        .map(|t| crate::tabs::status_color(&t.status, cx.theme))
        .unwrap_or(cx.theme.text_muted);
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .min_h_0()
        .child(crate::tool_strip::tool_strip(
            strip,
            status,
            tab,
            t.and_then(|t| t.kind.tool()),
            cx.content.on_tool.clone(),
            cx.theme,
        ))
        .child(div().flex().flex_1().min_w_0().min_h_0().child(body))
        .into_any_element()
}

/// A pane among several: a card with 8 px corners and a 24 px header (the
/// shared keyboard badge, the tab's status and title, and ×). The focused
/// pane has an accent border and a panel-coloured header; a pane in the
/// shared keyboard group a warning-coloured border.
fn pane_card(pane: PaneId, active: Option<TabId>, body: AnyElement, cx: &Ctx) -> AnyElement {
    let theme = cx.theme;
    let focused = cx.wb.focused() == pane;
    let in_group = cx.group.contains(&pane);
    let tab = active.and_then(|t| cx.wb.tab(t));
    let border = if focused {
        theme.accent
    } else if in_group {
        theme.warning.opacity(0.55)
    } else {
        theme.border
    };
    let mut head = div()
        .id(("pane-head", pane.0))
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .h(px(PANE_HEADER))
        .px(px(12.0))
        .bg(if focused { theme.bg_panel } else { theme.bg })
        .font_family(theme.ui_font.clone())
        .text_size(px(11.0))
        .text_color(if focused {
            theme.text
        } else {
            theme.text_muted
        });
    // The shared keyboard badge: with more than two terminal panes, it
    // takes this pane in or out of the group.
    if cx.badges && tab.is_some_and(Tab::is_live_terminal) {
        let entity = cx.entity.clone();
        let color = if in_group {
            theme.warning
        } else {
            theme.text_muted.opacity(0.6)
        };
        head = head.child(
            div()
                .id(("pane-shared", pane.0))
                .flex()
                .flex_shrink_0()
                .items_center()
                .cursor_pointer()
                .child(crate::icons::icon(crate::icons::KEYBOARD, 12.0, color))
                .tooltip(crate::widgets::tooltip(if in_group {
                    "Receiving shared keyboard (click to leave out)"
                } else {
                    "Left out of shared keyboard (click to include)"
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    entity.update(cx, |w, cx| {
                        w.toggle_shared_pane(pane);
                        cx.notify();
                    });
                }),
        );
    }
    if let Some(t) = tab.filter(|t| {
        matches!(
            t.kind,
            TabKind::Local
                | TabKind::Host(_)
                | TabKind::Files(_)
                | TabKind::Tmux(_)
                | TabKind::Services(_)
                | TabKind::Docker(_)
        )
    }) {
        head = head.child(crate::chrome::status_dot(
            crate::tabs::status_color(&t.status, theme),
            6.0,
            theme,
        ));
    }
    head = head
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(SharedString::from(
                    tab.map(|t| t.title.clone()).unwrap_or_default(),
                )),
        )
        .child(div().flex_1());
    let full = cx.full == Some(pane);
    let entity = cx.entity.clone();
    head = head.child(
        div()
            .id(("pane-full", pane.0))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(px(16.0))
            .rounded(px(3.0))
            .hover(|s| s.bg(theme.bg_input))
            .child(crate::icons::icon(
                if full {
                    crate::icons::UNFILL
                } else {
                    crate::icons::FILL
                },
                11.0,
                if full { theme.accent } else { theme.text_muted },
            ))
            .tooltip(crate::widgets::tooltip(format!(
                "{} ({})",
                if full {
                    "Back to the split"
                } else {
                    "Fill the window"
                },
                if cfg!(target_os = "macos") {
                    "\u{21e7}\u{2318}\u{21a9}"
                } else {
                    "Ctrl+Shift+Enter"
                }
            )))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                entity.update(cx, |w, cx| {
                    w.focus(pane);
                    w.toggle_full();
                    cx.notify();
                });
            }),
    );
    if let Some(id) = active {
        let entity = cx.entity.clone();
        head = head.child(
            div()
                .id(("pane-close", pane.0))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .rounded(px(3.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .hover(|s| s.text_color(theme.text))
                .child("\u{00d7}")
                .tooltip(crate::widgets::tooltip("Close tab"))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    // A tab with running forwards asks first (see Workbench).
                    entity.update(cx, |w, cx| {
                        w.request_close(id);
                        cx.notify();
                    });
                }),
        );
    }
    let entity = cx.entity.clone();
    div()
        .id(("pane-card", pane.0))
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .min_h_0()
        .rounded(px(PANE_RADIUS))
        .overflow_hidden()
        .border_1()
        .border_color(border)
        .bg(theme.bg)
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            entity.update(cx, |w, cx| {
                if w.focused() != pane {
                    w.focus(pane);
                    cx.notify();
                }
            });
        })
        .child(head)
        .child(div().flex().flex_1().min_w_0().min_h_0().child(body))
        .into_any_element()
}

/// Which tabs the shared keyboard types into: live terminals (a local
/// shell or a host session that has not ended).
pub(crate) fn live_terminal(wb: &Workbench) -> impl Fn(TabId) -> bool + 'static {
    let live: HashSet<TabId> = wb
        .tabs()
        .filter(|t| t.is_live_terminal())
        .map(|t| t.id)
        .collect();
    move |t| live.contains(&t)
}

/// "Shared keyboard is on · typing goes to n panes", with Turn off; in a
/// pane that is left out it says so, with Share this pane.
fn shared_strip(
    note: SharedNote,
    pane: PaneId,
    entity: &Entity<Workbench>,
    theme: &Theme,
) -> gpui::Div {
    let include = entity.clone();
    let entity = entity.clone();
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .h(px(26.0))
        .px(px(12.0))
        .bg(theme.warning.opacity(0.09))
        .border_b_1()
        .border_color(theme.border)
        .font_family(theme.ui_font.clone())
        .text_size(px(12.0))
        .text_color(theme.warning)
        .child(crate::icons::icon(
            crate::icons::KEYBOARD,
            14.0,
            theme.warning,
        ))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(note.text()),
        )
        .child(div().flex_1())
        .when(note == SharedNote::NotThisPane, |d| {
            d.child(
                div()
                    .id("shared-include")
                    .flex_shrink_0()
                    .cursor_pointer()
                    .underline()
                    .child("Share this pane")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        include.update(cx, |w, cx| {
                            w.toggle_shared_pane(pane);
                            cx.notify();
                        });
                    }),
            )
        })
        .child(
            div()
                .id("shared-off")
                .flex_shrink_0()
                .cursor_pointer()
                .underline()
                .child("Turn off")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    entity.update(cx, |w, cx| {
                        w.set_shared(false, &|_| false);
                        cx.notify();
                    });
                }),
        )
}

/// What a pane shows: its active tab's view, or a placeholder.
fn pane_body(pane: PaneId, active: Option<TabId>, cx: &Ctx) -> AnyElement {
    let focused = cx.wb.focused() == pane;
    let terminal = active.and_then(|t| cx.content.terminals.get(&t)).cloned();
    let files = active.and_then(|t| cx.content.files.get(&t)).cloned();
    let tmux = active
        .and_then(|t| cx.content.tmux.get(&t))
        .cloned()
        .map(|v| v.into_any_element());
    let services = active
        .and_then(|t| cx.content.services.get(&t))
        .cloned()
        .map(|v| v.into_any_element());
    if let Some(view) = active.and_then(|t| cx.content.choosers.get(&t)).cloned() {
        return view.into_any_element();
    }
    let docker = active
        .and_then(|t| cx.content.docker.get(&t))
        .cloned()
        .map(|v| v.into_any_element());
    let tmux = tmux.or(services).or(docker);
    let dashboard = active
        .filter(|t| cx.wb.tab(*t).is_some_and(|t| t.kind == TabKind::Dashboard))
        .and(cx.content.dashboard.clone());
    let title: SharedString = active
        .and_then(|t| {
            cx.content
                .messages
                .get(&t)
                .cloned()
                .or_else(|| cx.wb.tab(t).map(|t| t.title.clone()))
        })
        .unwrap_or_default()
        .into();
    let entity = cx.entity.clone();
    let theme = cx.theme;
    let pane_div = div()
        .id(("pane", pane.0))
        .when_some(
            active.and_then(|t| cx.content.page_focus.get(&t)),
            |d, f| d.track_focus(f),
        )
        .flex()
        .size_full()
        .items_center()
        .justify_center()
        .bg(theme.bg)
        .font_family(theme.mono_font.clone())
        .text_size(theme.mono_size)
        .text_color(if focused {
            theme.text
        } else {
            theme.text_muted
        })
        // On the way in: a text field keeps its click from the pane, and
        // the outline is to show where typing goes.
        .capture_any_mouse_down(move |ev, _, cx| {
            if ev.button != MouseButton::Left {
                return;
            }
            entity.update(cx, |w, cx| {
                if w.focused() != pane {
                    w.focus(pane);
                    cx.notify();
                }
            });
        });
    let metrics = active.and_then(|t| cx.content.metrics.get(&t)).cloned();
    if let Some(view) = active.and_then(|t| cx.content.server.get(&t)).cloned() {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .bg(theme.bg_panel)
            .child(
                div()
                    .id("server-page")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .px(px(28.0))
                    .py(px(20.0))
                    .child(
                        div()
                            .max_w(px(900.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(20.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .pb(px(6.0))
                                    .child("Server"),
                            )
                            .child(view),
                    ),
            )
            .into_any_element();
    }
    if let Some(view) = active.and_then(|t| cx.content.scripts.get(&t)).cloned() {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view)
            .into_any_element();
    }
    if let Some(view) = active.and_then(|t| cx.content.credentials.get(&t)).cloned() {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view)
            .into_any_element();
    }
    if let Some(view) = active.and_then(|t| cx.content.settings.get(&t)).cloned() {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view)
            .into_any_element();
    }
    if let Some(view) = active.and_then(|t| cx.content.runs.get(&t)).cloned() {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view)
            .into_any_element();
    }
    if let Some(view) = active.and_then(|t| cx.content.nmap.get(&t)).cloned() {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view)
            .into_any_element();
    }
    if let Some(view) = active.and_then(|t| cx.content.discovery.get(&t)).cloned() {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view)
            .into_any_element();
    }
    if let Some(view) = metrics {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view)
            .into_any_element();
    }
    if let Some(view) = dashboard {
        return pane_div
            .min_w_0()
            .min_h_0()
            .items_stretch()
            .justify_start()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view)
            .into_any_element();
    }
    match (terminal, files) {
        (Some(view), _) => pane_div
            .min_w_0()
            .min_h_0()
            .child(crate::chrome::terminal_frame(
                view.into_any_element(),
                theme,
            )),
        (None, Some(view)) => pane_div
            .min_w_0()
            .min_h_0()
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(view),
        (None, None) => match tmux {
            Some(view) => pane_div
                .min_w_0()
                .min_h_0()
                .font_family(theme.ui_font.clone())
                .text_size(theme.ui_size)
                .child(view),
            None => pane_div.child(title),
        },
    }
    .into_any_element()
}

impl RenderOnce for PaneView {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let wb = self.workbench.read(cx);
        let split = matches!(wb.layout(), Layout::Split { .. });
        let live = live_terminal(wb);
        // A tab drag that ended anywhere but a drop zone leaves no mark.
        let drag = if cx.has_active_drag() {
            match cx.try_global::<crate::tabs::TabDrag>() {
                Some(crate::tabs::TabDrag::Tab(t)) => Some(Dragging::Tab(*t)),
                Some(crate::tabs::TabDrag::Host) => Some(Dragging::Host),
                _ => None,
            }
        } else {
            None
        };
        // A tab or host being dragged can go to any pane: the split shows.
        let full = wb.full_pane().filter(|_| drag.is_none());
        let page = full.is_some() && wb.page_is_full();
        let layout = match full.and_then(|p| Some((p, wb.pane(p)?))) {
            Some((id, (tabs, active))) => Layout::Pane {
                id,
                tabs: tabs.to_vec(),
                active,
            },
            None => wb.layout().clone(),
        };
        let measured = self.workbench.clone();
        let ctx = Ctx {
            drag,
            full,
            wb,
            entity: &self.workbench,
            theme,
            split,
            content: &self.content,
            group: wb.shared_panes(),
            badges: wb.shared_on() && wb.terminal_panes_shown(&live).len() > 2,
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(if split && !page {
                theme.bg_sidebar
            } else {
                theme.bg
            })
            .when_some(wb.shared_note().filter(|_| !page), |d, note| {
                d.child(shared_strip(note, wb.focused(), &self.workbench, theme))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(split && !page, |d| d.p(px(PANE_GAP)))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .size_full()
                            .min_w_0()
                            .min_h_0()
                            // How large the area is decides where a split fits.
                            .child(
                                gpui::canvas(
                                    move |b, _, cx| {
                                        let (w, h) = (b.size.width, b.size.height);
                                        measured.update(cx, |wb, _| {
                                            wb.set_area(f32::from(w), f32::from(h))
                                        });
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            )
                            .child(render_layout(&layout, &ctx)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboard_comes_back_from_a_click_on_the_window() {
        // A toolbar button, a pane header or the gap between panes, with
        // the same tab active before and after (#132).
        assert!(moves_to_page(false, KeyboardAt::Nowhere));
    }

    #[test]
    fn the_keyboard_follows_the_active_tab() {
        assert!(moves_to_page(true, KeyboardAt::Elsewhere));
        assert!(moves_to_page(true, KeyboardAt::Nowhere));
    }

    #[test]
    fn a_field_keeps_the_keyboard() {
        // The drawer's or the snippets panel's search.
        assert!(!moves_to_page(false, KeyboardAt::Elsewhere));
        // A field clicked in another pane, which makes that pane's tab the
        // active one.
        assert!(!moves_to_page(true, KeyboardAt::InPage));
        assert!(!moves_to_page(false, KeyboardAt::InPage));
    }
}
