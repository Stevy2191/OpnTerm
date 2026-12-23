// SPDX-License-Identifier: GPL-3.0-or-later
//! Resizing panes, moving between them, one filling the window, and pages
//! over the whole split (#134, #136, #137).
use opnterm_core::ids::HostId;
use opnterm_core::main_layout::{PANE_MIN_H, PANE_MIN_W};
use opnterm_core::tabs::*;

fn shell(wb: &mut Workbench) -> TabId {
    wb.open(TabKind::Local, "sh".into())
}

fn outer_ratio(wb: &Workbench) -> f32 {
    match wb.layout() {
        Layout::Split { ratio, .. } => *ratio,
        Layout::Pane { .. } => panic!("one pane"),
    }
}

/// Left, and right split into top and bottom.
fn three() -> (Workbench, [PaneId; 3]) {
    let mut wb = Workbench::new();
    shell(&mut wb);
    let left = wb.focused();
    let top = wb.split(left, SplitDir::Horizontal);
    let bottom = wb.split(top, SplitDir::Vertical);
    (wb, [left, top, bottom])
}

#[test]
fn a_divider_is_dragged_and_evened_out() {
    let (mut wb, [_, top, bottom]) = three();
    // The divider before the right side, in 1000 px.
    wb.drag_divider(top, 300.0, 1000.0);
    assert_eq!(outer_ratio(&wb), 0.3);
    assert_eq!(wb.current_preset(), None);
    // The other one is its own.
    wb.drag_divider(bottom, 200.0, 800.0);
    assert_eq!(outer_ratio(&wb), 0.3);
    wb.even_divider(top);
    assert_eq!(outer_ratio(&wb), 0.5);
    // A layout button resets the sizes.
    wb.drag_divider(top, 300.0, 1000.0);
    wb.apply_preset(LayoutPreset::SideBySide);
    assert_eq!(wb.current_preset(), Some(LayoutPreset::SideBySide));
}

#[test]
fn a_divider_stops_at_the_smallest_pane() {
    let mut wb = Workbench::new();
    shell(&mut wb);
    let p1 = wb.focused();
    let p2 = wb.split(p1, SplitDir::Horizontal);
    let p3 = wb.split(p2, SplitDir::Horizontal);
    wb.drag_divider(p2, 5.0, 1000.0);
    assert_eq!(outer_ratio(&wb), PANE_MIN_W / 1000.0);
    // Two panes on the right: room for both.
    wb.drag_divider(p2, 990.0, 1000.0);
    assert_eq!(outer_ratio(&wb), 1.0 - 2.0 * PANE_MIN_W / 1000.0);
    // Rows have their own limit.
    let mut wb = Workbench::new();
    shell(&mut wb);
    let p1 = wb.focused();
    let p2 = wb.split(p1, SplitDir::Vertical);
    wb.drag_divider(p2, 0.0, 1000.0);
    assert_eq!(outer_ratio(&wb), PANE_MIN_H / 1000.0);
    // Too small for the limits, or no size yet: nothing breaks.
    wb.drag_divider(p2, 10.0, 50.0);
    assert_eq!(outer_ratio(&wb), 0.5);
    wb.drag_divider(p2, 10.0, 0.0);
    assert_eq!(outer_ratio(&wb), 0.5);
    let _ = p3;
}

#[test]
fn no_split_without_room() {
    let mut wb = Workbench::new();
    shell(&mut wb);
    let p = wb.focused();
    // Not known yet (or a client that does not say): only the count.
    assert!(wb.has_room(p, SplitDir::Horizontal));
    wb.set_area(PANE_MIN_W * 2.5, PANE_MIN_H * 1.5);
    assert!(wb.has_room(p, SplitDir::Horizontal));
    assert!(!wb.has_room(p, SplitDir::Vertical));
    assert_eq!(wb.split_choose(p, SplitDir::Vertical, false), None);
    assert!(wb.split_choose(p, SplitDir::Horizontal, false).is_some());
    // Each half is too narrow now.
    assert!(!wb.has_room(p, SplitDir::Horizontal));
}

#[test]
fn the_keyboard_moves_to_the_pane_on_that_side() {
    let (mut wb, [left, top, bottom]) = three();
    assert!(wb.focus_side(Side::Up));
    assert_eq!(wb.focused(), top);
    assert!(!wb.focus_side(Side::Up), "nothing above");
    assert!(!wb.focus_side(Side::Right), "nothing further right");
    assert!(wb.focus_side(Side::Left));
    assert_eq!(wb.focused(), left);
    assert!(!wb.focus_side(Side::Left));
    // Two on the right: the one that shares more of the edge.
    wb.drag_divider(bottom, 200.0, 1000.0);
    assert!(wb.focus_side(Side::Right));
    assert_eq!(wb.focused(), bottom);
}

