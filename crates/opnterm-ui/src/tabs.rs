// SPDX-License-Identifier: GPL-3.0-or-later
//! The tab strip: the focused pane's tabs, drawn in the tab row under the
//! title bar, then the layout picker, the Shared keyboard button and the
//! Snippets button (mockups `DesktopSplit.dc.html`, `SharedKeyboard.dc.html`).

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::AppContext as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, CursorStyle, Div, Entity, FontWeight, Global, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, RenderOnce, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, anchored, canvas, deferred, div, px,
};
use opnterm_skin::TabShape;
use opnterm_state::{
    ForwardMark, LayoutPreset, PaneId, SplitDir, Tab, TabColor, TabEntry, TabKind, TabStatus,
    Workbench,
};

use crate::theme::{Theme, metrics as m};

/// The Discovery tab's mark (a target: devices found around you).
/// Between the file and the host in an editor tab's title.
pub const EDITOR_TITLE_GAP: &str = " \u{b7} ";

const DISCOVERY_GLYPH: &str = "\u{25ce}";
/// The Server tab's mark: stacked boxes.
const SERVER_GLYPH: &str = "\u{2630}";
const SCRIPTS_GLYPH: &str = "\u{2263}";
/// The Runs tab's mark: a play triangle.
const RUNS_GLYPH: &str = "\u{25b8}";

/// The tab whose right-click menu is open, and where.
#[derive(Default)]
struct TabMenu(Option<(opnterm_state::TabId, Point<Pixels>)>);

impl Global for TabMenu {}

/// How many closed terminals can be opened again (the window keeps them).
#[derive(Default)]
pub struct ClosedTabs(pub usize);

impl Global for ClosedTabs {}

/// The tabs of a row that has too many to show: where it is scrolled to.
#[derive(Default)]
struct Row {
    scroll: ScrollHandle,
    /// The tab last scrolled to: only a newly shown one is scrolled to, so
    /// the wheel can look at the others.
    /// With its place and the length of the row's names, which move it.
    shown: Option<(opnterm_state::TabId, usize, usize)>,
    /// How many tabs are not wholly in sight.
    hidden: usize,
    /// Its width when last drawn.
    width: Pixels,
}

/// The scrolled rows (the tab row and the panes' headers), and the list of
/// a row's tabs that is open.
#[derive(Default)]
struct Rows {
    rows: HashMap<RowKey, Row>,
    list: Option<(RowKey, Point<Pixels>)>,
}

thread_local! {
    /// Kept beside the app's globals: rows are drawn while the workbench
    /// is borrowed from them.
    static ROWS: RefCell<Rows> = RefCell::default();
}

/// The window's tab row (`None`) or a pane's header.
type RowKey = Option<PaneId>;

/// A color the user marked a tab with, in the skin's shade.
fn mark_color(c: TabColor, theme: &Theme) -> Hsla {
    match c {
        TabColor::Red => theme.ansi[1],
        TabColor::Yellow => theme.ansi[3],
        TabColor::Green => theme.ansi[2],
        TabColor::Blue => theme.ansi[4],
        TabColor::Purple => theme.ansi[5],
    }
}

