// SPDX-License-Identifier: GPL-3.0-or-later
//! The web page's chrome sizes are the apps' (`opnterm_core::main_layout`).

use opnterm_web_core::core::main_layout as m;

fn declared(css: &str, var: &str) -> Option<String> {
    let at = css.find(&format!("{var}:"))?;
    let rest = &css[at + var.len() + 1..];
    Some(rest[..rest.find(';')?].trim().to_string())
}

#[test]
fn css_uses_the_shared_chrome_sizes() {
    let css = include_str!("../static/style.css");
    for (var, px) in [
        ("--titlebar-h", m::TITLE_BAR),
        ("--rail-w", m::RAIL),
        ("--drawer-w", m::DRAWER),
        ("--tabrow-h", m::TAB_ROW),
        ("--statusbar-h", m::STATUS_BAR),
        ("--pane-gap", m::PANE_GAP),
        ("--pane-radius", m::PANE_RADIUS),
        ("--pane-header-h", m::PANE_HEADER),
    ] {
        assert_eq!(
            declared(css, var).as_deref(),
            Some(format!("{px}px").as_str()),
            "{var} in static/style.css"
        );
    }
}
