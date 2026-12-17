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
    let c = builtin(Builtin::Cursed).skin;
    assert_eq!(c.variants.tab, TabShape::Arched);
    assert_eq!(c.variants.frame, FrameStyle::Drips);
    assert_eq!(c.variants.card, CardStyle::Slab);
    assert_eq!(c.tokens.display_font.as_deref(), Some("Grenze Gotisch"));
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
}

#[test]
fn extra_color_lookup_with_fallback() {
    let s = builtin(Builtin::Copper).skin;
    let fallback = Rgba::rgb(1, 2, 3);
    assert_eq!(
        s.color_or("brass", fallback),
        Rgba::parse("#c9a24a").unwrap()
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
        (Builtin::Cursed, StatusBarStyle::Heartbeat),
    ];
    for (b, style) in want {
        assert_eq!(builtin(b).skin.variants.status_bar, style, "{b:?}");
    }
    // No two skins share a traffic display (themes use the defaults').
    let mut seen: Vec<StatusBarStyle> = skins()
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
    // An unknown value loads plain (lenient).
    let bad = format!(
        "{}\n[variants]\nstatus_bar = \"lava\"\n",
        doc("0.1.0", GOOD)
    );
    let v = parse_skin(&bad, None).unwrap().skin.variants;
    assert_eq!(v.status_bar, StatusBarStyle::Plain);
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
        TabShape::Connector => "connector",
    }
}
fn button_key(v: ButtonStyle) -> &'static str {
    match v {
        ButtonStyle::Flat => "flat",
        ButtonStyle::Seal => "seal",
        ButtonStyle::Connector => "connector",
    }
}
fn section_header_key(v: SectionHeaderStyle) -> &'static str {
    match v {
        SectionHeaderStyle::Label => "label",
        SectionHeaderStyle::Blackletter => "blackletter",
    }
}
fn frame_key(v: FrameStyle) -> &'static str {
    match v {
        FrameStyle::None => "none",
        FrameStyle::Drips => "drips",
        FrameStyle::Circuit => "circuit",
    }
}
fn title_key(v: TitleStyle) -> &'static str {
    match v {
        TitleStyle::Plain => "plain",
        TitleStyle::Blackletter => "blackletter",
        TitleStyle::Silkscreen => "silkscreen",
    }
}
fn status_dot_key(v: DotStyle) -> &'static str {
    match v {
        DotStyle::Dot => "dot",
        DotStyle::Candle => "candle",
        DotStyle::Pad => "pad",
    }
}
fn terminal_frame_key(v: TerminalFrame) -> &'static str {
    match v {
        TerminalFrame::None => "none",
        TerminalFrame::Mirror => "mirror",
        TerminalFrame::Component => "component",
    }
}
fn card_key(v: CardStyle) -> &'static str {
    match v {
        CardStyle::Card => "card",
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
        ("tab", vec!["rect", "arched", "connector"], |v| {
            tab_key(v.tab)
        }),
        ("button", vec!["flat", "seal", "connector"], |v| {
            button_key(v.button)
        }),
        ("section_header", vec!["label", "blackletter"], |v| {
            section_header_key(v.section_header)
        }),
        ("frame", vec!["none", "drips", "circuit"], |v| {
            frame_key(v.frame)
        }),
        ("title", vec!["plain", "blackletter", "silkscreen"], |v| {
            title_key(v.title)
        }),
        ("status_dot", vec!["dot", "candle", "pad"], |v| {
            status_dot_key(v.status_dot)
        }),
        ("terminal_frame", vec!["none", "mirror", "component"], |v| {
            terminal_frame_key(v.terminal_frame)
        }),
        ("card", vec!["card", "slab"], |v| card_key(v.card)),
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
    // Unknown values load plain (lenient), they are not errors.
    for slot in [
        "tab",
        "frame",
        "title",
        "status_dot",
        "terminal_frame",
        "button",
    ] {
        let text = format!("{}\n[variants]\n{slot} = \"lava\"\n", doc("0.1.0", GOOD));
        let v = parse_skin(&text, None).unwrap().skin.variants;
        assert_eq!(v, Variants::default(), "{slot}");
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

#[test]
fn themes_are_listed_after_the_skins_with_credits() {
    assert_eq!(builtins().len(), skins().len() + themes().len());
    assert!(themes().iter().all(|t| t.is_theme()));
    assert!(skins().iter().all(|t| !t.is_theme()));
    let keys: Vec<&str> = themes().iter().map(|t| t.key()).collect();
    assert_eq!(
        keys,
        [
            "dracula",
            "catppuccin-mocha",
            "catppuccin-latte",
            "nord",
            "solarized-dark",
            "solarized-light",
            "tokyo-night",
            "one-dark",
            "gruvbox-dark",
            "gruvbox-light"
        ]
    );
    for t in themes() {
        assert_eq!(Builtin::from_key(t.key()), Some(*t));
        let s = builtin(*t).skin;
        // A theme sets the terminal's own colours.
        for k in ["term.bg", "term.fg", "term.cursor", "term.selection"] {
            assert!(s.tokens.colors.contains_key(k), "{t:?} {k}");
        }
    }
    let credits = theme_credits();
    assert_eq!(credits.len(), themes().len());
    assert!(
        credits
            .iter()
            .all(|(_, who, licence)| !who.is_empty() && !licence.is_empty())
    );
    assert!(credits.iter().any(|(n, _, l)| n == "Dracula" && l == "MIT"));
}

#[test]
fn light_and_dark_themes_are_told_apart() {
    for (key, dark) in [
        ("dracula", true),
        ("catppuccin-latte", false),
        ("solarized-dark", true),
        ("solarized-light", false),
        ("gruvbox-light", false),
        ("default-light", false),
        ("default-dark", true),
    ] {
        let s = builtin(Builtin::from_key(key).unwrap()).skin;
        assert_eq!(s.is_dark(), dark, "{key}");
    }
}

#[test]
fn a_skin_without_terminal_colours_takes_them_from_the_interface() {
    let s = builtin(Builtin::DefaultDark).skin;
    let t = s.term_colors();
    assert_eq!(t.bg, s.tokens.colors["bg"]);
    assert_eq!(t.fg, s.tokens.colors["text"]);
    assert_eq!(t.cursor, s.tokens.colors["text"]);
    assert_eq!(t.selection.a, 0x55);
    let nord = builtin(Builtin::Nord).skin;
    assert_eq!(nord.term_colors().bg, Rgba::parse("#2e3440").unwrap());
}

#[test]
fn the_terminal_can_take_another_themes_colours() {
    let ui = builtin(Builtin::Cursed).skin;
    let term = builtin(Builtin::Dracula).skin;
    let s = ui.with_terminal_of(&term);
    assert_eq!(s.ansi, term.ansi);
    assert_eq!(s.term_colors(), term.term_colors());
    assert_eq!(s.highlight_color(Slot::Ip), term.highlight_color(Slot::Ip));
    // The interface stays the skin's.
    assert_eq!(s.tokens.colors["bg"], ui.tokens.colors["bg"]);
    assert_eq!(s.variants, ui.variants);
    // And a skin's own terminal colours carry over too.
    let back = term.with_terminal_of(&ui);
    assert_eq!(back.term_colors(), ui.term_colors());
}

#[test]
fn an_accent_colour_recolours_buttons_with_readable_text() {
    let s = builtin(Builtin::Nord).skin;
    let swatches = accent_swatches();
    let (_, yellow) = swatches[2];
    let (_, indigo) = swatches[8];
    let y = s.with_accent(yellow);
    assert_eq!(y.tokens.colors["accent"], yellow);
    assert_eq!(y.tokens.colors["accent.soft"].a, 0x22);
    assert!(contrast_ratio(y.tokens.colors["accent.text"], yellow) >= 4.5);
    // Every swatch gets readable button text.
    for (name, c) in &swatches {
        let t = s.with_accent(*c).tokens.colors["accent.text"];
        assert!(contrast_ratio(t, *c) >= 4.5, "{name}");
    }
    let dark_blue = s.with_accent(Rgba::rgb(0x1d, 0x3f, 0x8f));
    assert_eq!(
        dark_blue.tokens.colors["accent.text"],
        Rgba::rgb(0xff, 0xff, 0xff)
    );
    // The selection of a skin without terminal colours follows it.
    let d = builtin(Builtin::DefaultDark).skin.with_accent(indigo);
    assert_eq!(d.term_colors().selection, Rgba { a: 0x55, ..indigo });
    assert_eq!(y.term_colors().selection, s.term_colors().selection);
    assert_eq!(swatches.len(), 12);
    assert_eq!(indigo.hex(), "#6c6fd8");
}

#[test]
fn every_builtin_title_is_its_manifest_name() {
    for b in builtins() {
        assert_eq!(b.title(), builtin(*b).skin.manifest.name, "{b:?}");
    }
}

// ---- Skins 0.6.0: Steampunk removed, lenient variants, meter, Cursed contrast ----

const REMOVED_VARIANTS: &str = r#"
[variants]
tab = "tag"
status_bar = "instruments"
button = "pill"
section_header = "plaque"
frame = "brass"
title = "nameplate"
status_dot = "bulb"
terminal_frame = "porthole"
card = "index_card"
unlock = "pressure_release"
"#;

#[test]
fn steampunk_is_gone_and_fifteen_skins_remain() {
    assert_eq!(Builtin::from_key("steampunk"), None);
    assert_eq!(builtins().len(), 15);
    assert!(builtins().iter().all(|b| b.key() != "steampunk"));
}

#[test]
fn a_custom_skin_naming_removed_variants_loads_plain() {
    let text = format!("{}{REMOVED_VARIANTS}", doc("0.1.0", GOOD));
    let v = parse_skin(&text, None).unwrap().skin.variants;
    assert_eq!(v, Variants::default());
    assert_eq!(v.tab, TabShape::Rect);
    assert_eq!(v.status_bar, StatusBarStyle::Plain);
    assert_eq!(v.button, ButtonStyle::Flat);
    assert_eq!(v.section_header, SectionHeaderStyle::Label);
    assert_eq!(v.frame, FrameStyle::None);
    assert_eq!(v.title, TitleStyle::Plain);
    assert_eq!(v.status_dot, DotStyle::Dot);
    assert_eq!(v.terminal_frame, TerminalFrame::None);
    assert_eq!(v.card, CardStyle::Card);
    assert_eq!(v.unlock, None);
}

#[test]
fn non_string_variant_values_load_plain() {
    let text = format!(
        "{}[variants]\ntab = 3\nunlock = 7\ncard = 1.5\n",
        doc("0.1.0", GOOD)
    );
    let v = parse_skin(&text, None).unwrap().skin.variants;
    assert_eq!(v, Variants::default());
    assert_eq!(v.unlock, None);
}

#[test]
fn known_variants_still_load_beside_unknown_ones() {
    let text = format!(
        "{}[variants]\ntab = \"connector\"\nbutton = \"pill\"\nframe = \"circuit\"\nunlock = \"real_blood\"\n",
        doc("0.1.0", GOOD)
    );
    let v = parse_skin(&text, None).unwrap().skin.variants;
    assert_eq!(v.tab, TabShape::Connector);
    assert_eq!(v.button, ButtonStyle::Flat);
    assert_eq!(v.frame, FrameStyle::Circuit);
    assert_eq!(v.unlock, Some(UnlockStyle::RealBlood));
}

#[test]
fn meter_falls_back_to_accent() {
    for b in builtins() {
        let s = builtin(*b).skin;
        let want = if *b == Builtin::Cursed {
            Rgba::parse("#d9c7b0").unwrap()
        } else {
            s.tokens.colors["accent"]
        };
        assert_eq!(s.tokens.meter(), want, "{b:?}");
        if *b != Builtin::Cursed {
            assert!(!s.tokens.colors.contains_key("meter"), "{b:?}");
        }
    }
    // A custom skin that sets it gets it.
    let colors = GOOD.split("[colors]").nth(1).unwrap();
    let colors = format!("\"meter\" = \"#112233\"\n{colors}");
    let s = parse_skin(&doc("0.1.0", &colors), None).unwrap().skin;
    assert_eq!(s.tokens.meter(), Rgba::rgb(0x11, 0x22, 0x33));
    // An accent override moves the fallback, not an explicit meter.
    let plain = builtin(Builtin::Nord).skin;
    let accent = Rgba::rgb(1, 2, 3);
    assert_eq!(plain.with_accent(accent).tokens.meter(), accent);
}

#[test]
fn cursed_text_is_readable_and_cards_lift_off_the_background() {
    let s = builtin(Builtin::Cursed).skin;
    let c = &s.tokens.colors;
    assert_eq!(c["bg.panel"], Rgba::parse("#1d0e11").unwrap());
    assert_eq!(c["border"], Rgba::parse("#5a2026").unwrap());
    assert_eq!(c["text.muted"], Rgba::parse("#b8a29b").unwrap());
    for fg in ["text", "text.muted"] {
        for bg in ["bg", "bg.panel"] {
            let ratio = contrast_ratio(c[fg], c[bg]);
            assert!(ratio >= 4.5, "{fg} on {bg}: {ratio}");
        }
    }
    // The border shows on the panel (ring tracks come from it).
    assert!(contrast_ratio(c["border"], c["bg.panel"]) >= 1.4);
    // The bone meter reads on the panel.
    assert!(contrast_ratio(s.tokens.meter(), c["bg.panel"]) >= 4.5);
}