/// `tabs` in one line that scrolls sideways when they do not fit, with a
/// button for the list of all of them then. Names stay readable: tabs do
/// not shrink.
pub(crate) fn scrolled_tabs(
    key: RowKey,
    pane: PaneId,
    tabs: Vec<Stateful<Div>>,
    wb: &Workbench,
    workbench: &Entity<Workbench>,
    theme: &Theme,
) -> Div {
    let entries = wb.entries(pane);
    let at = wb
        .pane(pane)
        .and_then(|(_, active)| active)
        .and_then(|a| entries.iter().position(|e| e.members.contains(&a)))
        .filter(|at| *at < tabs.len())
        .map(|at| {
            let names = entries.iter().filter_map(|e| wb.tab(e.lead));
            (entries[at].lead, at, names.map(|t| t.label().len()).sum())
        });
    let panes = wb.pane_ids();
    let (scroll, hidden, open) = ROWS.with_borrow_mut(|rows| {
        rows.rows
            .retain(|k, _| k.is_none_or(|p| panes.contains(&p)));
        let open = rows.list.filter(|l| l.0 == key).map(|l| l.1);
        let row = rows.rows.entry(key).or_default();
        if row.shown != at {
            row.shown = at;
            if let Some((_, i, _)) = at {
                row.scroll.scroll_to_item(i);
            }
        }
        (row.scroll.clone(), row.hidden, open)
    });
    let n = tabs.len();
    let line = div()
        .id(("tab-line", key.map_or(0, |p| p.0)))
        .flex()
        .flex_row()
        .min_w_0()
        .h_full()
        .items_end()
        .gap(px(if key.is_none() { m::TAB_GAP } else { 0.0 }))
        .overflow_x_scroll()
        .track_scroll(&scroll)
        .children(tabs);
    // Counted once the tabs are laid out; the button shows a frame later.
    let count = canvas(
        move |_, window, _| {
            let view = scroll.bounds();
            let x = scroll.offset().x;
            let now = (0..n)
                .filter_map(|i| scroll.bounds_for_item(i))
                .filter(|b| {
                    b.left() + x < view.left() - px(10.0) || b.right() + x > view.right() + px(10.0)
                })
                .count();
            let changed = ROWS.with_borrow_mut(|rows| {
                let Some(row) = rows.rows.get_mut(&key) else {
                    return false;
                };
                // Narrower (a split, the window): the shown tab stays in
                // sight.
                let resized = std::mem::replace(&mut row.width, view.size.width) != view.size.width;
                if let Some((_, i, _)) = row.shown.filter(|_| resized) {
                    row.scroll.scroll_to_item(i);
                }
                std::mem::replace(&mut row.hidden, now) != now || resized
            });
            if changed {
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0();
    let mut out = div()
        .flex()
        .flex_row()
        .min_w_0()
        .h_full()
        .items_end()
        .child(line)
        .child(count);
    if hidden > 0 {
        out = out.child(
            div()
                .id(("tab-list-button", key.map_or(0, |p| p.0)))
                .flex()
                .flex_shrink_0()
                .items_center()
                .h_full()
                .px(px(8.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.text_color(theme.text))
                .child(format!("+{hidden} \u{25be}"))
                .tooltip(crate::widgets::tooltip("All tabs"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |e, window, cx| {
                    cx.stop_propagation();
                    ROWS.with_borrow_mut(|r| r.list = Some((key, e.position())));
                    window.refresh();
                }),
        );
    }
    out.children(open.map(|at| tab_list(&entries, at, pane, wb, workbench, theme)))
}

/// Every tab of a row by its full name; a click shows it.
fn tab_list(
    entries: &[TabEntry],
    at: Point<Pixels>,
    pane: PaneId,
    wb: &Workbench,
    workbench: &Entity<Workbench>,
    theme: &Theme,
) -> AnyElement {
    let shown = wb.pane(pane).and_then(|(_, active)| active);
    let mut list = menu_box("tab-list", theme)
        .max_h(px(420.0))
        .overflow_y_scroll()
        .on_mouse_down_out(|_, window, _| {
            ROWS.with_borrow_mut(|r| r.list = None);
            window.refresh();
        });
    for (i, e) in entries.iter().enumerate() {
        let Some(tab) = wb.tab(e.lead) else { continue };
        let (lead, workbench) = (e.lead, workbench.clone());
        let dot = match (tab.color, tab.kind) {
            (Some(c), _) => mark_color(c, theme),
            (None, TabKind::Host(_)) => status_color(&tab.status, theme),
            _ => gpui::transparent_black(),
        };
        list = list.child(
            menu_item(("tab-list-item", i), theme)
                .gap(px(8.0))
                .when(shown.is_some_and(|s| e.members.contains(&s)), |d| {
                    d.text_color(theme.accent)
                })
                .child(div().flex_shrink_0().size(px(7.0)).rounded_full().bg(dot))
                .child(tab.label())
                .on_click(move |_, window, cx| {
                    ROWS.with_borrow_mut(|r| r.list = None);
                    workbench.update(cx, |w, cx| {
                        w.activate_entry(lead);
                        cx.notify();
                    });
                    window.refresh();
                }),
        );
    }
    deferred(anchored().position(at).snap_to_window().child(list))
        .with_priority(1)
        .into_any_element()
}

/// A menu's panel.
fn menu_box(id: &'static str, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .flex()
        .flex_col()
        .min_w(px(190.0))
        .p(px(4.0))
        .rounded(px(8.0))
        .bg(theme.bg_panel)
        .border_1()
        .border_color(theme.border)
        .shadow_lg()
        .text_color(theme.text)
        .font_family(theme.ui_font.clone())
        .text_size(theme.ui_size)
}

/// One line of a menu.
fn menu_item(id: impl Into<gpui::ElementId>, theme: &Theme) -> Stateful<Div> {
    let hover = theme.accent_soft;
    div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(5.0))
        .whitespace_nowrap()
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover))
}

/// What a tab carries while dragged from the tab row onto a pane (#122).
#[derive(Clone, Debug)]
pub struct DraggedTab {
    pub tab: opnterm_state::TabId,
    title: SharedString,
}

/// The tab being dragged, set when a tab drag starts: the panes show their
/// drop zones only for a tab drag, not for other drags.
#[derive(Default)]
pub(crate) enum TabDrag {
    #[default]
    None,
    Tab(opnterm_state::TabId),
    /// A host of the list.
    Host,
}

impl Global for TabDrag {}

/// What follows the pointer while a tab is dragged.
struct TabDragPreview(SharedString);

impl gpui::Render for TabDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        div()
            .flex()
            .items_center()
            .h(px(28.0))
            .px(px(12.0))
            .rounded(px(7.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.accent)
            .shadow_lg()
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(self.0.clone())
    }
}

/// Closes a tab's menu or the list of tabs. Returns whether one was open.
pub fn close_tab_menus(cx: &mut App) -> bool {
    let list = ROWS.with_borrow_mut(|r| r.list.take()).is_some();
    let menu = cx.try_global::<TabMenu>().is_some_and(|m| m.0.is_some());
    if menu {
        cx.set_global(TabMenu(None));
    }
    list || menu
}

/// A tab's right-click menu: its name and color, open it again, move it,
/// close it and others, and for a tab that runs on the
/// server, Close and end session / Close, keep running (#116).
fn tab_menu(
    tab: &Tab,
    at: Point<Pixels>,
    workbench: &Entity<Workbench>,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    #[derive(Clone, Copy)]
    enum Item {
        Act(crate::TabAct),
        SplitRight,
        SplitDown,
        Close,
        CloseOthers,
        CloseRight,
        Reopen,
        CloseEnding,
        CloseKeeping,
    }
    // `None`: a line between the groups.
    let mut items = vec![Some((Item::Act(crate::TabAct::Rename), "Rename\u{2026}"))];
    let mut more = Vec::new();
    if matches!(tab.kind, TabKind::Local | TabKind::Host(_)) {
        more.push(Some((
            Item::Act(crate::TabAct::Duplicate),
            "Open again in a new tab",
        )));
    }
    if matches!(tab.kind, TabKind::Host(_)) {
        more.push(Some((Item::Act(crate::TabAct::Reconnect), "Reconnect")));
    }
    // Moving the tab into a new pane needs another tab left behind and
    // room for a pane.
    let wb = workbench.read(cx);
    if let Some(p) = wb.pane_of(tab.id).filter(|p| wb.entries(*p).len() > 1) {
        if wb.has_room(p, SplitDir::Horizontal) {
            more.push(Some((Item::SplitRight, "Move to new pane on the right")));
        }
        if wb.has_room(p, SplitDir::Vertical) {
            more.push(Some((Item::SplitDown, "Move to new pane below")));
        }
    }
    if !more.is_empty() {
        items.push(None);
        items.extend(more);
    }
    items.push(None);
    items.push(Some((Item::Close, "Close tab")));
    if tab.on_server {
        items.push(Some((Item::CloseEnding, "Close and end session")));
        items.push(Some((Item::CloseKeeping, "Close, keep running")));
    }
    let id = tab.id;
    let row = wb.pane_of(id).map(|p| wb.entries(p)).unwrap_or_default();
    if row.len() > 1 {
        items.push(Some((Item::CloseOthers, "Close other tabs")));
        if row.last().is_some_and(|e| !e.members.contains(&id)) {
            items.push(Some((Item::CloseRight, "Close tabs to the right")));
        }
    }
    if cx.try_global::<ClosedTabs>().is_some_and(|c| c.0 > 0) {
        items.push(None);
        items.push(Some((Item::Reopen, "Reopen closed tab")));
    }
    let mut list = menu_box("tab-menu", theme).on_mouse_down_out(|_, window, cx| {
        cx.set_global(TabMenu(None));
        window.refresh();
    });
    for (i, item) in items.into_iter().enumerate() {
        // The colors go under Rename.
        if i == 1 {
            list = list.child(color_row(tab, workbench, theme));
        }
        let Some((item, label)) = item else {
            list = list.child(
                div()
                    .my(px(4.0))
                    .h(px(1.0))
                    .flex_shrink_0()
                    .bg(theme.border),
            );
            continue;
        };
        let workbench = workbench.clone();
        list = list.child(
            menu_item(("tab-menu-item", i), theme)
                .child(label)
                .on_click(move |_, window, cx| {
                    cx.set_global(TabMenu(None));
                    match item {
                        Item::SplitRight | Item::SplitDown => workbench.update(cx, |w, cx| {
                            let dir = if matches!(item, Item::SplitRight) {
                                SplitDir::Horizontal
                            } else {
                                SplitDir::Vertical
                            };
                            if let Some(pane) = w.pane_of(id) {
                                w.split_moving(id, pane, dir, false);
                            }
                            cx.notify();
                        }),
                        Item::Act(act) => {
                            window.dispatch_action(Box::new(crate::OnTab(id, act)), cx)
                        }
                        Item::Reopen => window.dispatch_action(Box::new(crate::ReopenTab), cx),
                        Item::CloseOthers | Item::CloseRight => workbench.update(cx, |w, cx| {
                            w.request_close_others(id, matches!(item, Item::CloseRight));
                            cx.notify();
                        }),
                        Item::Close => workbench.update(cx, |w, cx| {
                            w.request_close_entry(id);
                            cx.notify();
                        }),
                        Item::CloseEnding | Item::CloseKeeping => {
                            crate::server_close::CloseChoice::set(
                                id,
                                matches!(item, Item::CloseEnding),
                                cx,
                            );
                            window.dispatch_action(Box::new(crate::CloseTabChoosing), cx);
                        }
                    }
                    window.refresh();
                }),
        );
    }
    deferred(anchored().position(at).snap_to_window().child(list))
        .with_priority(1)
        .into_any_element()
}

/// The colors a tab can be marked with; the one it has takes it off.
fn color_row(tab: &Tab, workbench: &Entity<Workbench>, theme: &Theme) -> Div {
    let mut row = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.0))
        .h(px(28.0))
        .px(px(10.0))
        .child(div().mr(px(4.0)).child("Color"));
    for (i, c) in TabColor::ALL.into_iter().enumerate() {
        let (id, on) = (tab.id, tab.color == Some(c));
        let workbench = workbench.clone();
        row = row.child(
            div()
                .id(("tab-color", i))
                .size(px(16.0))
                .rounded_full()
                .border_2()
                .border_color(if on {
                    theme.text
                } else {
                    gpui::transparent_black()
                })
                .bg(mark_color(c, theme))
                .cursor(CursorStyle::PointingHand)
                .tooltip(crate::widgets::tooltip(if on {
                    "No color"
                } else {
                    c.label()
                }))
                .on_click(move |_, window, cx| {
                    cx.set_global(TabMenu(None));
                    workbench.update(cx, |w, cx| {
                        w.set_color(id, (!on).then_some(c));
                        cx.notify();
                    });
                    window.refresh();
                }),
        );
    }
    row
}

