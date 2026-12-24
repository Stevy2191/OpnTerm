// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::HostId;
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

#[test]
fn cycle_wraps_in_focused_pane() {
    let mut w = Workbench::new();
    w.cycle(true); // empty pane: no-op
    assert_eq!(w.active_tab(), None);
    let a = w.open(TabKind::Local, "a".into());
    let b = w.open(TabKind::Local, "b".into());
    let c = w.open(TabKind::Local, "c".into());
    assert_eq!(w.active_tab(), Some(c));
    w.cycle(true);
    assert_eq!(w.active_tab(), Some(a));
    w.cycle(false);
    assert_eq!(w.active_tab(), Some(c));
    w.cycle(false);
    assert_eq!(w.active_tab(), Some(b));
    let (tabs, active) = w.pane(w.focused()).unwrap();
    assert_eq!(tabs, &[a, b, c]);
    assert_eq!(active, Some(b));
}

#[test]
fn cycle_stays_within_focused_pane() {
    let mut w = Workbench::new();
    let first = w.focused();
    let a = w.open(TabKind::Local, "a".into());
    let second = w.split(first, SplitDir::Horizontal);
    let s = w.active_tab().unwrap();
    w.cycle(true);
    assert_eq!(w.active_tab(), Some(s));
    assert_eq!(w.focused(), second);
    w.focus(first);
    w.cycle(true);
    assert_eq!(w.active_tab(), Some(a));
}

#[test]
fn close_active_closes_focused_active() {
    let mut w = Workbench::new();
    w.close_active(); // nothing open: no-op
    let a = w.open(TabKind::Local, "a".into());
    let b = w.open(TabKind::Local, "b".into());
    w.close_active();
    assert!(w.tab(b).is_none());
    assert_eq!(w.active_tab(), Some(a));
    let first = w.focused();
    let second = w.split(first, SplitDir::Vertical);
    w.close_active();
    assert_eq!(count_panes(w.layout()), 1);
    assert_eq!(w.focused(), first);
    assert!(w.pane(second).is_none());
    assert_eq!(w.active_tab(), Some(a));
}

#[test]
fn tabs_lists_all_open_tabs_and_status_updates() {
    let mut w = Workbench::new();
    let a = w.open(TabKind::Local, "a".into());
    let first = w.focused();
    w.split(first, SplitDir::Horizontal);
    let mut ids: Vec<_> = w.tabs().map(|t| t.id).collect();
    ids.sort_by_key(|t| t.0);
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], a);
    w.set_status(a, TabStatus::Disconnected("Process exited".into()));
    assert_eq!(
        w.tab(a).unwrap().status,
        TabStatus::Disconnected("Process exited".into())
    );
    w.close(a);
    assert_eq!(w.tabs().count(), 1);
}

#[test]
fn closing_a_tab_with_forwards_asks_first() {
    let mut w = Workbench::new();
    let plain = w.open(TabKind::Local, "plain".into());
    let tunnel = w.open(TabKind::Local, "tunnel".into());
    assert_eq!(w.tab(tunnel).unwrap().forwards, ForwardMark::None);
    w.set_forwards(tunnel, ForwardMark::Running);

    assert!(!w.request_close(tunnel));
    assert!(w.tab(tunnel).is_some(), "not closed yet");
    assert_eq!(w.take_close_request(), Some(tunnel));
    assert_eq!(w.take_close_request(), None, "asked once");

    // One forward failed, the others run: still asks.
    w.set_forwards(tunnel, ForwardMark::Warning);
    w.request_close_active();
    assert_eq!(w.take_close_request(), Some(tunnel));
    // None running (all failed): nothing to lose, so no question.
    w.set_forwards(tunnel, ForwardMark::Failed);
    assert!(w.request_close(tunnel));
    assert_eq!(w.take_close_request(), None);
    let tunnel = w.open(TabKind::Local, "tunnel".into());
    w.set_forwards(tunnel, ForwardMark::Running);

    // Confirmed: the window closes it directly.
    w.request_close_active();
    w.close(tunnel);
    assert!(w.tab(tunnel).is_none());
    assert_eq!(
        w.take_close_request(),
        None,
        "a closed tab is not asked about"
    );

    assert!(w.request_close(plain));
    assert!(w.tab(plain).is_none());
    assert!(!w.request_close(plain), "already gone");
}