#[test]
fn a_pane_fills_the_window_and_goes_back() {
    let (mut wb, [left, _, bottom]) = three();
    let before = wb.layout().clone();
    assert_eq!(wb.full_pane(), None);
    wb.toggle_full();
    assert_eq!(wb.full_pane(), Some(bottom));
    assert_eq!(*wb.layout(), before, "the split is kept");
    let hidden = wb.pane(left).unwrap().1.unwrap();
    assert!(!wb.is_shown(hidden));
    wb.toggle_full();
    assert_eq!(wb.full_pane(), None);
    assert!(wb.is_shown(hidden));
    // Going to another pane, splitting and a layout end it.
    wb.toggle_full();
    assert!(wb.focus_side(Side::Left));
    assert_eq!(wb.full_pane(), None);
    wb.focus(bottom);
    assert_eq!(wb.full_pane(), None, "not filled again by coming back");
    wb.toggle_full();
    wb.split(bottom, SplitDir::Horizontal);
    assert_eq!(wb.full_pane(), None);
    wb.toggle_full();
    wb.apply_preset(LayoutPreset::Grid);
    assert_eq!(wb.full_pane(), None);
}

#[test]
fn one_pane_has_nothing_to_fill() {
    let mut wb = Workbench::new();
    shell(&mut wb);
    wb.toggle_full();
    assert_eq!(wb.full_pane(), None);
    let p = wb.focused();
    wb.split(p, SplitDir::Horizontal);
    assert_eq!(wb.full_pane(), None);
}

#[test]
fn tabs_by_number() {
    let mut wb = Workbench::new();
    let a = shell(&mut wb);
    let host = HostId::new();
    let b = wb.open(TabKind::Host(host), "web".into());
    let files = wb.open(TabKind::Files(host), "web".into());
    let c = shell(&mut wb);
    assert!(wb.activate_nth(1));
    assert_eq!(wb.active_tab(), Some(a));
    // A host and its tools are one tab of the row; it comes back with the
    // tool it showed.
    wb.activate(files);
    wb.activate(a);
    assert!(wb.activate_nth(2));
    assert_eq!(wb.active_tab(), Some(files));
    assert!(wb.activate_nth(3));
    assert_eq!(wb.active_tab(), Some(c));
    assert!(!wb.activate_nth(4));
    assert!(!wb.activate_nth(0));
    assert_eq!(wb.active_tab(), Some(c));
    let _ = b;
}

#[test]
fn a_page_fills_the_window_over_the_split() {
    let (mut wb, [_, _, bottom]) = three();
    let term = wb.active_tab().unwrap();
    let before = wb.layout().clone();
    let (settings, _) = wb.open_settings();
    assert_eq!(wb.full_pane(), Some(bottom));
    assert!(wb.page_is_full());
    // Closed: the split as it was.
    wb.close(settings);
    assert_eq!(wb.full_pane(), None);
    assert_eq!(*wb.layout(), before);
    // Back to a terminal tab: the same.
    wb.open_settings();
    wb.activate(term);
    assert_eq!(wb.full_pane(), None);
    // A host's tools are not pages.
    wb.open(TabKind::Files(HostId::new()), "web".into());
    assert_eq!(wb.full_pane(), None);
}

#[test]
fn going_to_another_pane_leaves_the_page() {
    let (mut wb, [left, _, bottom]) = three();
    shell(&mut wb);
    let term = wb.active_tab();
    shell(&mut wb);
    wb.activate(term.unwrap());
    wb.open_settings();
    wb.focus(left);
    assert_eq!(wb.full_pane(), None);
    assert_eq!(wb.pane(bottom).unwrap().1, term, "what it showed before");
    // From one page to another, then away: still the terminal.
    wb.focus(bottom);
    wb.open_settings();
    wb.open_dashboard();
    wb.focus(left);
    assert_eq!(wb.pane(bottom).unwrap().1, term);
}

#[test]
fn a_page_can_be_put_beside_a_terminal() {
    let (mut wb, [left, _, bottom]) = three();
    let (settings, _) = wb.open_settings();
    let p = wb
        .split_moving(settings, left, SplitDir::Vertical, false)
        .unwrap();
    assert_eq!(wb.focused(), p);
    assert_eq!(wb.full_pane(), None);
    wb.focus(bottom);
    wb.focus(p);
    assert_eq!(wb.full_pane(), None, "it stays beside");
    // Dropped in the middle of another pane: on purpose too.
    let (runs, _) = wb.open_runs();
    assert_eq!(wb.full_pane(), Some(p));
    wb.move_entry(runs, bottom);
    assert_eq!(wb.full_pane(), None);
    // The rest still fills.
    wb.open_credentials();
    assert_eq!(wb.full_pane(), Some(bottom));
}