/// Renders the tabs of the focused pane of a [`Workbench`], plus a "new tab"
/// button.
#[derive(IntoElement)]
pub struct TabStrip {
    workbench: Entity<Workbench>,
}

impl TabStrip {
    pub fn new(workbench: Entity<Workbench>) -> Self {
        TabStrip { workbench }
    }
}

/// Color of a host tab's status dot.
pub(crate) fn status_color(status: &TabStatus, theme: &Theme) -> Hsla {
    match status {
        TabStatus::Connecting => theme.warning,
        TabStatus::Connected => theme.success,
        TabStatus::Disconnected(_) => theme.danger,
    }
}

/// Applies the skin's tab shape: square-topped, a tombstone arch
/// (Arched) or a connector finger.
fn shape(d: Div, shape: TabShape, theme: &Theme) -> Div {
    match shape {
        TabShape::Rect => d.rounded_t(theme.radius),
        TabShape::Arched => d.rounded_t(px(16.0)),
        TabShape::Connector => d.rounded_t(px(3.0)),
    }
}

/// Where a tab is drawn: the window's row, or its pane's header (#135),
/// where it is smaller and plain in every skin.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum TabPlace {
    Row,
    Pane { focused: bool },
}

/// A tab of a pane's header before its marks and title.
fn pane_tab(active: bool, focused: bool, theme: &Theme) -> Div {
    div()
        .relative()
        .h_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .flex_shrink_0()
        .max_w(px(180.0))
        .border_r_1()
        .border_color(theme.border)
        .whitespace_nowrap()
        .overflow_hidden()
        .text_color(if active { theme.text } else { theme.text_muted })
        .when(active, |d| {
            d.bg(theme.bg_input)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(if focused {
                            theme.accent
                        } else {
                            theme.text_muted.opacity(0.6)
                        }),
                )
        })
}

