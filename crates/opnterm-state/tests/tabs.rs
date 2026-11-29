// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_state::*;

fn pane_of(l: &Layout, id: PaneId) -> Option<(Vec<TabId>, Option<TabId>)> {
    match l {
        Layout::Pane {
            id: i,
            tabs,
            active,
        } if *i == id => Some((tabs.clone(), *active)),
        Layout::Pane { .. } => None,
        Layout::Split { a, b, .. } => pane_of(a, id).or_else(|| pane_of(b, id)),
    }
}

fn count_panes(l: &Layout) -> usize {
    match l {
        Layout::Pane { .. } => 1,
        Layout::Split { a, b, .. } => count_panes(a) + count_panes(b),
    }
}

#[test]
fn open_activates() {
    let mut w = Workbench::new();
    let t1 = w.open(TabKind::Local, "one".into());
    let t2 = w.open(TabKind::Local, "two".into());
    let (tabs, active) = pane_of(w.layout(), w.focused()).unwrap();
    assert_eq!(tabs, vec![t1, t2]);
    assert_eq!(active, Some(t2));
    assert_eq!(w.tab(t1).unwrap().title, "one");
    w.set_status(t1, TabStatus::Connected);
    assert_eq!(w.tab(t1).unwrap().status, TabStatus::Connected);
}

#[test]
fn close_activates_neighbor() {
    let mut w = Workbench::new();
    let a = w.open(TabKind::Local, "a".into());
    let b = w.open(TabKind::Local, "b".into());
    let c = w.open(TabKind::Local, "c".into());
    w.activate(b);
    w.close(b);
    assert_eq!(pane_of(w.layout(), w.focused()).unwrap().1, Some(c));
    w.close(c);
    assert_eq!(pane_of(w.layout(), w.focused()).unwrap().1, Some(a));
    assert!(w.tab(b).is_none());
}

#[test]
fn split_then_close_collapses() {
    let mut w = Workbench::new();
    let first = w.focused();
    w.open(TabKind::Local, "a".into());
    let new = w.split(first, SplitDir::Horizontal);
    assert_ne!(new, first);
    assert_eq!(count_panes(w.layout()), 2);
    assert_eq!(w.focused(), new);
    let (tabs, _) = pane_of(w.layout(), new).unwrap();
    assert_eq!(tabs.len(), 1);
    assert_eq!(w.tab(tabs[0]).unwrap().kind, TabKind::Local);
    w.close(tabs[0]);
    assert!(matches!(w.layout(), Layout::Pane { .. }));
    assert_eq!(w.focused(), first);
}

#[test]
fn move_between_panes() {
    let mut w = Workbench::new();
    let first = w.focused();
    let t = w.open(TabKind::Local, "a".into());
    let other = w.open(TabKind::Local, "b".into());
    let new = w.split(first, SplitDir::Vertical);
    let (nt, _) = pane_of(w.layout(), new).unwrap();
    w.move_tab(t, new, 0);
    assert_eq!(pane_of(w.layout(), new).unwrap().0, vec![t, nt[0]]);
    assert_eq!(pane_of(w.layout(), first).unwrap().0, vec![other]);
    // moving the last tab out removes the pane
    w.move_tab(other, new, 99);
    assert_eq!(count_panes(w.layout()), 1);
    assert_eq!(pane_of(w.layout(), new).unwrap().0.len(), 3);
}

#[test]
fn last_pane_never_removed() {
    let mut w = Workbench::new();
    let t = w.open(TabKind::Local, "a".into());
    w.close(t);
    let (tabs, active) = pane_of(w.layout(), w.focused()).unwrap();
    assert!(tabs.is_empty());
    assert_eq!(active, None);
    assert_eq!(count_panes(w.layout()), 1);
}