#[test]
fn one_dashboard_per_window() {
    let mut w = Workbench::new();
    let d = w.open_dashboard();
    let l = w.open(TabKind::Local, "l".into());
    assert_eq!(w.active_tab(), Some(l));
    // Opening it again shows the same tab.
    assert_eq!(w.open_dashboard(), d);
    assert_eq!(w.active_tab(), Some(d));
    assert_eq!(w.tabs().filter(|t| t.kind == TabKind::Dashboard).count(), 1);
    // Closed like any tab, then opened anew.
    w.close(d);
    assert_ne!(w.open_dashboard(), d);
}

#[test]
fn one_nmap_tab_per_window() {
    let mut w = Workbench::new();
    let (n, new) = w.open_nmap();
    assert!(new);
    assert_eq!(w.tab(n).unwrap().title, "Nmap");
    w.open(TabKind::Local, "l".into());
    assert_eq!(w.open_nmap(), (n, false));
    assert_eq!(w.active_tab(), Some(n));
}

#[test]
fn one_discovery_tab_per_window() {
    let mut w = Workbench::new();
    let (d, new) = w.open_discovery();
    assert!(new);
    assert_eq!(w.tab(d).unwrap().title, "Discovery");
    let l = w.open(TabKind::Local, "l".into());
    assert_eq!(w.active_tab(), Some(l));
    // Opening it again shows the same tab.
    assert_eq!(w.open_discovery(), (d, false));
    assert_eq!(w.active_tab(), Some(d));
    assert_eq!(w.tabs().filter(|t| t.kind == TabKind::Discovery).count(), 1);
    w.close(d);
    let (again, new) = w.open_discovery();
    assert!(new);
    assert_ne!(again, d);
}

#[test]
fn one_credentials_tab_per_window() {
    let mut w = Workbench::new();
    let (c, new) = w.open_credentials();
    assert!(new);
    assert_eq!(w.tab(c).unwrap().title, "Credentials");
    assert_eq!(w.tab(c).unwrap().status, TabStatus::Connected);
    let l = w.open(TabKind::Local, "l".into());
    assert_eq!(w.active_tab(), Some(l));
    // Opening it again focuses the same tab.
    assert_eq!(w.open_credentials(), (c, false));
    assert_eq!(w.active_tab(), Some(c));
    assert_eq!(
        w.tabs().filter(|t| t.kind == TabKind::Credentials).count(),
        1
    );
    w.close(c);
    assert!(w.open_credentials().1);
}

#[test]
fn one_settings_tab_per_window() {
    let mut w = Workbench::new();
    let (s, new) = w.open_settings();
    assert!(new);
    assert_eq!(w.tab(s).unwrap().title, "Settings");
    assert_eq!(w.tab(s).unwrap().status, TabStatus::Connected);
    let l = w.open(TabKind::Local, "l".into());
    assert_eq!(w.active_tab(), Some(l));
    // Opening it again focuses the same tab.
    assert_eq!(w.open_settings(), (s, false));
    assert_eq!(w.active_tab(), Some(s));
    assert_eq!(w.tabs().filter(|t| t.kind == TabKind::Settings).count(), 1);
    w.close(s);
    assert!(w.open_settings().1);
}

#[test]
fn one_server_tab_per_window() {
    let mut w = Workbench::new();
    let (s, new) = w.open_server();
    assert!(new);
    assert_eq!(w.tab(s).unwrap().title, "Server");
    assert_eq!(w.tab(s).unwrap().status, TabStatus::Connected);
    let l = w.open(TabKind::Local, "l".into());
    assert_eq!(w.active_tab(), Some(l));
    assert_eq!(w.open_server(), (s, false));
    assert_eq!(w.active_tab(), Some(s));
    assert_eq!(w.tabs().filter(|t| t.kind == TabKind::Server).count(), 1);
    w.close(s);
    assert!(w.open_server().1);
}