fn tab_element(
    tab: &Tab,
    active: bool,
    attention: bool,
    lone: bool,
    place: TabPlace,
    workbench: &Entity<Workbench>,
    theme: &Theme,
) -> Div {
    let id = tab.id;
    let mut el = div()
        .h(px(m::TAB_HEIGHT))
        .flex()
        .flex_row()
        .relative()
        .flex_shrink_0()
        .min_w(px(m::TAB_MIN_WIDTH))
        .max_w(px(m::TAB_MAX_WIDTH))
        .items_center()
        .gap(px(m::TAB_INNER_GAP))
        .px(px(m::TAB_PADDING_X))
        .border_t_1()
        .border_l_1()
        .border_r_1()
        .whitespace_nowrap();
    el = shape(el, theme.tab_shape, theme);
    // A connector tab's active finger is gold, with dark ink on it.
    let gold_finger = active && place == TabPlace::Row && theme.tab_shape == TabShape::Connector;
    let ink = |c: Hsla| if gold_finger { theme.accent_text } else { c };
    // A dark chip under a coloured mark on the gold finger.
    let on_chip = |mark: Div| {
        div()
            .flex_shrink_0()
            .px(px(1.5))
            .py(px(1.5))
            .rounded(px(2.0))
            .bg(theme.accent_text)
            .child(mark)
    };
    el = if let TabPlace::Pane { focused } = place {
        pane_tab(active, focused, theme)
    } else if gold_finger {
        let (gold, gold_dark, _) = crate::chrome::gold(theme);
        el.bg(gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(gold, 0.0),
            gpui::linear_color_stop(gold_dark, 1.0),
        ))
        .border_color(gold)
        .text_color(theme.accent_text)
        .font_weight(FontWeight::BOLD)
    } else if active {
        // The active tab merges into the content below: its background covers
        // the strip's bottom line (see `TabStrip::render`).
        el.bg(theme.bg)
            .border_color(theme.border)
            .text_color(theme.text)
            .font_weight(FontWeight::MEDIUM)
    } else {
        el.border_color(gpui::transparent_black())
            .text_color(theme.text_muted)
    };

    el = match tab.kind {
        TabKind::Local => el.child(
            div()
                .flex_shrink_0()
                .font_family(theme.mono_font.clone())
                .text_size(px(11.0))
                .text_color(ink(theme.text_muted))
                .child(">_"),
        ),
        TabKind::Choose => el.child(crate::icons::icon(
            crate::icons::layout_preset(LayoutPreset::SideBySide),
            12.0,
            ink(theme.text_muted),
        )),
        TabKind::Editor(_) => el.child(
            div()
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(ink(theme.accent))
                .child("\u{2261}"),
        ),
        TabKind::Dashboard => el.child(
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(ink(theme.accent))
                .child("\u{25a6}"),
        ),
        TabKind::Metrics(_) => el.child(crate::sidebar::metrics_glyph(ink(theme.accent))),
        TabKind::Discovery => el.child(
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(ink(theme.accent))
                .child(DISCOVERY_GLYPH),
        ),
        TabKind::Server => el.child(
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(ink(theme.accent))
                .child(SERVER_GLYPH),
        ),
        TabKind::Scripts => el.child(
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(ink(theme.accent))
                .child(SCRIPTS_GLYPH),
        ),
        TabKind::Runs => el.child(
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(ink(theme.accent))
                .child(RUNS_GLYPH),
        ),
        TabKind::Credentials => el.child(crate::icons::icon(
            crate::icons::rail_item(opnterm_core::main_layout::RailItem::Credentials),
            12.0,
            ink(theme.accent),
        )),
        TabKind::Nmap => el.child(crate::icons::icon(
            crate::icons::rail_item(opnterm_core::main_layout::RailItem::Nmap),
            12.0,
            ink(theme.accent),
        )),
        TabKind::Settings => el.child(crate::icons::icon(
            crate::icons::rail_item(opnterm_core::main_layout::RailItem::Settings),
            12.0,
            ink(theme.accent),
        )),
        TabKind::Host(_)
        | TabKind::Files(_)
        | TabKind::Tmux(_)
        | TabKind::Services(_)
        | TabKind::Docker(_) => {
            let dot =
                crate::chrome::status_dot(status_color(&tab.status, theme), m::STATUS_DOT, theme);
            // On gold the status light sits on a dark chip, so a yellow
            // "connecting" light still shows.
            el.child(if gold_finger { on_chip(dot) } else { dot })
        }
    };
    if let Some(c) = tab.color {
        el = el.child(
            div()
                .absolute()
                .bottom_0()
                .left(px(6.0))
                .right(px(6.0))
                .h(px(3.0))
                .rounded_full()
                .bg(mark_color(c, theme)),
        );
    }
    // An editor's title is its file, then its host, more quietly.
    let name = tab.label();
    let (title, host) = match (tab.kind, name.rsplit_once(EDITOR_TITLE_GAP)) {
        (TabKind::Editor(_), Some((file, host))) => (file.to_string(), Some(host.to_string())),
        _ => (name.clone(), None),
    };
    el = el
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .child(SharedString::from(title)),
        )
        .children(host.map(|h| {
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .text_size(px(11.0))
                .text_color(ink(theme.text_muted))
                .child(h)
        }));
    if tab.unsaved {
        let mark = div()
            .flex_shrink_0()
            .size(px(7.0))
            .rounded_full()
            .bg(theme.warning);
        el = el.child(if gold_finger { on_chip(mark) } else { mark });
    }
    // Port forwards: running, or one could not start (the status bar and
    // the forwards list say why).
    match tab.forwards {
        ForwardMark::None => {}
        ForwardMark::Running => {
            el = el.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(ink(theme.accent))
                    .child("\u{21c4}"),
            );
        }
        ForwardMark::Warning | ForwardMark::Failed => {
            let warn = div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(theme.warning)
                .child("\u{26a0}");
            el = el.child(if gold_finger { on_chip(warn) } else { warn });
        }
    }
    // An alert fired while the tab was in the background.
    if attention {
        let mark = div()
            .flex_shrink_0()
            .size(px(7.0))
            .rounded_full()
            .bg(theme.warning);
        el = el.child(if gold_finger { on_chip(mark) } else { mark });
    }
    // A tool tab on its own says which tool it is; a host's tab with its
    // tools shows them in the tool strip instead.
    let badge = match tab.kind {
        _ if !lone => None,
        TabKind::Files(_) => Some("FILES"),
        TabKind::Tmux(_) => Some("TMUX"),
        TabKind::Services(_) => Some("SERVICES"),
        TabKind::Docker(_) => Some("DOCKER"),
        _ => None,
    };
    if let Some(badge) = badge {
        el = el.child(
            div()
                .flex_shrink_0()
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink(theme.text_muted))
                .child(badge),
        );
    }

    let close = {
        let workbench = workbench.clone();
        div()
            .id(("tab-close", id.0))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(14.0))
            .rounded(px(3.0))
            .text_size(px(12.0))
            .text_color(ink(theme.text_muted))
            .hover(|s| s.text_color(ink(theme.text)))
            .child("\u{00d7}")
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                // A tab with running forwards asks first (see Workbench);
                // a host's tab closes its tools with it.
                workbench.update(cx, |w, cx| {
                    w.request_close_entry(id);
                    cx.notify();
                });
            })
    };
    let group: SharedString = format!("tab-{}", id.0).into();
    el.group(group.clone()).child(if active {
        close
    } else {
        close.invisible().group_hover(group, |s| s.visible())
    })
}

