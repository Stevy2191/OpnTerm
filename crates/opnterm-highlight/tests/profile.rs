// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_highlight::*;

#[test]
fn builtins_parse_and_validate() {
    let ids: Vec<_> = builtin_profiles().iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "cisco-ios",
            "edgeswitch",
            "junos",
            "linux",
            "macos",
            "windows"
        ]
    );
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

fn builtin(id: &str) -> &'static Profile {
    builtin_profiles().iter().find(|p| p.id == id).unwrap()
}

fn drops(p: &Profile, line: &str) -> bool {
    let c = p.config.as_ref().unwrap();
    c.drop.iter().any(|d| compile(d).unwrap().is_match(line))
}

#[test]
fn cisco_ios_has_enable_and_config() {
    let p = builtin("cisco-ios");
    assert_eq!(p.enable.as_ref().unwrap().command, "enable");
    assert_eq!(p.config.as_ref().unwrap().command, "show running-config");
    assert!(drops(
        p,
        "! Last configuration change at 10:40:38 UTC Mon Dec 21 2026"
    ));
    assert!(drops(p, "ntp clock-period 17179870"));
    assert!(!drops(p, "hostname core-sw-01"));
}

#[test]
fn edgeswitch_is_recognised() {
    let id = |line: &str| detect(builtin_profiles(), &[line]).map(|p| p.id.as_str());
    assert_eq!(id("(EdgeSwitch) >"), Some("edgeswitch"));
    assert_eq!(id("(UBNT EdgeSwitch) #"), Some("edgeswitch"));
    assert_eq!(id("(UBNT EdgeSwitch) (Config)#"), Some("edgeswitch"));
    assert_eq!(id("core-sw-01#"), Some("cisco-ios"));
}

#[test]
fn edgeswitch_paging_and_drop() {
    let p = builtin("edgeswitch");
    let pg = p.paging.as_ref().unwrap();
    assert_eq!(pg.off_command.as_deref(), Some("terminal length 0"));
    let more = compile(pg.more_pattern.as_deref().unwrap()).unwrap();
    assert!(more.is_match("--More-- or (q)uit"));
    assert!(drops(
        p,
        "!System Up Time          \"5 days 3 hrs 2 mins 10 secs\""
    ));
    assert!(drops(
        p,
        "!Current SNTP Synchronized Time: Dec 21 10:40:38 2026 UTC"
    ));
}

#[test]
fn enable_and_config_are_checked_and_survive_a_round_trip() {
    let bad =
        "version = 1\nid = \"x\"\nname = \"X\"\n[config]\ncommand = \"show run\"\ndrop = ['(']\n";
    assert!(matches!(
        parse_profile(bad),
        Err(ProfileError::BadPattern { .. })
    ));
    let bad = "version = 1\nid = \"x\"\nname = \"X\"\n[config]\ncommand = \"\"\n";
    assert!(parse_profile(bad).is_err());
    for p in builtin_profiles() {
        assert_eq!(&parse_profile(&to_toml(p)).unwrap(), p);
    }
    for id in ["linux", "macos", "windows", "junos"] {
        assert!(builtin(id).config.is_none(), "{id}");
    }
}