#[test]
fn one_metrics_tab_per_host_per_window() {
    let mut w = Workbench::new();
    let (h1, h2) = (HostId::new(), HostId::new());
    let (m1, new) = w.open_metrics(h1, "web".into());
    assert!(new);
    assert_eq!(w.tab(m1).unwrap().title, "web");
    assert!(w.is_shown(m1));
    let l = w.open(TabKind::Local, "l".into());
    assert!(!w.is_shown(m1));
    // Opening it again shows the same tab; another host gets its own.
    assert_eq!(w.open_metrics(h1, "web".into()), (m1, false));
    assert_eq!(w.active_tab(), Some(m1));
    let (m2, new) = w.open_metrics(h2, "db".into());
    assert!(new);
    assert_ne!(m1, m2);
    assert_eq!(
        w.tabs().filter(|t| t.kind == TabKind::Metrics(h1)).count(),
        1
    );
    w.close(m1);
    assert!(!w.is_shown(m1));
    assert!(w.open_metrics(h1, "web".into()).1);
    assert!(w.tab(l).is_some());
}

#[test]
fn a_tab_on_the_server_is_marked() {
    let mut w = Workbench::new();
    let t = w.open(TabKind::Host(HostId::new()), "web".into());
    assert!(!w.tab(t).unwrap().on_server);
    w.set_on_server(t, true);
    assert!(w.tab(t).unwrap().on_server);
    w.set_on_server(t, false);
    assert!(!w.tab(t).unwrap().on_server);
}

fn four_panes() -> Workbench {
    let mut wb = Workbench::new();
    for _ in 0..3 {
        let p = wb.focused();
        wb.split(p, SplitDir::Horizontal);
    }
    wb
}

#[test]
fn split_stops_at_four_panes() {
    let mut wb = four_panes();
    assert_eq!(wb.pane_count(), 4);
    assert!(!wb.can_split());
    let f = wb.focused();
    assert!(
        wb.split_with(f, SplitDir::Vertical, TabKind::Local, "x".into())
            .is_none()
    );
    assert_eq!(wb.split(f, SplitDir::Vertical), f);
    assert_eq!(wb.pane_count(), 4);
    assert_eq!(wb.tabs().count(), 3);
}

#[test]
fn preset_keeps_every_tab_and_the_focus() {
    let mut wb = four_panes();
    let sorted = |wb: &Workbench| {
        let mut v: Vec<_> = wb.tabs().map(|t| t.id).collect();
        v.sort_by_key(|t| t.0);
        v
    };
    let before = sorted(&wb);
    let focus = wb.focused();
    for p in LayoutPreset::ALL {
        wb.apply_preset(p);
        assert_eq!(sorted(&wb), before);
        assert_eq!(wb.focused(), focus);
        assert_eq!(wb.pane_count(), 4);
        assert_eq!(count_panes(wb.layout()), 4);
        for t in &before {
            assert!(wb.pane_of(*t).is_some());
        }
    }
}

#[test]
fn grid_of_four_is_two_rows_of_two() {
    let mut wb = four_panes();
    wb.apply_preset(LayoutPreset::Grid);
    let Layout::Split {
        dir: SplitDir::Vertical,
        ratio,
        a,
        b,
    } = wb.layout()
    else {
        panic!()
    };
    assert_eq!(*ratio, 0.5);
    assert!(matches!(
        **a,
        Layout::Split {
            dir: SplitDir::Horizontal,
            ..
        }
    ));
    assert!(matches!(
        **b,
        Layout::Split {
            dir: SplitDir::Horizontal,
            ..
        }
    ));
}

#[test]
fn one_big_puts_the_focused_pane_left() {
    let mut wb = four_panes();
    let f = wb.focused();
    wb.apply_preset(LayoutPreset::OneBigRest);
    let Layout::Split {
        dir: SplitDir::Horizontal,
        ratio,
        a,
        b,
    } = wb.layout()
    else {
        panic!()
    };
    assert_eq!(*ratio, 0.6);
    assert!(matches!(**a, Layout::Pane { id, .. } if id == f));
    assert!(matches!(
        **b,
        Layout::Split {
            dir: SplitDir::Vertical,
            ..
        }
    ));
    assert_eq!(count_panes(b), 3);
}