/// One tab of `pane`, with its tools: shown with a click, dragged onto a
/// pane (moves there, or splits it, #122), with a right-click menu.
pub(crate) fn entry_tab(
    entry: &TabEntry,
    pane: PaneId,
    place: TabPlace,
    wb: &Workbench,
    workbench: &Entity<Workbench>,
    theme: &Theme,
) -> Option<Stateful<Div>> {
    let tab = wb.tab(entry.lead)?;
    let id = tab.id;
    let shown = wb.pane(pane).and_then(|(_, active)| active);
    let here = shown.is_some_and(|a| entry.members.contains(&a));
    let attention = entry.members.iter().any(|m| wb.needs_attention(*m));
    let lone = entry.members.len() == 1;
    let entity = workbench.clone();
    let title: SharedString = tab.label().into();
    let (dropped, line) = (workbench.clone(), theme.accent);
    Some(
        tab_element(tab, here, attention, lone, place, workbench, theme)
            .id(("tab", id.0))
            // A long name is cut: the whole of it.
            .tooltip(crate::widgets::tooltip(title.clone()))
            // Another tab dropped here takes its place.
            .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(line.opacity(0.22)))
            .on_drop(move |item: &DraggedTab, window, cx| {
                cx.stop_propagation();
                cx.set_global(TabDrag::None);
                dropped.update(cx, |w, cx| {
                    w.drop_on(item.tab, id);
                    cx.notify();
                });
                window.refresh();
            })
            .on_drag(DraggedTab { tab: id, title }, |item, _, _, cx| {
                cx.set_global(TabDrag::Tab(item.tab));
                let title = item.title.clone();
                cx.new(|_| TabDragPreview(title))
            })
            .on_mouse_down(MouseButton::Right, move |e, window, cx| {
                cx.stop_propagation();
                cx.set_global(TabMenu(Some((id, e.position))));
                window.refresh();
            })
            .on_click(move |e, window, cx| {
                cx.stop_propagation();
                entity.update(cx, |w, cx| {
                    w.activate_entry(id);
                    cx.notify();
                });
                if e.click_count() == 2 {
                    window.dispatch_action(Box::new(crate::OnTab(id, crate::TabAct::Rename)), cx);
                }
            }),
    )
}

