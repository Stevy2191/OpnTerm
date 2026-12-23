// SPDX-License-Identifier: GPL-3.0-or-later
//! Splitting asks what goes in the new pane (#133): the pane opens at once
//! with a tab to choose in, which what is chosen replaces.

use opnterm_core::ids::HostId;
use opnterm_core::tabs::{Layout, MAX_PANES, SplitDir, TabKind, Workbench};

fn host(b: &mut Workbench, name: &str) -> opnterm_core::tabs::TabId {
    b.open(TabKind::Host(HostId::new()), name.into())
}

#[test]
fn a_split_opens_a_pane_to_choose_in() {
    let mut b = Workbench::new();
    let web = host(&mut b, "web-1");
    let first = b.focused();
    let c = b.split_choose(first, SplitDir::Horizontal, false).unwrap();
    assert_eq!(b.pane_count(), 2);
    assert_eq!(b.tab(c).unwrap().kind, TabKind::Choose);
    assert_eq!(b.active_tab(), Some(c), "typing goes to the picker");
    assert_eq!(
        b.pane_of(web),
        Some(first),
        "the session stays where it was"
    );
    // Not a terminal: nothing is typed into it.
    assert!(!b.tab(c).unwrap().is_live_terminal());
}

#[test]
fn what_is_chosen_takes_its_place() {
    let mut b = Workbench::new();
    host(&mut b, "web-1");
    let first = b.focused();
    let c = b.split_choose(first, SplitDir::Vertical, false).unwrap();
    let pane = b.pane_of(c).unwrap();
    // The keyboard may have moved on while an approval was waited for.
    b.focus(first);
    let db = b.open_in_place(c, TabKind::Host(HostId::new()), "db-1".into());
    assert!(b.tab(c).is_none());
    assert_eq!(b.pane_of(db), Some(pane));
    assert_eq!(b.active_tab(), Some(db));
    // Its pane is gone meanwhile: opened where the keyboard is.
    let x = b.open_in_place(c, TabKind::Local, "Local".into());
    assert_eq!(b.pane_of(x), Some(pane));
}

#[test]
fn an_open_tab_moves_there() {
    let mut b = Workbench::new();
    let web = host(&mut b, "web-1");
    let db = host(&mut b, "db-1");
    let first = b.focused();
    let c = b.split_choose(first, SplitDir::Horizontal, false).unwrap();
    let pane = b.pane_of(c).unwrap();
    b.move_in_place(c, web);
    assert!(b.tab(c).is_none());
    assert_eq!((b.pane_of(web), b.pane_of(db)), (Some(pane), Some(first)));
    assert_eq!(b.active_tab(), Some(web));

    // The only tab of the other pane: that pane goes, the tab stays open.
    let c = b.split_choose(first, SplitDir::Horizontal, false).unwrap();
    b.move_in_place(c, db);
    assert_eq!(b.pane_count(), 2);
    assert_eq!(b.active_tab(), Some(db));
}

#[test]
fn escape_goes_back() {
    let mut b = Workbench::new();
    let web = host(&mut b, "web-1");
    let first = b.focused();
    let other = b.split_choose(first, SplitDir::Horizontal, false).unwrap();
    let db = b.open_in_place(other, TabKind::Host(HostId::new()), "db-1".into());
    let c = b
        .split_choose(b.pane_of(db).unwrap(), SplitDir::Vertical, false)
        .unwrap();
    b.close_choose(c, Some(web));
    assert_eq!(b.pane_count(), 2);
    assert_eq!(b.active_tab(), Some(web));
}

#[test]
fn before_puts_it_on_the_left_and_four_panes_are_the_most() {
    let mut b = Workbench::new();
    host(&mut b, "web-1");
    let first = b.focused();
    let c = b.split_choose(first, SplitDir::Horizontal, true).unwrap();
    let Layout::Split { a, .. } = b.layout() else {
        panic!("one pane")
    };
    assert!(matches!(&**a, Layout::Pane { tabs, .. } if *tabs == [c]));
    while b.pane_count() < MAX_PANES {
        b.split_choose(first, SplitDir::Vertical, false).unwrap();
    }
    assert_eq!(b.split_choose(first, SplitDir::Vertical, false), None);
    assert_eq!(b.pane_count(), MAX_PANES);
}
