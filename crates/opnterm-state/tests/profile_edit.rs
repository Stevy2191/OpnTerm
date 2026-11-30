// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_highlight::{ColorRef, Highlighter, Slot, builtin_profiles};
use opnterm_state::*;

#[test]
fn draft_roundtrip() {
    for p in builtin_profiles() {
        assert_eq!(&ProfileDraft::from_profile(p).to_profile().unwrap(), p);
    }
}

#[test]
fn invalid_pattern_reported_per_rule() {
    let mut d = ProfileDraft::from_profile(&builtin_profiles()[0]);
    d.set_pattern(1, "(unclosed");
    let i = d.add_rule();
    let problems = d.validate();
    assert_eq!(problems.iter().map(|p| p.0).collect::<Vec<_>>(), [1, i]);
    assert!(d.to_profile().is_err());
    // The preview still works, without the broken rules.
    let hl = Highlighter::lenient(&d.preview_profile());
    assert!(!hl.spans("Gi1/0/1 down").is_empty());
}

#[test]
fn edit_builtin_saves_as_override() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = ProfileLibrary::load(dir.path());
    let mut d = ProfileDraft::from_profile(lib.get("cisco-ios").unwrap());
    d.set_color(2, Some(ColorRef::Hex([0xff, 0, 0])));
    lib.save(d.to_profile().unwrap()).unwrap();
    assert!(lib.is_override("cisco-ios"));
    assert_eq!(
        lib.get("cisco-ios").unwrap().rules[2].fg,
        Some(ColorRef::Hex([0xff, 0, 0]))
    );
}

#[test]
fn duplicate_gets_unique_id() {
    let d = ProfileDraft::from_profile(&builtin_profiles()[0]);
    let c = d.duplicate_as("Cisco IOS", &["cisco-ios"]);
    assert_eq!(c.id, "cisco-ios-2");
    assert_eq!(c.rules, d.rules);
    let c = d.duplicate_as("Cisco IOS", &["cisco-ios", "cisco-ios-2"]);
    assert_eq!(c.id, "cisco-ios-3");
    let n = ProfileDraft::new_named(&"x".repeat(60), &[&"x".repeat(40)]);
    assert!(n.id.len() <= 40 && n.id.ends_with("-2"));
}

#[test]
fn move_rule_changes_precedence() {
    let mut d = ProfileDraft::new_named("T", &[]);
    let a = d.add_rule();
    d.set_pattern(a, "abc");
    d.set_color(a, Some(ColorRef::Slot(Slot::Up)));
    let b = d.add_rule();
    d.set_pattern(b, "b");
    d.set_color(b, Some(ColorRef::Slot(Slot::Down)));
    let mid = |d: &ProfileDraft| {
        Highlighter::new(&d.to_profile().unwrap())
            .unwrap()
            .spans("abc")
            .into_iter()
            .find(|s| s.range.contains(&1))
            .unwrap()
            .fg
    };
    assert_eq!(mid(&d), Some(ColorRef::Slot(Slot::Down)));
    d.move_rule(1, 0);
    assert_eq!(mid(&d), Some(ColorRef::Slot(Slot::Up)));
    d.toggle(0, Attr::Bold);
    assert!(d.rules[0].bold);
}

#[test]
fn preview_sample_highlights() {
    let hl = Highlighter::new(&builtin_profiles()[0]).unwrap();
    let lit = PREVIEW_SAMPLE.lines().filter(|l| !hl.spans(l).is_empty());
    // Every line but the column header.
    assert_eq!(lit.count(), PREVIEW_SAMPLE.lines().count() - 1);
}