/// Over a split the row names it: each pane shows its own tabs (#135).
/// Behind a page that fills the window it is a tab, back to the split.
fn split_tab(
    title: String,
    behind: bool,
    workbench: &Entity<Workbench>,
    theme: &Theme,
) -> Stateful<Div> {
    let workbench = workbench.clone();
    div()
        .id("split-tab")
        .h(px(m::TAB_HEIGHT))
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(m::TAB_INNER_GAP))
        .px(px(m::TAB_PADDING_X))
        .whitespace_nowrap()
        .text_color(theme.text_muted)
        .child(crate::icons::icon(
            crate::icons::layout_preset(LayoutPreset::SideBySide),
            12.0,
            theme.text_muted,
        ))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .child(SharedString::from(title)),
        )
        .when(behind, |d| {
            d.cursor(CursorStyle::PointingHand)
                .hover(|s| s.text_color(theme.text))
                .tooltip(crate::widgets::tooltip("Back to the split"))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    workbench.update(cx, |w, cx| {
                        w.show_split();
                        cx.notify();
                    });
                })
        })
}

impl RenderOnce for TabStrip {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let wb = self.workbench.read(cx);
        let active = wb.active_tab();
        // A host's tool tabs join its terminal tab: one entry per host.
        // With a split the panes show their own tabs; only a page over it
        // is a tab here.
        let split = wb.split_title();
        let page = wb.page_is_full();
        let mut entries = wb.entries(wb.focused());
        if split.is_some() {
            entries.retain(|e| page && wb.tab(e.lead).is_some_and(|t| t.kind.is_page()));
        }

