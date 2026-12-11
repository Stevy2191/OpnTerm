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

#[test]
fn toggle_and_close_removes_selection() {
    let (mut wb, a, b, _, _) = bench();
    wb.toggle_selected(a);
    wb.toggle_selected(b);
    assert_eq!(wb.selected(), [a, b]);
    wb.toggle_selected(a);
    assert_eq!(wb.selected(), [b]);
    wb.close(b);
    assert!(wb.selected().is_empty());
    wb.toggle_selected(TabId(999));
    assert!(wb.selected().is_empty());
}

#[test]
fn plan_this_selected_all() {
    let (mut wb, a, b, c, f) = bench();
    let all_terms = |_| true;
    wb.activate(a);
    assert_eq!(plan_send(&wb, SendTarget::ThisTab, &all_terms).send_to, [a]);
    wb.toggle_selected(c);
    wb.toggle_selected(f);
    assert_eq!(
        plan_send(&wb, SendTarget::Selected, &all_terms).send_to,
        [c]
    );
    assert_eq!(
        plan_send(&wb, SendTarget::All, &all_terms).send_to,
        [a, b, c]
    );
    // A tab without a terminal view yet is left out.
    let only_a = move |t: TabId| t == a;
    assert_eq!(plan_send(&wb, SendTarget::All, &only_a).send_to, [a]);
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
    // Closed tabs in the selection never reach the plan.
    wb.toggle_selected(b);
    wb.close(b);
    assert!(
        plan_send(&wb, SendTarget::Selected, &|_| true)
            .send_to
            .is_empty()
    );
}

#[test]
fn confirm_only_for_multiple() {
    let (mut wb, a, b, _, _) = bench();
    wb.activate(a);
    assert!(!plan_send(&wb, SendTarget::ThisTab, &|_| true).needs_confirm);
    wb.toggle_selected(a);
    wb.toggle_selected(b);
    assert!(plan_send(&wb, SendTarget::Selected, &|_| true).needs_confirm);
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
