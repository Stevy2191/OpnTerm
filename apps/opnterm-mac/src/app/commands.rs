// SPDX-License-Identifier: GPL-3.0-or-later
//! When the Commands panel shows (#123): where the user left it, but closed
//! in a split until it is opened there by hand. Lying over the terminals,
//! it closes on a click beside it and on Escape.

use std::time::{Duration, Instant};

use opnterm_ui::CommandsShown;

use super::*;

/// A click on the button that toggles the panel is a click beside it too:
/// the press closes it and the button, this soon after, leaves it closed.
const SAME_CLICK: Duration = Duration::from_millis(600);

#[derive(Default)]
pub(super) struct Commands {
    /// Opened by hand in the split now on the screen.
    in_split: bool,
    closed_by_press: Option<Instant>,
}

impl Shell {
    fn in_split(&self, cx: &App) -> bool {
        let wb = self.workbench.read(cx);
        wb.pane_count() > 1 && !wb.page_is_full()
    }

    fn commands_open(&self, cx: &App) -> bool {
        if self.in_split(cx) {
            self.commands.in_split
        } else {
            AppSettings::get(cx).snippets_open
        }
    }

    /// Whether the panel shows, told to the buttons that toggle it too.
    pub(super) fn commands_shown(&self, cx: &mut Context<Self>) -> bool {
        let open = self.commands_open(cx);
        if CommandsShown::get(cx) != open {
            cx.set_global(CommandsShown(open));
        }
        open
    }

    fn set_commands(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.in_split(cx) {
            self.commands.in_split = open;
        } else {
            AppSettings::update(cx, |s| s.snippets_open = open);
        }
        // What had the keyboard may be gone.
        self.refocus |= !open;
        cx.notify();
    }

    pub(super) fn show_commands(&mut self, cx: &mut Context<Self>) {
        self.set_commands(true, cx);
    }

    pub(super) fn toggle_commands(&mut self, cx: &mut Context<Self>) {
        let pressed = self.commands.closed_by_press.take();
        if pressed.is_some_and(|t| t.elapsed() < SAME_CLICK) {
            return;
        }
        let open = self.commands_open(cx);
        self.set_commands(!open, cx);
    }

    /// The panes changed: the next split starts without the panel.
    pub(super) fn commands_split(&mut self, cx: &App) {
        if self.workbench.read(cx).pane_count() < 2 {
            self.commands.in_split = false;
        }
    }

    /// A press in the tabs, panes or status bar.
    pub(super) fn commands_click_outside(&mut self, cx: &mut Context<Self>) {
        self.commands.closed_by_press = None;
        if AppSettings::get(cx).commands_over && self.commands_open(cx) {
            self.set_commands(false, cx);
            self.commands.closed_by_press = Some(Instant::now());
        }
    }

    /// Escape: the panel's menu or search first, then the panel when it
    /// lies over the terminals. Beside them it takes the key only while its
    /// search has the keyboard, and gives that back. `true`: it was for the
    /// panel.
    pub(super) fn commands_escape(
        &mut self,
        e: &gpui::KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &e.keystroke;
        let over = AppSettings::get(cx).commands_over;
        if k.key != "escape"
            || k.modifiers.modified()
            || self.modals.read(cx).is_open()
            || !self.commands_open(cx)
            || !(over || self.snippets.read(cx).has_keyboard(window, cx))
        {
            return false;
        }
        if !self.snippets.update(cx, |p, cx| p.escape(cx)) {
            if over {
                self.set_commands(false, cx);
            }
            self.refocus = true;
        }
        cx.stop_propagation();
        cx.notify();
        true
    }
}