        // The title bar's bottom line is drawn here as the first child rather
        // than as a border: GPUI paints borders after children, so a border
        // could not be covered by the active tab. Tabs shrink (down to a
        // minimum) rather than scroll.
        let mut strip = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_end()
            .gap(px(m::TAB_GAP))
            .px(px(m::TAB_STRIP_PADDING_X))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(1.0))
                    .bg(theme.border),
            );
        if let Some(title) = split {
            strip = strip.child(split_tab(title, page, &self.workbench, &theme));
        }
        let pane = wb.focused();
        let tabs: Vec<Stateful<Div>> = entries
            .iter()
            .filter_map(|e| entry_tab(e, pane, TabPlace::Row, wb, &self.workbench, &theme))
            .collect();
        strip = strip.child(scrolled_tabs(None, pane, tabs, wb, &self.workbench, &theme));
        // A tab's right-click menu, while open and its tab still is.
        let menu = cx
            .try_global::<TabMenu>()
            .and_then(|m| m.0)
            .and_then(|(t, at)| wb.tab(t).map(|t| (t.clone(), at)));
        if let Some((tab, at)) = menu {
            strip = strip.child(tab_menu(&tab, at, &self.workbench, &theme, cx));
        }
        // Opens the Commands panel on the right (also View › Commands
        // Panel, ⌥⌘S / Ctrl+Alt+S).
        let open = crate::CommandsShown::get(cx);
        let shortcut = if cfg!(target_os = "macos") {
            "\u{2325}\u{2318}S"
        } else {
            "Ctrl+Alt+S"
        };
        let snippets = row_button("snippets-toggle", &theme)
            .gap(px(6.0))
            .px(px(10.0))
            .text_color(if open { theme.accent } else { theme.text_muted })
            .when(open, |d| d.bg(theme.accent_soft).border_color(theme.accent))
            .hover(|s| s.text_color(theme.text))
            .child(div().font_family(theme.mono_font.clone()).child("</>"))
            .child(opnterm_core::commands_panel::TITLE)
            .tooltip(crate::widgets::tooltip(format!(
                "{} snippets, scripts and history ({shortcut})",
                if open { "Hide" } else { "Show" }
            )))
            .on_click(|_, window, cx| {
                cx.stop_propagation();
                window.dispatch_action(Box::new(crate::ToggleSnippets), cx);
            });
        // Opens (or brings back) the window's Server tab (also View ›
        // Server), once there is a server workspace (#86).
        let has_server = crate::server_sessions::ServerSessions::any(cx);
        let waiting = crate::approvals::waiting_count(cx);
        let on_server = active
            .and_then(|a| wb.tab(a))
            .is_some_and(|t| t.kind == TabKind::Server);
        let server = div()
            .id("server-open")
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(5.0))
            .h(px(m::TAB_HEIGHT - 6.0))
            .mb(px(3.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .text_size(px(12.5))
            .text_color(if on_server {
                theme.accent
            } else {
                theme.text_muted
            })
            .when(on_server, |d| d.bg(theme.bg_panel))
            .hover(|s| s.text_color(theme.text))
            .child(div().text_size(px(11.0)).child(SERVER_GLYPH))
            .child("Server")
            .when(waiting > 0, |d| {
                // Requests waiting for this person's approval (#110).
                d.child(
                    div()
                        .px(px(5.0))
                        .rounded(px(8.0))
                        .bg(theme.accent)
                        .text_color(theme.accent_text)
                        .text_size(px(10.5))
                        .child(waiting.to_string()),
                )
            })
            .tooltip(crate::widgets::tooltip(
                "Sessions, tunnels and scheduled snippets on the server",
            ))
            .on_click(|_, window, cx| {
                cx.stop_propagation();
                window.dispatch_action(Box::new(crate::OpenServer), cx);
            });
        let picker = layout_picker(wb, &self.workbench, &theme);
        let split = split_buttons(wb, &theme);
        let shared = shared_button(wb, &self.workbench, &theme);
        strip
            .child(
                div()
                    .id("new-tab")
                    .size(px(m::TAB_HEIGHT))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .text_size(px(16.0))
                    .text_color(theme.text_muted)
                    .hover(|s| s.text_color(theme.text))
                    .child("+")
                    .tooltip(crate::widgets::tooltip("Open a host or a shell"))
                    .on_click(|e, window, cx| {
                        cx.stop_propagation();
                        let at = e.position();
                        window.dispatch_action(
                            Box::new(crate::PickNewTab(at.x.into(), at.y.into())),
                            cx,
                        );
                    }),
            )
            .child(div().flex_1())
            .when(has_server, |d| d.child(server))
            .when_some(shared, |d, b| d.child(b))
            .when_some(split, |d, b| d.child(b))
            .when_some(picker, |d, p| d.child(p))
            .child(snippets)
    }
}