#[test]
fn preset_on_one_pane_changes_nothing() {
    let mut wb = Workbench::new();
    let before = wb.layout().clone();
    wb.apply_preset(LayoutPreset::Grid);
    assert_eq!(wb.layout(), &before);
}

#[test]
fn preset_labels() {
    let l: Vec<_> = LayoutPreset::ALL.iter().map(|p| p.label()).collect();
    assert_eq!(
        l,
        [
            "Side by side",
            "Stacked",
            "Grid",
            "One big with the rest stacked"
        ]
    );
}

fn is_term(_: TabId) -> bool {
    true
}

#[test]
fn shared_needs_two_terminal_panes() {
    let mut wb = Workbench::new();
    let a = wb.open(TabKind::Local, "a".into());
    assert!(!wb.shared_available(&is_term));
    let pane = wb.pane_of(a).unwrap();
    wb.split(pane, SplitDir::Horizontal);
    assert!(wb.shared_available(&is_term));
    // A pane showing a non-terminal tab does not count.
    let only_a = move |t: TabId| t == a;
    assert!(!wb.shared_available(&only_a));
    assert_eq!(wb.terminal_panes_shown(&only_a), [pane]);
}

#[test]
fn typed_keys_reach_every_pane_in_the_group() {
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    let p2 = wb.split(p1, SplitDir::Horizontal);
    let t2 = wb.active_tab().unwrap();
    let p3 = wb.split(p2, SplitDir::Horizontal);
    let t3 = wb.active_tab().unwrap();
    assert_eq!(wb.input_targets(t1), [t1]);
    wb.set_shared(true, &is_term);
    assert_eq!(wb.input_targets(t1), [t1, t2, t3]);
    wb.toggle_shared_pane(p3);
    assert_eq!(wb.shared_panes(), [p1, p2]);
    assert_eq!(wb.input_targets(t1), [t1, t2]);
    assert_eq!(wb.input_targets(t2), [t1, t2]);
    // A pane outside the group types only into itself.
    assert_eq!(wb.input_targets(t3), [t3]);
    // Down to one pane turns sharing off.
    wb.toggle_shared_pane(p2);
    assert!(!wb.shared_on());
    assert_eq!(wb.input_targets(t1), [t1]);
}

#[test]
fn closing_a_shared_pane_leaves_the_group() {
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    wb.split(p1, SplitDir::Horizontal);
    let t2 = wb.active_tab().unwrap();
    wb.set_shared(true, &is_term);
    assert!(wb.shared_on());
    wb.close(t2);
    assert!(!wb.shared_on());
    assert!(wb.shared_panes().is_empty());
    assert_eq!(wb.input_targets(t1), [t1]);
}

#[test]
fn closing_one_of_three_shared_panes_keeps_the_rest() {
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    let p2 = wb.split(p1, SplitDir::Horizontal);
    let t2 = wb.active_tab().unwrap();
    wb.split(p2, SplitDir::Horizontal);
    let t3 = wb.active_tab().unwrap();
    wb.set_shared(true, &is_term);
    wb.close(t3);
    assert!(wb.shared_on());
    assert_eq!(wb.input_targets(t1), [t1, t2]);
}

#[test]
fn moving_the_last_tab_out_of_a_shared_pane_drops_it() {
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    let p2 = wb.split(p1, SplitDir::Horizontal);
    let t2 = wb.active_tab().unwrap();
    wb.set_shared(true, &is_term);
    wb.move_tab(t2, p1, 0);
    assert!(!wb.shared_on());
    assert_eq!(wb.input_targets(t2), [t2]);
    assert!(wb.pane(p2).is_none());
}

#[test]
fn sharing_leaves_out_panes_without_a_terminal() {
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    let p2 = wb.split(p1, SplitDir::Horizontal);
    let t2 = wb.active_tab().unwrap();
    let p3 = wb.split(p2, SplitDir::Horizontal);
    let t3 = wb.active_tab().unwrap();
    // The third pane shows (say) a Files tab.
    let not_t3 = move |t: TabId| t != t3;
    wb.set_shared(true, &not_t3);
    assert_eq!(wb.shared_panes(), [p1, p2]);
    assert_eq!(wb.input_targets(t1), [t1, t2]);
    assert_eq!(wb.input_targets(t3), [t3]);
    assert!(!wb.shared_panes().contains(&p3));
    // Only one terminal pane: sharing stays off.
    let only_t1 = move |t: TabId| t == t1;
    wb.set_shared(true, &only_t1);
    assert!(!wb.shared_on());
}

