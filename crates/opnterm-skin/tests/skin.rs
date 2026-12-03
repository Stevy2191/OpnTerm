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
    // The Torn logo's colours: iron background, copper accent.
    assert_eq!(d.tokens.colors["bg"], Rgba::parse("#1c2026").unwrap());
    assert_eq!(d.tokens.colors["accent"], Rgba::parse("#e8823f").unwrap());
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

#[test]
fn all_builtins_load_without_warnings() {
    for b in builtins() {
        let l = builtin(*b);
        assert!(l.warnings.is_empty(), "{b:?}: {:?}", l.warnings);
        assert_eq!(Builtin::from_key(b.key()), Some(*b));
    }
    let s = builtin(Builtin::Steampunk).skin;
    assert_eq!(s.variants.tab, TabShape::Tag);
    assert_eq!(s.variants.frame, FrameStyle::Brass);
    assert_eq!(s.variants.card, CardStyle::IndexCard);
    assert_eq!(s.tokens.display_font.as_deref(), Some("Cinzel"));
    let c = builtin(Builtin::Cursed).skin;
    assert_eq!(c.variants.status_bar, StatusBarStyle::Heartbeat);
    assert_eq!(c.variants.terminal_frame, TerminalFrame::Mirror);
    assert_eq!(
        c.highlight_color(Slot::Down),
        Rgba::parse("#ff5a4f").unwrap()
    );
}

#[test]
fn old_skin_without_new_slots_loads_with_defaults() {
    let s = parse_skin(&doc("0.1.0", GOOD), None).unwrap().skin;
    assert_eq!(s.variants.frame, FrameStyle::None);
    assert_eq!(s.variants.title, TitleStyle::Plain);
    assert_eq!(s.variants.status_dot, DotStyle::Dot);
    assert_eq!(s.tokens.display_font, None);
}

#[test]
fn cursed_wording_and_plain_toggle() {
    let c = builtin(Builtin::Cursed).skin;
    assert_eq!(c.strings.get("new_host", false), "Summon host");
    assert_eq!(c.strings.get("new_host", true), "New host");
    assert_eq!(c.strings.get("snippets", false), "Incantations");
    assert_eq!(c.strings.get("send", true), "Send");
    let s = builtin(Builtin::Steampunk).skin;
    assert_eq!(
        s.strings.get("vault_locked", false),
        "Vault sealed \u{2014} turn the key"
    );
}

#[test]
fn extra_color_lookup_with_fallback() {
    let s = builtin(Builtin::Steampunk).skin;
    let fallback = Rgba::rgb(1, 2, 3);
    assert_eq!(
        s.color_or("brass", fallback),
        Rgba::parse("#b8923f").unwrap()
    );
    assert_eq!(s.color_or("blood", fallback), fallback);
}

#[test]
fn classic_keeps_the_original_cyan_look() {
    let c = builtin(Builtin::Classic);
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    assert_eq!(c.skin.manifest.name, "Classic");
    assert_eq!(c.skin.tokens.colors["bg"], Rgba::parse("#16181d").unwrap());
    assert_eq!(
        c.skin.tokens.colors["accent"],
        Rgba::parse("#4fb3c8").unwrap()
    );
    assert_eq!(Builtin::from_key("classic"), Some(Builtin::Classic));
}

#[test]
fn every_builtin_has_its_own_status_bar() {
    let want = [
        (Builtin::DefaultDark, StatusBarStyle::Forge),
        (Builtin::DefaultLight, StatusBarStyle::Waveform),
        (Builtin::Classic, StatusBarStyle::Lights),
        (Builtin::Copper, StatusBarStyle::Current),
        (Builtin::Steampunk, StatusBarStyle::Instruments),
        (Builtin::Cursed, StatusBarStyle::Heartbeat),
    ];
    for (b, style) in want {
        assert_eq!(builtin(b).skin.variants.status_bar, style, "{b:?}");
    }
    // No two built-ins share a traffic display.
    let mut seen: Vec<StatusBarStyle> = builtins()
        .iter()
        .map(|b| builtin(*b).skin.variants.status_bar)
        .collect();
    let n = seen.len();
    seen.sort_by_key(|s| s.key());
    seen.dedup();
    assert_eq!(seen.len(), n);
}