/// A bordered button of the tab row's right end (28 px, like the
/// mockup's Snippets button).
fn row_button(id: &'static str, theme: &Theme) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(ROW_BUTTON))
        .mb(px(4.0))
        .ml(px(4.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(theme.border)
        .text_size(px(12.0))
}

/// Height of the tab row's buttons.
const ROW_BUTTON: f32 = 28.0;

/// The Split control: "Split" and two buttons, right and down, the same
/// as Shell › Split Right / Split Down (the current tab moves into the
/// new pane when the pane holds others; else a new local shell opens
/// there). Each is shown while there is room for that split.
fn split_buttons(wb: &Workbench, theme: &Theme) -> Option<Div> {
    let room = |right: bool| {
        let dir = if right {
            SplitDir::Horizontal
        } else {
            SplitDir::Vertical
        };
        wb.has_room(wb.focused(), dir)
    };
    if !room(true) && !room(false) {
        return None;
    }
    let what = "choose what goes in the new pane";
    let (right_key, down_key) = if cfg!(target_os = "macos") {
        ("\u{2318}D", "\u{21e7}\u{2318}D")
    } else {
        ("Ctrl+Shift+D", "Ctrl+Shift+E")
    };
    let mut group = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .pl(px(8.0))
        .mb(px(4.0))
        .ml(px(4.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(theme.border)
        .text_size(px(12.0))
        .text_color(theme.text_muted)
        .child(div().mr(px(4.0)).child("Split"));
    let buttons: [(&'static str, LayoutPreset, String, bool); 2] = [
        (
            "split-right",
            LayoutPreset::SideBySide,
            format!("Split right: {what} ({right_key})"),
            true,
        ),
        (
            "split-down",
            LayoutPreset::Stacked,
            format!("Split down: {what} ({down_key})"),
            false,
        ),
    ];
    for (id, icon, tip, right) in buttons.into_iter().filter(|b| room(b.3)) {
        group = group.child(
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(26.0))
                .h(px(ROW_BUTTON - 6.0))
                .rounded(px(5.0))
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(theme.bg_panel))
                .child(crate::icons::icon(
                    crate::icons::layout_preset(icon),
                    14.0,
                    theme.text_muted,
                ))
                .tooltip(crate::widgets::tooltip(tip))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    if right {
                        window.dispatch_action(Box::new(crate::SplitRight), cx);
                    } else {
                        window.dispatch_action(Box::new(crate::SplitDown), cx);
                    }
                }),
        );
    }
    Some(group)
}

/// The layout picker: Side by side, Stacked, Grid, One big with the rest
/// stacked. Shown with two or more panes; the arrangement in use is lit.
fn layout_picker(wb: &Workbench, workbench: &Entity<Workbench>, theme: &Theme) -> Option<Div> {
    // Over a page there is no split to arrange.
    if wb.pane_count() < 2 || wb.page_is_full() {
        return None;
    }
    let current = wb.current_preset();
    let mut group = div()
        .flex()
        .flex_shrink_0()
        .gap(px(2.0))
        .p(px(2.0))
        .mb(px(4.0))
        .ml(px(4.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(theme.border);
    for (i, preset) in LayoutPreset::ALL.into_iter().enumerate() {
        let on = current == Some(preset);
        let color = if on { theme.accent } else { theme.text_muted };
        let workbench = workbench.clone();
        let fits = preset.fits(wb.pane_count());
        group = group.child(
            div()
                .id(("layout-preset", i))
                .flex()
                .items_center()
                .justify_center()
                .w(px(26.0))
                .h(px(ROW_BUTTON - 6.0))
                .rounded(px(5.0))
                .when(on, |d| d.bg(theme.accent_soft))
                .hover(|s| s.bg(theme.bg_panel))
                .child(crate::icons::icon(
                    crate::icons::layout_preset(preset),
                    14.0,
                    color,
                ))
                .when(!fits, |d| d.opacity(0.4))
                .tooltip(crate::widgets::tooltip(if fits {
                    preset.label()
                } else {
                    opnterm_core::tabs::GRID_NEEDS
                }))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if !fits {
                        return;
                    }
                    workbench.update(cx, |w, cx| {
                        w.apply_preset(preset);
                        cx.notify();
                    });
                }),
        );
    }
    Some(group)
}

/// Turns the shared keyboard on, when two or more panes show a terminal,
/// or off.
pub fn toggle_shared(w: &mut Workbench) {
    if w.shared_on() {
        w.set_shared(false, &|_| false);
    } else {
        let live = crate::panes::live_terminal(w);
        if w.shared_available(&live) {
            w.set_shared(true, &live);
        }
    }
}

/// The Shared keyboard button (#122): shown while two or more panes show
/// a terminal (or while it is on); turns typing into every pane of the
/// group on or off.
fn shared_button(
    wb: &Workbench,
    workbench: &Entity<Workbench>,
    theme: &Theme,
) -> Option<gpui::Stateful<Div>> {
    let live = crate::panes::live_terminal(wb);
    let on = wb.shared_on();
    if wb.page_is_full() || (!on && !wb.shared_available(&live)) {
        return None;
    }
    let color = if on { theme.warning } else { theme.text_muted };
    let label: SharedString = if on {
        format!("Shared keyboard \u{b7} {}", wb.shared_live_count()).into()
    } else {
        "Shared keyboard".into()
    };
    let workbench = workbench.clone();
    Some(
        row_button("shared-keyboard", theme)
            .gap(px(6.0))
            .px(px(10.0))
            .text_color(color)
            .when(on, |d| {
                d.border_color(theme.warning)
                    .bg(theme.warning.opacity(0.13))
            })
            .when(!on, |d| d.hover(|s| s.text_color(theme.text)))
            .child(crate::icons::icon(crate::icons::KEYBOARD, 14.0, color))
            .child(label)
            .tooltip(crate::widgets::tooltip(format!(
                "{} ({})",
                if on {
                    "Shared keyboard is on: typing goes to every pane in the group. Click to turn it off"
                } else {
                    "Shared keyboard: type into every terminal pane at once"
                },
                if cfg!(target_os = "macos") {
                    "\u{2325}\u{2318}K"
                } else {
                    "Ctrl+Alt+K"
                }
            )))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                workbench.update(cx, |w, cx| {
                    toggle_shared(w);
                    cx.notify();
                });
            }),
    )
}