/// Two shared shells side by side: the workbench, their panes and tabs.
fn two_shared() -> (Workbench, [PaneId; 2], [TabId; 2]) {
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    let p2 = wb.split(p1, SplitDir::Horizontal);
    let t2 = wb.active_tab().unwrap();
    wb.set_shared(true, &is_term);
    (wb, [p1, p2], [t1, t2])
}

#[test]
fn a_pane_split_off_a_shared_pane_joins_the_group() {
    let (mut wb, [p1, p2], [t1, t2]) = two_shared();
    // Through the picker, as the Split buttons do.
    let choose = wb.split_choose(p2, SplitDir::Vertical, false).unwrap();
    assert_eq!(wb.shared_live_count(), 2, "nothing to type into yet");
    let t3 = wb.open_in_place(choose, TabKind::Local, "3".into());
    let p3 = wb.pane_of(t3).unwrap();
    assert_eq!(wb.shared_panes(), [p1, p2, p3]);
    assert_eq!(wb.input_targets(t1), [t1, t2, t3]);
    // And with the tab named at once, as the web does.
    let kind = TabKind::Host(HostId::new());
    let (p4, _) = wb
        .split_with(p1, SplitDir::Vertical, kind, "4".into())
        .unwrap();
    assert!(wb.shared_panes().contains(&p4));
}

#[test]
fn a_tab_moved_out_of_a_shared_pane_stays_in_the_group() {
    let (mut wb, [_, p2], _) = two_shared();
    let t3 = wb.open(TabKind::Local, "3".into());
    let p3 = wb.split_moving(t3, p2, SplitDir::Vertical, false).unwrap();
    assert!(wb.shared_panes().contains(&p3));
}

#[test]
fn a_pane_split_off_one_left_out_is_left_out_too() {
    let (mut wb, [_, p2], _) = two_shared();
    let p3 = wb.split(p2, SplitDir::Vertical);
    wb.toggle_shared_pane(p3);
    let p4 = wb.split(p3, SplitDir::Horizontal);
    assert!(!wb.shared_panes().contains(&p4));
}

#[test]
fn a_split_while_sharing_is_off_shares_nothing() {
    let (mut wb, [_, p2], _) = two_shared();
    wb.set_shared(false, &is_term);
    wb.split(p2, SplitDir::Vertical);
    assert!(!wb.shared_on());
    assert!(wb.shared_panes().is_empty());
}

/// A look at Files in one of two shared panes does not end sharing.
#[test]
fn sharing_waits_while_a_pane_shows_another_tool() {
    let host = HostId::new();
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    let kind = TabKind::Host(host);
    let (_, t2) = wb
        .split_with(p1, SplitDir::Horizontal, kind, "2".into())
        .unwrap();
    wb.set_shared(true, &is_term);
    assert_eq!(wb.shared_note(), Some(SharedNote::On(2)));
    let files = wb.open(TabKind::Files(host), "2".into());
    assert!(!wb.end_sharing_if_alone());
    assert!(wb.shared_on());
    wb.activate(t1);
    assert_eq!(wb.shared_note(), Some(SharedNote::Waiting));
    wb.activate(t2);
    assert_eq!(wb.shared_note(), Some(SharedNote::On(2)));
    assert_eq!(wb.input_targets(t1), [t1, t2]);
    // Its session ends while Files shows: nothing to come back to.
    wb.activate(files);
    wb.set_status(t2, TabStatus::Disconnected("gone".into()));
    assert!(wb.end_sharing_if_alone());
    assert_eq!(wb.shared_note(), None);
}

