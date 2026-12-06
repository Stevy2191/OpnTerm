// SPDX-License-Identifier: GPL-3.0-or-later
//! The command palette's search: every word must match; a title that
//! starts with the query beats one with a word starting with it, which
//! beats one that only contains it; ties keep the given order.
use opnterm_core::palette::{Entry, Kind, search};

fn e(kind: Kind, title: &str, detail: &str) -> Entry<&'static str> {
    Entry {
        kind,
        title: title.into(),
        detail: detail.into(),
        target: "",
    }
}

fn titles(v: &[&Entry<&'static str>]) -> Vec<String> {
    v.iter().map(|e| e.title.clone()).collect()
}

#[test]
fn an_empty_query_lists_everything_in_order() {
    let all = [
        e(Kind::Tab, "nas", ""),
        e(Kind::Host, "web", ""),
        e(Kind::Page, "Dashboard", ""),
    ];
    assert_eq!(titles(&search(&all, "  ", 10)), ["nas", "web", "Dashboard"]);
    assert_eq!(search(&all, "", 2).len(), 2);
}

#[test]
fn prefix_beats_word_start_beats_inside() {
    let all = [
        e(Kind::Host, "cobweb", "10.0.0.3"),
        e(Kind::Host, "old web", "10.0.0.2"),
        e(Kind::Host, "web-1", "10.0.0.1"),
        e(Kind::Host, "db", "web.lan"),
    ];
    assert_eq!(
        titles(&search(&all, "WEB", 10)),
        ["web-1", "old web", "cobweb", "db"]
    );
}

#[test]
fn every_word_must_match_title_or_detail() {
    let all = [
        e(Kind::Host, "web", "Lab · admin@10.0.0.1"),
        e(Kind::Host, "web", "Home · root@10.0.0.9"),
        e(Kind::Snippet, "Restart web", "systemctl restart nginx"),
    ];
    assert_eq!(search(&all, "web lab", 10).len(), 1);
    assert_eq!(
        search(&all, "web lab", 10)[0].detail,
        "Lab · admin@10.0.0.1"
    );
    assert_eq!(titles(&search(&all, "nginx", 10)), ["Restart web"]);
    assert!(search(&all, "nothing", 10).is_empty());
}

#[test]
fn kinds_have_labels() {
    assert_eq!(Kind::Tab.label(), "Tab");
    assert_eq!(Kind::Host.label(), "Host");
    assert_eq!(Kind::Snippet.label(), "Snippet");
    assert_eq!(Kind::Page.label(), "Go to");
    assert_eq!(Kind::Action.label(), "Action");
}
