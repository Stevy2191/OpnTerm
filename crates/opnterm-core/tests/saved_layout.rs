// SPDX-License-Identifier: GPL-3.0-or-later
//! Tabs and splits put back after a restart or a refreshed page (#150).

use opnterm_core::ids::HostId;
use opnterm_core::tabs::{Layout, SavedLayout, SplitDir, TabId, TabKind, Workbench};

fn host(b: &mut Workbench, name: &str) -> TabId {
    b.open(TabKind::Host(HostId::new()), name.into())
}

/// a, b | c, with b in front on the left and the right pane focused.
fn two_panes() -> (Workbench, Vec<TabId>) {
    let mut b = Workbench::new();
    let start = b.active_tab();
    let one = host(&mut b, "a");
    let two = host(&mut b, "b");
    let left = b.focused();
    let (_, three) = b
        .split_with(
            left,
            SplitDir::Horizontal,
            TabKind::Host(HostId::new()),
            "c".into(),
        )
        .unwrap();
    if let Some(t) = start {
        b.close(t);
    }
    (b, vec![one, two, three])
}

fn json(l: &SavedLayout) -> SavedLayout {
    serde_json::from_str(&serde_json::to_string(l).unwrap()).unwrap()
}

#[test]
fn panes_come_back_with_their_tabs() {
    let (b, tabs) = two_panes();
    let saved = json(&b.save_layout(&tabs));

    // A new window: the same tabs, opened one after another in one pane.
    let mut n = Workbench::new();
    let again: Vec<_> = ["a", "b", "c"].iter().map(|t| host(&mut n, t)).collect();
    let ids: Vec<_> = again.iter().copied().map(Some).collect();
    n.restore_layout(&saved, &ids);

    assert_eq!(n.pane_count(), 2);
    let left = n.pane_of(again[0]).unwrap();
    let right = n.pane_of(again[2]).unwrap();
    assert_ne!(left, right);
    assert_eq!(n.pane_of(again[1]), Some(left));
    assert_eq!(n.pane(left).unwrap().1, Some(again[1]), "b was in front");
    assert_eq!(n.focused(), right);
    let Layout::Split { dir, ratio, .. } = n.layout() else {
        panic!("one pane")
    };
    assert_eq!(*dir, SplitDir::Horizontal);
    assert!((*ratio - 0.5).abs() < 0.01);
}

#[test]
fn a_tab_that_did_not_open_leaves_no_empty_pane() {
    let (b, tabs) = two_panes();
    let saved = b.save_layout(&tabs);
    let mut n = Workbench::new();
    let one = host(&mut n, "a");
    let two = host(&mut n, "b");
    n.restore_layout(&saved, &[Some(one), Some(two), None]);
    assert_eq!(n.pane_count(), 1);
    assert_eq!(n.active_tab(), Some(two));
}

#[test]
fn tabs_that_were_not_saved_stay() {
    let (b, tabs) = two_panes();
    // The first tab is not saved: its place is simply left out.
    let saved = b.save_layout(&tabs[1..]);
    let mut n = Workbench::new();
    let mine = host(&mut n, "opened meanwhile");
    let two = host(&mut n, "b");
    let three = host(&mut n, "c");
    n.restore_layout(&saved, &[Some(two), Some(three)]);
    assert_eq!(n.pane_count(), 2);
    assert!(n.pane_of(mine).is_some());
    assert_ne!(n.pane_of(two), n.pane_of(three));
}

#[test]
fn a_damaged_copy_changes_nothing() {
    let mut n = Workbench::new();
    let one = host(&mut n, "a");
    let before = n.layout().clone();
    // No such tab, and twice the same one.
    let bad: SavedLayout = serde_json::from_str(
        r#"{"split":{"dir":"Vertical","ratio":9.0,
            "a":{"pane":{"tabs":[7],"active":7,"focused":false}},
            "b":{"pane":{"tabs":[8,8],"active":null,"focused":true}}}}"#,
    )
    .unwrap();
    n.restore_layout(&bad, &[Some(one)]);
    assert_eq!(*n.layout(), before);
    assert_eq!(n.active_tab(), Some(one));
    // More panes than a window holds: left alone too.
    let many: Vec<_> = (0..6).map(|i| host(&mut n, &i.to_string())).collect();
    let mut l = String::from(r#"{"pane":{"tabs":[0],"active":0,"focused":true}}"#);
    for i in 1..6 {
        l = format!(
            r#"{{"split":{{"dir":"Horizontal","ratio":0.5,"a":{l},"b":{{"pane":{{"tabs":[{i}],"active":{i},"focused":false}}}}}}}}"#
        );
    }
    let ids: Vec<_> = many.into_iter().map(Some).collect();
    n.restore_layout(&serde_json::from_str(&l).unwrap(), &ids);
    assert_eq!(n.pane_count(), 1);
}
