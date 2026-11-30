// SPDX-License-Identifier: GPL-3.0-or-later
//! The list behind the status bar's tunnels count: each tunnel (a host's
//! forwards running with no terminal tab), its state, its forwards, and
//! Stop or Start again.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Styled, Window, div, prelude::*, px,
};
use opnterm_core::ids::HostId;
use opnterm_state::TunnelEntry;

use crate::dialogs::Dismissed;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, backdrop, button, caption, modal_footer, modal_panel};

/// What the user asked for in the tunnels list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelsEvent {
    /// Stop the host's tunnel, or take a stopped one off the list.
    Stop(HostId),
    /// Try again now (a tunnel waiting to reconnect), or start a stopped
    /// one again (signing in afresh).
    Restart(HostId),
}

pub struct TunnelsDialog {
    entries: Vec<(HostId, TunnelEntry)>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for TunnelsDialog {}
impl EventEmitter<TunnelsEvent> for TunnelsDialog {}

impl Focusable for TunnelsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TunnelsDialog {
    pub fn new(entries: Vec<(HostId, TunnelEntry)>, cx: &mut Context<Self>) -> Self {
        TunnelsDialog {
            entries,
            focus: cx.focus_handle(),
        }
    }

    /// Follows the tunnels while the list is open.
    pub fn set_entries(&mut self, entries: Vec<(HostId, TunnelEntry)>, cx: &mut Context<Self>) {
        if self.entries != entries {
            self.entries = entries;
            cx.notify();
        }
    }
}

impl Render for TunnelsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut list = div().flex().flex_col().gap(px(10.0));
        if self.entries.is_empty() {
            list = list.child(caption("No tunnels are running.", &theme));
        }
        for (i, (host, e)) in self.entries.iter().enumerate() {
            let host = *host;
            let action = if e.active {
                button(("tunnel-stop", i), "Stop", ButtonKind::Secondary, &theme)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(TunnelsEvent::Stop(host))))
            } else {
                button(("tunnel-start", i), "Start", ButtonKind::Secondary, &theme)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(TunnelsEvent::Restart(host))))
            };
            let mut forwards = div().flex().flex_col().gap(px(4.0));
            for f in &e.forwards {
                forwards = forwards.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .font_family(theme.mono_font.clone())
                                .text_size(px(12.0))
                                .child(f.title.clone()),
                        )
                        .when(!f.detail.is_empty(), |d| {
                            d.child(caption(f.detail.clone(), &theme))
                        })
                        .children(f.problem.clone().map(|p| {
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.warning)
                                .child(format!("\u{26a0} {p}"))
                        })),
                );
            }
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_panel)
                    .border_1()
                    .border_color(if e.problem {
                        theme.warning
                    } else {
                        theme.border
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(e.host_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(if e.problem {
                                                theme.warning
                                            } else {
                                                theme.text_muted
                                            })
                                            .child(e.state.clone()),
                                    ),
                            )
                            .when(!e.active, |d| {
                                d.child(
                                    button(("tunnel-clear", i), "Clear", ButtonKind::Ghost, &theme)
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(TunnelsEvent::Stop(host))
                                        })),
                                )
                            })
                            .when(e.active && e.problem, |d| {
                                d.child(
                                    button(
                                        ("tunnel-retry", i),
                                        "Try now",
                                        ButtonKind::Ghost,
                                        &theme,
                                    )
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| cx.emit(TunnelsEvent::Restart(host)),
                                    )),
                                )
                            })
                            .child(action),
                    )
                    .child(forwards),
            );
        }
        backdrop().child(
            modal_panel(520.0, &theme)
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
                                .child("Tunnels"),
                        )
                        .child(
                            div()
                                .id("tunnels-list")
                                .max_h(px(400.0))
                                .overflow_y_scroll()
                                .child(list),
                        )
                        .child(caption(
                            "A tunnel runs a host\u{2019}s port forwards without a terminal tab \
                             and reconnects by itself when the connection drops. Start one from \
                             the host\u{2019}s menu in the sidebar.",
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
