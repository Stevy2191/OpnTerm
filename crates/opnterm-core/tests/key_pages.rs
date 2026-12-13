// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone's paged extra-key rows.

use opnterm_core::key_pages::*;

fn labels(page: KeyPage, sudo: bool) -> Vec<String> {
    default_keys(page, sudo)
        .into_iter()
        .map(|k| k.label)
        .collect()
}

#[test]
fn pages_cycle_back_to_main() {
    assert_eq!(KeyPage::Tmux.next(), KeyPage::Main);
    assert_eq!(KeyPage::Main.next(), KeyPage::Nav);
    assert_eq!(KeyPage::Nav.next(), KeyPage::Symbols);
    assert_eq!(KeyPage::Symbols.next(), KeyPage::Ctrl);
    assert_eq!(KeyPage::Ctrl.next(), KeyPage::Tmux);
}

#[test]
fn fill_sudo_only_with_a_sudo_password() {
    assert_eq!(default_keys(KeyPage::Main, true)[0].label, "Fill sudo");
    assert_eq!(
        default_keys(KeyPage::Main, true)[0].action,
        KeyAction::FillSudo
    );
    assert_ne!(default_keys(KeyPage::Main, false)[0].label, "Fill sudo");
    assert_eq!(
        labels(KeyPage::Main, true)[1..],
        labels(KeyPage::Main, false)[..]
    );
}

#[test]
fn main_page_order() {
    assert_eq!(
        labels(KeyPage::Main, false).join(" "),
        "Esc Tab Ctrl Alt ← ↑ ↓ → | ~ / - $ Paste Find { }"
    );
}

#[test]
fn nav_page_order() {
    assert_eq!(
        labels(KeyPage::Nav, false).join(" "),
        "Home End PgUp PgDn Ins Del F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12"
    );
}

#[test]
fn symbols_page_order() {
    assert_eq!(
        labels(KeyPage::Symbols, false).join(" "),
        "( ) [ ] < > ; : ' \" ` = + * & ! ? # % @ \\ ^ _ ,"
    );
}

#[test]
fn symbols_type_themselves() {
    for k in default_keys(KeyPage::Symbols, false) {
        assert_eq!(k.action, KeyAction::Text(k.label.clone()));
    }
}

#[test]
fn ctrl_page_sends_control_codes() {
    let keys = default_keys(KeyPage::Ctrl, false);
    assert_eq!(
        keys.iter().map(|k| k.label.as_str()).collect::<Vec<_>>(),
        ["^C", "^D", "^Z", "^L", "^R", "^A", "^E", "^W", "^U", "^K"]
    );
    assert_eq!(keys[0].action, KeyAction::Text("\u{3}".into()));
    assert_eq!(keys[1].action, KeyAction::Text("\u{4}".into()));
    assert_eq!(keys[2].action, KeyAction::Text("\u{1a}".into()));
    assert_eq!(keys[9].action, KeyAction::Text("\u{b}".into()));
}

#[test]
fn tmux_page_order() {
    assert_eq!(
        labels(KeyPage::Tmux, false),
        [
            "Prefix",
            "New window",
            "Next window",
            "Prev window",
            "Split ⎯",
            "Split |",
            "Pane ←",
            "Pane ↑",
            "Pane ↓",
            "Pane →",
            "Zoom",
            "Kill pane",
            "Copy mode",
            "Paste buffer",
            "Detach",
        ]
    );
    let keys = default_keys(KeyPage::Tmux, false);
    assert_eq!(keys[0].action, KeyAction::Text("\u{2}".into()));
    assert_eq!(keys[1].action, KeyAction::TmuxPrefix("c".into()));
}

#[test]
fn modifiers_and_ui_actions() {
    let main = default_keys(KeyPage::Main, false);
    let by = |l: &str| main.iter().find(|k| k.label == l).unwrap().action.clone();
    assert_eq!(by("Ctrl"), KeyAction::Modifier("Ctrl".into()));
    assert_eq!(by("Alt"), KeyAction::Modifier("Alt".into()));
    assert_eq!(by("Paste"), KeyAction::Paste);
    assert_eq!(by("Find"), KeyAction::Find);
    assert_eq!(by("Esc"), KeyAction::Key("Esc".into()));
    assert_eq!(by("←"), KeyAction::Key("Left".into()));
}

#[test]
fn no_stored_rows_means_the_defaults() {
    for page in KeyPage::ALL {
        assert_eq!(keys_for(page, true, None), default_keys(page, true));
        assert_eq!(
            keys_for(page, false, Some("not json")),
            default_keys(page, false)
        );
    }
}

#[test]
fn stored_rows_pick_and_order_keys() {
    let json = r#"{"pages":{"main":["Tab","Esc","Bogus","/"]}}"#;
    let main = keys_for(KeyPage::Main, false, Some(json));
    assert_eq!(
        main.iter().map(|k| k.label.as_str()).collect::<Vec<_>>(),
        ["Tab", "Esc", "/"]
    );
    assert_eq!(main[0].action, KeyAction::Key("Tab".into()));
    // Pages not stored keep their defaults; Fill sudo still leads when offered.
    assert_eq!(
        keys_for(KeyPage::Nav, false, Some(json)),
        default_keys(KeyPage::Nav, false)
    );
    let with = keys_for(KeyPage::Main, true, Some(json));
    assert_eq!(with[0].label, "Fill sudo");
    assert_eq!(with.len(), 4);
}

#[test]
fn rows_round_trip_as_json() {
    let json = rows_to_json(&[(KeyPage::Ctrl, vec!["^C".into(), "^D".into()])]);
    assert_eq!(json, r#"{"pages":{"ctrl":["^C","^D"]}}"#);
    let keys = keys_for(KeyPage::Ctrl, false, Some(&json));
    assert_eq!(keys.len(), 2);
}
