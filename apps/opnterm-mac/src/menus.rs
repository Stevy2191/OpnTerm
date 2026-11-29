// SPDX-License-Identifier: GPL-3.0-or-later
//! Application menus and key bindings. "secondary" is ⌘ on macOS and Ctrl
//! elsewhere.

use gpui::{KeyBinding, Menu, MenuItem};
use opnterm_ui::{
    CloseTab, FocusHostSearch, NewLocalTab, NextTab, OpenSettings, PreviousTab, Quit, SplitDown,
    SplitRight, ToggleLightSkin,
};

pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("secondary-t", NewLocalTab, None),
        KeyBinding::new("secondary-w", CloseTab, None),
        KeyBinding::new("secondary-d", SplitRight, None),
        KeyBinding::new("secondary-shift-d", SplitDown, None),
        // ⇧⌘[ arrives either as shift+"[" or as "{", depending on the layout.
        KeyBinding::new("secondary-{", PreviousTab, None),
        KeyBinding::new("secondary-shift-[", PreviousTab, None),
        KeyBinding::new("secondary-}", NextTab, None),
        KeyBinding::new("secondary-shift-]", NextTab, None),
        KeyBinding::new("secondary-,", OpenSettings, None),
        KeyBinding::new("secondary-k", FocusHostSearch, None),
        KeyBinding::new("secondary-q", Quit, None),
    ]
}

pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "OpnTerm".into(),
            items: vec![
                MenuItem::action("Settings\u{2026}", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit OpnTerm", Quit),
            ],
        },
        Menu {
            name: "Shell".into(),
            items: vec![
                MenuItem::action("New Tab", NewLocalTab),
                MenuItem::action("Close Tab", CloseTab),
                MenuItem::separator(),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Search Hosts", FocusHostSearch),
                MenuItem::separator(),
                // TEMP(task-23): debug skin switch, replaced by the Settings skin picker.
                MenuItem::action("Toggle Default Light skin", ToggleLightSkin),
            ],
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Show Previous Tab", PreviousTab),
                MenuItem::action("Show Next Tab", NextTab),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_parse() {
        // KeyBinding::new panics on a malformed keystroke.
        assert_eq!(key_bindings().len(), 11);
        assert_eq!(app_menus().len(), 4);
    }
}
