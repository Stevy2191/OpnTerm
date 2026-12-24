// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;

use opnterm_core::ids::HostId;
use opnterm_state::*;

fn vals(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn placeholders_basic() {
    assert_eq!(
        placeholders("int {port}\ndesc {name} {port}"),
        ["port", "name"]
    );
    assert_eq!(placeholders("plain text"), Vec::<String>::new());
    assert_eq!(placeholders("{a-b_1}{_x}"), ["a-b_1", "_x"]);
}

#[test]
fn literal_braces_untouched() {
    let junos = "set interfaces ge-0/0/0 { mtu {mtu}; }";
    assert_eq!(placeholders(junos), ["mtu"]);
    assert_eq!(
        render(junos, &vals(&[("mtu", "9000")])).unwrap(),
        "set interfaces ge-0/0/0 { mtu 9000; }"
    );
    assert!(placeholders("{{x}}").is_empty());
    assert_eq!(render("{{x}}", &BTreeMap::new()).unwrap(), "{x}");
    assert!(placeholders("echo ${HOME}").is_empty());
    assert_eq!(
        render("echo ${HOME}", &BTreeMap::new()).unwrap(),
        "echo ${HOME}"
    );
    let json = r#"curl -d '{"a": {"b": 1}}' x"#;
    assert!(placeholders(json).is_empty());
    assert_eq!(render(json, &BTreeMap::new()).unwrap(), json);
    assert!(placeholders("{1abc} { spaced } {}").is_empty());
}

#[test]
fn render_missing_value_errors() {
    assert_eq!(
        render("int {port}", &BTreeMap::new()),
        Err(MissingValue("port".into()))
    );
}

#[test]
fn to_wire_crlf() {
    assert_eq!(to_wire("show ver"), b"show ver\r");
    assert_eq!(to_wire("conf t\nint x\n"), b"conf t\rint x\r");
    assert_eq!(to_wire("a\r\nb"), b"a\rb\r");
}

fn bench() -> (Workbench, TabId, TabId, TabId, TabId) {
    let mut wb = Workbench::new();
    let a = wb.open(TabKind::Host(HostId::new()), "a".into());
    let b = wb.open(TabKind::Host(HostId::new()), "b".into());
    let c = wb.open(TabKind::Local, "c".into());
    let f = wb.open(TabKind::Files(HostId::new()), "files".into());
    for t in [a, b, c, f] {
        wb.set_status(t, TabStatus::Connected);
    }
    (wb, a, b, c, f)
}

/// `bench()` with a second pane showing `b` (after the new pane's own
/// Local tab); the first pane shows `a`.
fn split_bench() -> (Workbench, TabId, TabId, TabId, TabId) {
    let (mut wb, a, b, c, f) = bench();
    let first = wb.pane_of(a).unwrap();
    let second = wb.split(first, SplitDir::Horizontal);
    wb.move_tab(b, second, 1);
    wb.activate(a);
    (wb, a, b, c, f)
}

#[test]
fn plan_this_shared_all() {
    let (mut wb, a, b, c, f) = split_bench();
    let extra = TabId(f.0 + 1);
    let all_terms = |_| true;
    wb.activate(a);
    assert_eq!(plan_send(&wb, SendTarget::ThisTab, &all_terms).send_to, [a]);
    // Sharing off: the group is empty.
    assert!(
        plan_send(&wb, SendTarget::Shared, &all_terms)
            .send_to
            .is_empty()
    );
    wb.set_shared(true, &|_| true);
    let shared = plan_send(&wb, SendTarget::Shared, &all_terms).send_to;
    assert_eq!(shared, [a, b]);
    assert!(!shared.contains(&f));
    assert_eq!(
        plan_send(&wb, SendTarget::All, &all_terms).send_to,
        [a, b, c, extra]
    );
    // A tab without a terminal view yet is left out.
    let only_a = move |t: TabId| t == a;
    assert_eq!(plan_send(&wb, SendTarget::All, &only_a).send_to, [a]);
}

#[test]
fn send_to_shared_counts_the_group() {
    let (mut wb, ..) = split_bench();
    wb.set_shared(true, &|_| true);
    assert_eq!(
        plan_send(&wb, SendTarget::Shared, &|_| true).send_to.len(),
        wb.shared_panes().len()
    );
}

#[test]
fn the_shared_keyboard_takes_snippets_with_it() {
    use SendTarget::{All, Shared, ThisTab};
    // Turned on: snippets go where typing goes, whatever was picked.
    assert_eq!(ThisTab.with_sharing(0, 2), Shared);
    assert_eq!(All.with_sharing(0, 3), Shared);
    // Picked since: a pane joining or leaving does not undo it.
    assert_eq!(ThisTab.with_sharing(2, 3), ThisTab);
    assert_eq!(Shared.with_sharing(3, 2), Shared);
    // Turned off: back to this pane.
    assert_eq!(Shared.with_sharing(2, 0), ThisTab);
    assert_eq!(All.with_sharing(2, 0), All);
}

#[test]
fn a_snippet_from_the_palette_goes_where_typing_goes() {
    let (mut wb, a, b, c, _) = split_bench();
    assert_eq!(SendTarget::like_typing(&wb), SendTarget::ThisTab);
    wb.set_shared(true, &|_| true);
    assert_eq!(SendTarget::like_typing(&wb), SendTarget::Shared);
    // A pane left out of the group types for itself.
    let third = wb.split(wb.pane_of(b).unwrap(), SplitDir::Vertical);
    wb.move_tab(c, third, 0);
    wb.toggle_shared_pane(third);
    wb.activate(c);
    assert_eq!(SendTarget::like_typing(&wb), SendTarget::ThisTab);
    wb.activate(a);
    assert_eq!(SendTarget::like_typing(&wb), SendTarget::Shared);
}

#[test]
fn the_nmap_page_gets_no_snippets() {
    let (mut wb, ..) = bench();
    let before = plan_send(&wb, SendTarget::All, &|_| true).send_to;
    let (n, _) = wb.open_nmap();
    let after = plan_send(&wb, SendTarget::All, &|_| true).send_to;
    assert_eq!(after, before);
    assert!(!after.contains(&n));
}

#[test]
fn disconnected_skipped_and_reported() {
    let (mut wb, _, b, _, _) = bench();
    wb.set_status(b, TabStatus::Disconnected("gone".into()));
    let p = plan_send(&wb, SendTarget::All, &|_| true);
    assert_eq!((p.send_to.len(), p.skipped_disconnected), (2, 1));
    assert_eq!(
        send_summary(p.send_to.len(), p.skipped_disconnected),
        "Sent to 2 of 3 tabs (1 disconnected)"
    );
}

#[test]
fn confirm_only_for_multiple() {
    let (mut wb, a, ..) = split_bench();
    wb.activate(a);
    assert!(!plan_send(&wb, SendTarget::ThisTab, &|_| true).needs_confirm);
    wb.set_shared(true, &|_| true);
    assert!(plan_send(&wb, SendTarget::Shared, &|_| true).needs_confirm);
}

#[test]
fn summary_texts() {
    assert_eq!(send_summary(1, 0), "Sent to 1 tab");
    assert_eq!(send_summary(3, 0), "Sent to 3 tabs");
    assert_eq!(send_summary(0, 1), "Sent to 0 of 1 tab (1 disconnected)");
}

#[test]
fn escaped_placeholder_and_nested_json() {
    assert_eq!(
        render("a {{port}} b", &BTreeMap::new()).unwrap(),
        "a {port} b"
    );
    let j = r#"{"x": {"y": {"z": 1}}}"#;
    assert_eq!(render(j, &BTreeMap::new()).unwrap(), j);
}

#[test]
fn folder_names_are_cleaned_and_kept_once() {
    use opnterm_state::{clean_folder, folder_names, in_folder};
    assert_eq!(clean_folder("  Cisco   core  "), "Cisco core");
    assert_eq!(clean_folder("   "), "");
    assert_eq!(clean_folder(&"x".repeat(80)).len(), 60);
    assert_eq!(
        folder_names(["juniper", "", "Cisco", "JUNIPER", " cisco "]),
        vec!["Cisco".to_string(), "juniper".to_string()]
    );
    assert!(in_folder("Cisco  core", "cisco core"));
    assert!(!in_folder("", "cisco"));
}

#[test]
fn snippets_group_by_folder_with_loose_ones_first() {
    use opnterm_state::by_folder;
    let items = vec![
        ("a", "Linux"),
        ("b", ""),
        ("c", "cisco"),
        ("d", "linux"),
        ("e", ""),
    ];
    let groups = by_folder(items, |(_, f)| f);
    let names: Vec<(Option<&str>, Vec<&str>)> = groups
        .iter()
        .map(|(n, v)| (n.as_deref(), v.iter().map(|(i, _)| *i).collect()))
        .collect();
    assert_eq!(
        names,
        vec![
            (None, vec!["b", "e"]),
            (Some("cisco"), vec!["c"]),
            (Some("Linux"), vec!["a", "d"]),
        ]
    );
    let only: Vec<(&str, &str)> = vec![("a", "Ops")];
    assert_eq!(by_folder(only, |(_, f)| f)[0].0.as_deref(), Some("Ops"));
}