#[test]
fn splitting_beside_a_page_keeps_it_there() {
    let mut wb = Workbench::new();
    wb.open_dashboard();
    let p = wb.focused();
    let choose = wb.split_choose(p, SplitDir::Horizontal, false).unwrap();
    assert_eq!(wb.full_pane(), None);
    wb.open_in_place(choose, TabKind::Local, "sh".into());
    wb.focus(p);
    assert_eq!(wb.full_pane(), None);
}

#[test]
fn closing_a_page_shows_the_tab_from_before() {
    let mut wb = Workbench::new();
    let a = shell(&mut wb);
    let p = wb.focused();
    shell(&mut wb);
    wb.split(p, SplitDir::Horizontal);
    wb.activate(a);
    let (settings, _) = wb.open_settings();
    wb.close(settings);
    assert_eq!(wb.pane(p).unwrap().1, Some(a));
}

/// #140: next and previous go from one tab of the row to the next.
#[test]
fn next_tab_skips_a_hosts_tools() {
    let mut wb = Workbench::new();
    let a = shell(&mut wb);
    let host = HostId::new();
    let term = wb.open(TabKind::Host(host), "web".into());
    let files = wb.open(TabKind::Files(host), "web".into());
    wb.open(TabKind::Tmux(host), "web".into());
    let c = shell(&mut wb);
    wb.activate(files);
    wb.set_attention(c, true);
    wb.cycle(true);
    assert_eq!(wb.active_tab(), Some(c));
    assert!(!wb.needs_attention(c), "seen now");
    wb.cycle(false);
    assert_eq!(wb.active_tab(), Some(files), "the tool last open");
    wb.cycle(false);
    assert_eq!(wb.active_tab(), Some(a));
    let _ = term;
}

#[test]
fn a_page_left_alone_fills_the_next_split() {
    let mut wb = Workbench::new();
    let a = shell(&mut wb);
    let p = wb.focused();
    let (settings, _) = wb.open_settings();
    let new = wb.split(p, SplitDir::Horizontal);
    assert_eq!(wb.full_pane(), None, "beside the new pane");
    let t = wb.active_tab().unwrap();
    wb.close(t);
    wb.activate(a);
    wb.split(p, SplitDir::Horizontal);
    wb.activate(settings);
    assert_eq!(wb.full_pane(), Some(p));
    let _ = new;
}

/// #135: with a split each pane shows its own tabs, and the window's row
/// names the split.
#[test]
fn the_row_names_the_split() {
    let mut wb = Workbench::new();
    let web = wb.open(TabKind::Host(HostId::new()), "web-01".into());
    let p = wb.focused();
    assert_eq!(wb.split_title(), None, "one pane: the row has its tabs");
    let db = wb.open(TabKind::Host(HostId::new()), "db-01".into());
    let q = wb.split(p, SplitDir::Horizontal);
    wb.move_tab(db, q, 0);
    wb.activate(db);
    wb.activate(web);
    assert_eq!(wb.split_title().as_deref(), Some("web-01 \u{b7} 2 panes"));
    wb.focus(q);
    assert_eq!(wb.split_title().as_deref(), Some("db-01 \u{b7} 2 panes"));
    // Over a page it still names what is behind it.
    wb.open_settings();
    assert_eq!(wb.split_title().as_deref(), Some("db-01 \u{b7} 2 panes"));
}

#[test]
fn the_split_comes_back_from_a_page() {
    let mut wb = Workbench::new();
    let a = shell(&mut wb);
    let p = wb.focused();
    wb.split(p, SplitDir::Horizontal);
    wb.activate(a);
    wb.open_settings();
    assert!(wb.page_is_full());
    wb.show_split();
    assert!(!wb.page_is_full());
    assert_eq!((wb.focused(), wb.active_tab()), (p, Some(a)));
    wb.show_split();
    assert_eq!(wb.active_tab(), Some(a), "already there");
}

#[test]
fn a_panes_tab_opens_the_tool_it_showed() {
    let mut wb = Workbench::new();
    let host = HostId::new();
    let term = wb.open(TabKind::Host(host), "web".into());
    let files = wb.open(TabKind::Files(host), "web".into());
    let p = wb.focused();
    let q = wb.split(p, SplitDir::Horizontal);
    assert_eq!(wb.focused(), q);
    // Behind another tab of its pane, in a pane that is not focused.
    let other = shell(&mut wb);
    wb.move_tab(other, p, 2);
    wb.activate(other);
    wb.focus(q);
    wb.activate_entry(term);
    assert_eq!((wb.focused(), wb.active_tab()), (p, Some(files)));
}
