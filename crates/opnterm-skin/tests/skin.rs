// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_skin::*;
use std::fs;

const GOOD: &str = r##"
[manifest]
name = "t"
min_app_version = "0.1.0"
[tokens]
ui_font = "Inter"
mono_font = "JetBrains Mono"
ui_size = 13.0
mono_size = 13.0
radius = 8.0
[colors]
"bg" = "#16181d"
"bg.sidebar" = "#1b1e24"
"bg.titlebar" = "#121419"
"bg.panel" = "#20242b"
"bg.input" = "#121419"
"border" = "#2c313a"
"text" = "#e6e8eb"
"text.muted" = "#9aa3ae"
"accent" = "#4fb3c8"
"accent.text" = "#0c1a1d"
"accent.soft" = "#4fb3c826"
"success" = "#5fd08a"
"warning" = "#f0a35e"
"danger" = "#f3b4b4"
"danger.bg" = "#3a2424"
"##;
const ANSI: &str = r##"ansi = ["#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000","#000000"]"##;

fn doc(manifest_min: &str, colors: &str) -> String {
    let mut s = GOOD.replace("0.1.0", manifest_min);
    if colors != GOOD {
        s = s.split("[colors]").next().unwrap().to_string() + "[colors]\n" + colors;
    }
    // ansi must precede tables to stay top-level
    format!("{ANSI}\n{s}")
}

#[test]
fn builtins_load_without_warnings() {
    for b in [Builtin::DefaultDark, Builtin::DefaultLight] {
        let l = builtin(b);
        assert!(l.warnings.is_empty(), "{b:?}: {:?}", l.warnings);
    }
    let d = builtin(Builtin::DefaultDark).skin;
    assert_eq!(d.tokens.colors["bg"], Rgba::parse("#16181d").unwrap());
    assert_eq!(d.tokens.colors["accent.soft"].a, 0x26);
    assert_eq!(d.variants.tab, TabShape::Rect);
}

#[test]
fn missing_color_is_error() {
    let colors = GOOD
        .split("[colors]")
        .nth(1)
        .unwrap()
        .replace("\"border\" = \"#2c313a\"", "");
    let err = parse_skin(&doc("0.1.0", &colors), None).unwrap_err();
    assert_eq!(err, SkinError::MissingColor("border".into()));
}

#[test]
fn low_contrast_warns() {
    let dir = tempfile::tempdir().unwrap();
    let colors = GOOD
        .split("[colors]")
        .nth(1)
        .unwrap()
        .replace("\"#e6e8eb\"", "\"#555555\"")
        .replace("\"bg\" = \"#16181d\"", "\"bg\" = \"#444444\"");
    fs::write(dir.path().join("skin.toml"), doc("0.1.0", &colors)).unwrap();
    let l = load_skin_dir(dir.path()).unwrap();
    assert!(l.warnings.iter().any(|w| w.fg == "text" && w.bg == "bg"));
}

#[test]
fn bad_color_is_error() {
    let colors = GOOD
        .split("[colors]")
        .nth(1)
        .unwrap()
        .replace("#2c313a", "nope");
    assert!(matches!(
        parse_skin(&doc("0.1.0", &colors), None),
        Err(SkinError::BadColor(_))
    ));
}

#[test]
fn contrast_known_values() {
    let black = Rgba::rgb(0, 0, 0);
    let white = Rgba::rgb(255, 255, 255);
    assert!((contrast_ratio(black, white) - 21.0).abs() < 0.01);
    let r = contrast_ratio(Rgba::rgb(0x77, 0x77, 0x77), white);
    assert!((r - 4.48).abs() < 0.02, "{r}");
}

#[test]
fn plain_wording_bypasses_override() {
    let s = parse_skin(
        &doc("0.1.0", GOOD.split("[colors]").nth(1).unwrap()),
        Some("[strings]\nnew_host = \"Summon host\"\n"),
    )
    .unwrap()
    .skin
    .strings;
    assert_eq!(s.get("new_host", false), "Summon host");
    assert_eq!(s.get("new_host", true), "New host");
    assert_eq!(s.get("no_such_key", false), "no_such_key");
    assert_eq!(s.get("save", false), "Save");
}

#[test]
fn too_new_skin_rejected() {
    let colors = GOOD.split("[colors]").nth(1).unwrap();
    assert!(matches!(
        parse_skin(&doc("99.0.0", colors), None),
        Err(SkinError::TooNew(_))
    ));
}

#[test]
fn highlight_defaults_and_overrides() {
    let plain = parse_skin(&doc("0.1.0", GOOD), None).unwrap().skin;
    assert_eq!(
        plain.highlight_color(Slot::Down),
        default_highlight(Slot::Down)
    );
    let with = format!(
        "{}\n[highlight]\ndown = \"#ff0000\"\nfuture_slot = \"#00ff00\"\n",
        doc("0.1.0", GOOD)
    );
    let s = parse_skin(&with, None).unwrap().skin;
    assert_eq!(s.highlight_color(Slot::Down), Rgba::rgb(255, 0, 0));
    assert_eq!(s.highlight_color(Slot::Up), default_highlight(Slot::Up));
    let bad = format!("{}\n[highlight]\ndown = \"red\"\n", doc("0.1.0", GOOD));
    assert!(matches!(
        parse_skin(&bad, None),
        Err(SkinError::BadColor(_))
    ));
}

#[test]
fn light_skin_highlight_contrast() {
    let light = builtin(Builtin::DefaultLight).skin;
    let bg = light.tokens.colors["bg"];
    for slot in Slot::ALL {
        let r = contrast_ratio(light.highlight_color(slot), bg);
        assert!(r >= 3.0, "{slot:?}: {r}");
    }
    // The dark defaults on a light background would warn.
    let colors = GOOD
        .split("[colors]")
        .nth(1)
        .unwrap()
        .replace("\"bg\" = \"#16181d\"", "\"bg\" = \"#f6f7f9\"");
    let on_light = doc("0.1.0", &colors);
    let l = parse_skin(&on_light, None).unwrap();
    assert!(l.warnings.iter().any(|w| w.fg.starts_with("highlight.")));
}
