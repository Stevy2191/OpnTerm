// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_highlight::*;

#[test]
fn builtins_parse_and_validate() {
    let ids: Vec<_> = builtin_profiles().iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["cisco-ios", "junos", "linux", "macos", "windows"]);
    for p in builtin_profiles() {
        assert!(!p.rules.is_empty());
        assert!(!p.detect.is_empty());
    }
}

#[test]
fn roundtrip_toml() {
    for p in builtin_profiles() {
        let back = parse_profile(&to_toml(p)).unwrap();
        assert_eq!(&back, p);
    }
}

#[test]
fn newer_version_refused() {
    let text = "version = 2\nid = \"x\"\nname = \"X\"\nnew_field = 1\n";
    assert_eq!(
        parse_profile(text),
        Err(ProfileError::NewerFormat {
            found: 2,
            supported: 1
        })
    );
}

#[test]
fn bad_pattern_named() {
    let text =
        "version = 1\nid = \"x\"\nname = \"X\"\n[[rule]]\nname = \"Broken\"\npattern = \"(\"\n";
    match parse_profile(text) {
        Err(ProfileError::BadPattern { rule, .. }) => assert_eq!(rule, "Broken"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn bad_color_and_slot() {
    for c in ["#12345", "red", "slot:nope", "#gggggg"] {
        let text = format!(
            "version = 1\nid = \"x\"\nname = \"X\"\n[[rule]]\nname = \"R\"\npattern = \"a\"\nfg = \"{c}\"\n"
        );
        assert_eq!(parse_profile(&text), Err(ProfileError::BadColor(c.into())));
    }
    assert_eq!(
        ColorRef::parse("slot:down"),
        Some(ColorRef::Slot(Slot::Down))
    );
    assert_eq!(
        ColorRef::parse("#0aFF10"),
        Some(ColorRef::Hex([10, 255, 16]))
    );
}

#[test]
fn bad_id() {
    for id in ["", "Upper", "has space", &"a".repeat(41)] {
        let text = format!("version = 1\nid = \"{id}\"\nname = \"X\"\n");
        assert_eq!(parse_profile(&text), Err(ProfileError::BadId(id.into())));
    }
}

#[test]
fn huge_pattern_rejected() {
    let text = "version = 1\nid = \"x\"\nname = \"X\"\n[[rule]]\nname = \"Big\"\npattern = \"a{1000}{1000}\"\n";
    assert!(matches!(
        parse_profile(text),
        Err(ProfileError::BadPattern { .. })
    ));
}

#[test]
fn slugs() {
    assert_eq!(slugify("My Switch (lab)"), "my-switch-lab");
    assert_eq!(slugify("!!!"), "profile");
    assert!(valid_id(&slugify(&"Long name ".repeat(10))));
}