#[test]
fn every_status_bar_value_parses() {
    for style in StatusBarStyle::ALL {
        let s = format!(
            "{}\n[variants]\nstatus_bar = \"{}\"\n",
            doc("0.1.0", GOOD),
            style.key()
        );
        let skin = parse_skin(&s, None).unwrap().skin;
        assert_eq!(skin.variants.status_bar, style);
    }
    // An unknown value is still refused, as before.
    let bad = format!(
        "{}\n[variants]\nstatus_bar = \"lava\"\n",
        doc("0.1.0", GOOD)
    );
    assert!(parse_skin(&bad, None).is_err());
}

#[test]
fn readme_lists_every_status_bar_style() {
    let readme = include_str!("../README.md");
    let docs = include_str!("../../../docs/CUSTOMIZING.md");
    for style in StatusBarStyle::ALL {
        let key = style.key();
        assert!(readme.contains(&format!("`{key}`")), "README: {key}");
        assert!(docs.contains(key), "CUSTOMIZING.md: {key}");
    }
}

// The value written in `skin.toml` for each variant. The matches are
// exhaustive, so a new variant does not compile until it is named here, and
// `every_variant_value_parses_and_is_documented` then checks that it parses
// and that the docs list it.
fn tab_key(v: TabShape) -> &'static str {
    match v {
        TabShape::Rect => "rect",
        TabShape::Arched => "arched",
        TabShape::Tag => "tag",
        TabShape::Connector => "connector",
    }
}
fn button_key(v: ButtonStyle) -> &'static str {
    match v {
        ButtonStyle::Flat => "flat",
        ButtonStyle::Pill => "pill",
        ButtonStyle::Seal => "seal",
        ButtonStyle::Connector => "connector",
    }
}
fn section_header_key(v: SectionHeaderStyle) -> &'static str {
    match v {
        SectionHeaderStyle::Label => "label",
        SectionHeaderStyle::Plaque => "plaque",
        SectionHeaderStyle::Blackletter => "blackletter",
    }
}
fn frame_key(v: FrameStyle) -> &'static str {
    match v {
        FrameStyle::None => "none",
        FrameStyle::Brass => "brass",
        FrameStyle::Drips => "drips",
        FrameStyle::Circuit => "circuit",
    }
}
fn title_key(v: TitleStyle) -> &'static str {
    match v {
        TitleStyle::Plain => "plain",
        TitleStyle::Nameplate => "nameplate",
        TitleStyle::Blackletter => "blackletter",
        TitleStyle::Silkscreen => "silkscreen",
    }
}
fn status_dot_key(v: DotStyle) -> &'static str {
    match v {
        DotStyle::Dot => "dot",
        DotStyle::Bulb => "bulb",
        DotStyle::Candle => "candle",
        DotStyle::Pad => "pad",
    }
}
fn terminal_frame_key(v: TerminalFrame) -> &'static str {
    match v {
        TerminalFrame::None => "none",
        TerminalFrame::Porthole => "porthole",
        TerminalFrame::Mirror => "mirror",
        TerminalFrame::Component => "component",
    }
}
fn card_key(v: CardStyle) -> &'static str {
    match v {
        CardStyle::Card => "card",
        CardStyle::IndexCard => "index_card",
        CardStyle::Slab => "slab",
    }
}

/// Every slot with its values in the docs' order, read back through the
/// parsed skin.
type VariantSlot = (
    &'static str,
    Vec<&'static str>,
    fn(&Variants) -> &'static str,
);

fn variant_slots() -> Vec<VariantSlot> {
    vec![
        ("tab", vec!["rect", "arched", "tag", "connector"], |v| {
            tab_key(v.tab)
        }),
        ("button", vec!["flat", "pill", "seal", "connector"], |v| {
            button_key(v.button)
        }),
        (
            "section_header",
            vec!["label", "plaque", "blackletter"],
            |v| section_header_key(v.section_header),
        ),
        ("frame", vec!["none", "brass", "drips", "circuit"], |v| {
            frame_key(v.frame)
        }),
        (
            "title",
            vec!["plain", "nameplate", "blackletter", "silkscreen"],
            |v| title_key(v.title),
        ),
        ("status_dot", vec!["dot", "bulb", "candle", "pad"], |v| {
            status_dot_key(v.status_dot)
        }),
        (
            "terminal_frame",
            vec!["none", "porthole", "mirror", "component"],
            |v| terminal_frame_key(v.terminal_frame),
        ),
        ("card", vec!["card", "index_card", "slab"], |v| {
            card_key(v.card)
        }),
    ]
}