#[test]
fn the_strip_says_when_the_current_pane_is_left_out() {
    let (mut wb, [p1, p2], _) = two_shared();
    let p3 = wb.split(p2, SplitDir::Vertical);
    assert_eq!(wb.shared_note(), Some(SharedNote::On(3)));
    wb.toggle_shared_pane(p3);
    assert_eq!(wb.shared_note(), Some(SharedNote::NotThisPane));
    wb.focus(p1);
    assert_eq!(wb.shared_note(), Some(SharedNote::On(2)));
    assert_eq!(
        SharedNote::On(2).text(),
        "Shared keyboard is on \u{b7} typing goes to 2 panes"
    );
}

#[test]
fn current_preset_follows_apply_preset() {
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    assert_eq!(wb.current_preset(), None);
    let p2 = wb.split(p1, SplitDir::Vertical);
    assert_eq!(wb.current_preset(), Some(LayoutPreset::Stacked));
    wb.split(p2, SplitDir::Horizontal);
    // A split by hand that matches no preset.
    assert_eq!(wb.current_preset(), None);
    for p in [
        LayoutPreset::SideBySide,
        LayoutPreset::Stacked,
        LayoutPreset::Grid,
        LayoutPreset::OneBigRest,
    ] {
        wb.apply_preset(p);
        assert_eq!(wb.current_preset(), Some(p));
    }
}

#[test]
fn live_terminal_tabs() {
    let mut wb = Workbench::new();
    let local = wb.open(TabKind::Local, "l".into());
    let host = wb.open(TabKind::Host(HostId::new()), "h".into());
    let files = wb.open(TabKind::Files(HostId::new()), "f".into());
    let dash = wb.open_dashboard();
    assert!(wb.tab(local).unwrap().is_live_terminal());
    assert!(wb.tab(host).unwrap().is_live_terminal());
    assert!(!wb.tab(files).unwrap().is_live_terminal());
    assert!(!wb.tab(dash).unwrap().is_live_terminal());
    wb.set_status(host, TabStatus::Disconnected("gone".into()));
    assert!(!wb.tab(host).unwrap().is_live_terminal());
}

#[test]
fn sharing_ends_when_fewer_than_two_live_terminals_remain() {
    let mut wb = Workbench::new();
    let t1 = wb.open(TabKind::Local, "1".into());
    let p1 = wb.pane_of(t1).unwrap();
    let p2 = wb.split(p1, SplitDir::Horizontal);
    let t2 = wb.active_tab().unwrap();
    wb.split(p2, SplitDir::Horizontal);
    let t3 = wb.active_tab().unwrap();
    wb.set_shared(true, &is_term);
    assert_eq!(wb.shared_live_count(), 3);
    // One session ends: two still live, sharing stays on.
    wb.set_status(t3, TabStatus::Disconnected("gone".into()));
    assert_eq!(wb.shared_live_count(), 2);
    assert!(!wb.end_sharing_if_alone());
    assert!(wb.shared_on());
    // Another ends: only one live terminal left, sharing turns off.
    wb.set_status(t2, TabStatus::Disconnected("gone".into()));
    assert_eq!(wb.shared_live_count(), 1);
    assert!(wb.end_sharing_if_alone());
    assert!(!wb.shared_on());
    assert_eq!(wb.shared_live_count(), 0);
    assert_eq!(wb.input_targets(t1), [t1]);
}

