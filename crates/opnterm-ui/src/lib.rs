// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! GPUI views for OpnTerm. All state lives in `opnterm-state`; these views
//! only render it and dispatch actions.

pub mod panes;
pub mod tabs;
pub mod terminal_element;
pub mod terminal_view;
pub mod theme;
pub mod titlebar;

pub use panes::{PaneContent, PaneView};
pub use tabs::TabStrip;
pub use terminal_view::{TerminalEvent, TerminalView};
pub use theme::Theme;
pub use titlebar::TitleBar;

gpui::actions!(
    opnterm,
    [
        /// Open a local terminal tab in the focused pane.
        NewLocalTab,
        /// Close the active tab of the focused pane.
        CloseTab,
        /// Split the focused pane; the new pane goes to the right.
        SplitRight,
        /// Split the focused pane; the new pane goes below.
        SplitDown,
        /// Activate the previous tab of the focused pane.
        PreviousTab,
        /// Activate the next tab of the focused pane.
        NextTab,
        /// Open Settings.
        OpenSettings,
        /// Focus the sidebar's host search field.
        FocusHostSearch,
        /// Quit OpnTerm.
        Quit,
        /// TEMP(task-23): switch between Default Dark and Default Light.
        ToggleLightSkin,
        /// Copy the terminal selection.
        Copy,
        /// Paste into the terminal (asks first when it spans several lines).
        Paste,
        /// Open the terminal's search bar.
        Find,
        /// Make the terminal font bigger.
        ZoomIn,
        /// Make the terminal font smaller.
        ZoomOut,
        /// Reset the terminal font size.
        ZoomReset,
    ]
);