#[test]
fn every_variant_value_parses_and_is_documented() {
    // Line breaks in the docs do not matter.
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let readme = flat(include_str!("../README.md"));
    let docs = flat(include_str!("../../../docs/CUSTOMIZING.md"));
    for (slot, values, read) in variant_slots() {
        for value in &values {
            let s = format!("{}\n[variants]\n{slot} = \"{value}\"\n", doc("0.1.0", GOOD));
            let skin = parse_skin(&s, None)
                .unwrap_or_else(|e| panic!("{slot} = {value}: {e}"))
                .skin;
            assert_eq!(read(&skin.variants), *value, "{slot}");
        }
        let readme_list = format!("`{slot}` ({})", values.join("|"));
        assert!(readme.contains(&readme_list), "README: {readme_list}");
        let docs_list = format!("`{slot}` ({})", values.join(", "));
        assert!(docs.contains(&docs_list), "CUSTOMIZING.md: {docs_list}");
    }
    // Unknown values are still refused, as before.
    for slot in [
        "tab",
        "frame",
        "title",
        "status_dot",
        "terminal_frame",
        "button",
    ] {
        let bad = format!("{}\n[variants]\n{slot} = \"lava\"\n", doc("0.1.0", GOOD));
        assert!(parse_skin(&bad, None).is_err(), "{slot}");
    }
}

#[test]
fn copper_is_now_copper_circuit() {
    let l = builtin(Builtin::Copper);
    assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    let s = l.skin;
    // Same id, so existing settings keep it.
    assert_eq!(Builtin::Copper.key(), "copper");
    assert_eq!(s.manifest.name, "Copper Circuit");
    assert_eq!(s.manifest.version, "2.0.0");
    // Its copper-brown colours stay.
    assert_eq!(s.tokens.colors["bg"], Rgba::parse("#1a1410").unwrap());
    assert_eq!(s.tokens.colors["accent"], Rgba::parse("#e0925a").unwrap());
    let fallback = Rgba::rgb(1, 2, 3);
    assert_eq!(
        s.color_or("gold", fallback),
        Rgba::parse("#e8b85a").unwrap()
    );
    assert_eq!(
        s.color_or("gold.dark", fallback),
        Rgba::parse("#b8892e").unwrap()
    );
    assert_eq!(
        s.color_or("trace", fallback),
        Rgba::parse("#c9a24a").unwrap()
    );
    let v = s.variants;
    assert_eq!(v.frame, FrameStyle::Circuit);
    assert_eq!(v.tab, TabShape::Connector);
    assert_eq!(v.button, ButtonStyle::Connector);
    assert_eq!(v.title, TitleStyle::Silkscreen);
    assert_eq!(v.status_dot, DotStyle::Pad);
    assert_eq!(v.terminal_frame, TerminalFrame::Component);
    assert_eq!(v.status_bar, StatusBarStyle::Current);
    // Older apps, which do not know the circuit variants, refuse it cleanly.
    let min = semver_tuple(&s.manifest.min_app_version);
    assert!(min >= (0, 3, 0), "{}", s.manifest.min_app_version);
}

fn semver_tuple(v: &str) -> (u64, u64, u64) {
    let mut it = v.split('.').map(|p| p.parse::<u64>().unwrap());
    (it.next().unwrap(), it.next().unwrap(), it.next().unwrap())
}

/// Whether a skin uses a variant value that is new after 0.3.0 (the
/// circuit set).
fn uses_circuit_values(v: &Variants) -> bool {
    v.frame == FrameStyle::Circuit
        || v.tab == TabShape::Connector
        || v.button == ButtonStyle::Connector
        || v.status_dot == DotStyle::Pad
        || v.terminal_frame == TerminalFrame::Component
        || v.title == TitleStyle::Silkscreen
}

#[test]
fn circuit_skins_ask_for_the_release_that_has_them() {
    // 0.3.0 is released without the circuit values: it would refuse such a
    // skin with an "unknown variant" error instead of "needs a newer
    // OpnTerm". A built-in may not ask for more than the app's own version,
    // so while the app is 0.3.0 the skins say 0.3.0; once the version is
    // bumped, this fails until their `min_app_version` is raised too.
    let app = semver_tuple(env!("CARGO_PKG_VERSION"));
    if app <= (0, 3, 0) {
        return;
    }
    for b in builtins() {
        let s = builtin(*b).skin;
        if uses_circuit_values(&s.variants) {
            let min = semver_tuple(&s.manifest.min_app_version);
            assert!(
                min > (0, 3, 0),
                "{b:?}: raise min_app_version to {} (the first release with the circuit variants)",
                env!("CARGO_PKG_VERSION")
            );
        }
    }
}