/// Review focus 5: a window saved by 0.5 with separate Files, Docker,
/// Services, tmux and Metrics tabs restores as host tabs with those tools
/// chosen, and nothing is lost.
#[test]
fn old_tool_tabs_fold_into_their_host_tab() {
    use opnterm_core::main_layout::ToolKind;
    let (h1, h2) = (HostId::new(), HostId::new());
    let mut wb = Workbench::new();
    let web = wb.open(TabKind::Host(h1), "web".into());
    let files = wb.open(TabKind::Files(h1), "web".into());
    let docker = wb.open(TabKind::Docker(h1), "web".into());
    let services = wb.open(TabKind::Services(h1), "web".into());
    let tmux = wb.open(TabKind::Tmux(h1), "web".into());
    let metrics = wb.open(TabKind::Metrics(h1), "web".into());
    // A host with no terminal tab: its first tool tab leads.
    let db_files = wb.open(TabKind::Files(h2), "db".into());
    let db_docker = wb.open(TabKind::Docker(h2), "db".into());
    let local = wb.open(TabKind::Local, "l".into());
    let pane = wb.focused();

    let entries = wb.entries(pane);
    assert_eq!(entries.len(), 3, "a host tab per host, and the local one");
    assert_eq!(entries[0].lead, web);
    assert_eq!(
        entries[0].members,
        vec![web, files, docker, services, tmux, metrics]
    );
    assert_eq!(entries[1].lead, db_files);
    assert_eq!(entries[1].members, vec![db_files, db_docker]);
    assert_eq!(entries[2].lead, local);
    // Nothing is lost: every old tab is still open.
    assert_eq!(wb.tabs().count(), 9);

    // Each tool is reachable from its host's tab, and the tool shown is
    // the one of the active tab.
    for (tool, tab) in [
        (ToolKind::Terminal, web),
        (ToolKind::Files, files),
        (ToolKind::Docker, docker),
        (ToolKind::Services, services),
        (ToolKind::Tmux, tmux),
        (ToolKind::Metrics, metrics),
    ] {
        assert_eq!(wb.tool_tab(h1, tool, Some(pane)), Some(tab));
        wb.activate(tab);
        let a = wb.active_tab().unwrap();
        assert_eq!(wb.tab(a).unwrap().kind.tool(), Some(tool));
        assert_eq!(wb.entry_of(a).unwrap().lead, web);
    }
    assert_eq!(wb.tool_tab(h2, ToolKind::Services, Some(pane)), None);

    // Closing the host's tab closes its tools with it; the other host and
    // the local tab stay.
    wb.request_close_entry(web);
    assert_eq!(wb.tabs().count(), 3);
    assert_eq!(wb.entries(pane).len(), 2);
}

#[test]
fn closing_an_entry_with_running_forwards_asks_before_closing_any_tool_tab() {
    let h = HostId::new();
    let mut wb = Workbench::new();
    let web = wb.open(TabKind::Host(h), "web".into());
    let files = wb.open(TabKind::Files(h), "web".into());
    let docker = wb.open(TabKind::Docker(h), "web".into());
    wb.set_forwards(web, ForwardMark::Running);
    // Asked, not closed: every tab is still there.
    assert!(!wb.request_close_entry(web));
    assert_eq!(wb.tabs().count(), 3);
    assert_eq!(wb.take_close_request(), Some(web));
    // Cancelled: nothing changed. Confirmed: the lead and its tools go.
    assert_eq!(wb.tabs().count(), 3);
    wb.close_entry(web);
    assert!(wb.tab(web).is_none() && wb.tab(files).is_none() && wb.tab(docker).is_none());
}

#[test]
fn a_second_terminal_tab_of_a_host_has_no_tools_of_its_own() {
    let h = HostId::new();
    let mut wb = Workbench::new();
    let a = wb.open(TabKind::Host(h), "web".into());
    let b = wb.open(TabKind::Host(h), "web".into());
    let f = wb.open(TabKind::Files(h), "web".into());
    let entries = wb.entries(wb.focused());
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].members, vec![a, f]);
    assert_eq!(entries[1].members, vec![b]);
}

#[test]
fn an_editor_is_a_tab_of_its_own_and_asks_before_it_loses_changes() {
    let mut w = Workbench::new();
    let host = HostId::new();
    let files = w.open(TabKind::Files(host), "web".into());
    let a = w.open(TabKind::Editor(host), "a.conf \u{b7} web".into());
    let b = w.open(TabKind::Editor(host), "b.conf \u{b7} web".into());
    let entries = w.entries(w.focused());
    let leads: Vec<_> = entries.iter().map(|e| e.lead).collect();
    assert_eq!(leads, [files, a, b]);
    assert!(entries.iter().all(|e| e.members.len() == 1));

    assert!(w.set_unsaved(a, true));
    assert!(!w.set_unsaved(a, true), "nothing new");
    assert!(!w.request_close_entry(a));
    assert_eq!(w.take_close_request(), Some(a));
    assert!(w.tab(a).is_some());
    assert!(w.request_close_entry(b));
    w.set_unsaved(a, false);
    assert!(w.request_close(a));
    assert!(w.tab(files).is_some());
}
