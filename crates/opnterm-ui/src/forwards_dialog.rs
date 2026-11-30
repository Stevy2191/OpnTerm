// SPDX-License-Identifier: GPL-3.0-or-later
//! The list behind the status bar's forwards count: each port forward of
//! the active tab, its state, its open connections, and why one failed.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, Styled, Window, div, prelude::*, px,
};
use opnterm_state::ForwardRow;

use crate::dialogs::Dismissed;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, backdrop, button, caption, modal_footer, modal_panel};

pub struct ForwardsDialog {
    title: SharedString,
    /// Shown above the list (e.g. "Running in another tab").
    note: Option<SharedString>,
    rows: Vec<ForwardRow>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for ForwardsDialog {}

impl Focusable for ForwardsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ForwardsDialog {
    pub fn new(
        title: impl Into<SharedString>,
        note: Option<String>,
        rows: Vec<ForwardRow>,
        cx: &mut Context<Self>,
    ) -> Self {
        ForwardsDialog {
            title: title.into(),
            note: note.map(Into::into),
            rows,
            focus: cx.focus_handle(),
        }
    }

    /// Follows the forwards while the list is open.
    pub fn set_rows(&mut self, rows: Vec<ForwardRow>, cx: &mut Context<Self>) {
        if self.rows != rows {
            self.rows = rows;
            cx.notify();
        }
    }
}

impl Render for ForwardsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut list = div().flex().flex_col().gap(px(8.0));
        if self.rows.is_empty() {
            list = list.child(caption("This tab runs no port forwards.", &theme));
        }
        for row in &self.rows {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_panel)
                    .border_1()
                    .border_color(if row.failed {
                        theme.warning
                    } else {
                        theme.border
                    })
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.0))
                            .child(row.title.clone()),
                    )
                    .child(caption(row.detail.clone(), &theme))
                    .children(row.problem.clone().map(|p| {
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.warning)
                            .child(format!("\u{26a0} {p}"))
                    })),
            );
        }
        backdrop().child(
            modal_panel(480.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if matches!(e.keystroke.key.as_str(), "escape" | "enter") {
                        cx.emit(Dismissed);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(self.title.clone()),
                        )
                        .children(self.note.clone().map(|n| caption(n, &theme)))
                        .child(
                            div()
                                .id("forwards-list")
                                .max_h(px(360.0))
                                .overflow_y_scroll()
                                .child(list),
                        )
                        .child(caption(
                            "Forwards run while this tab is connected and stop when it closes. \
                             Change them in the host\u{2019}s settings (Forwarding tab); \
                             changes apply on the next connect.",
                            &theme,
                        )),
                )
                .child(
                    modal_footer(&theme).child(div().flex_1()).child(
                        button("close", "Close", ButtonKind::Primary, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    ),
                ),
        )
    }
}
