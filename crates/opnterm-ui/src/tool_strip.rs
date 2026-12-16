// SPDX-License-Identifier: GPL-3.0-or-later
//! The tool strip under a host tab's header (mockups `ToolScheduledJobs`,
//! `ToolDocker`): the host's name and address on the left, its tools
//! (Terminal, Files, Services, Docker, tmux, Tunnels, Metrics) on the
//! right with the one shown underlined. Switching a tool happens in place:
//! `on_tool` is told which, and the Shell shows (or opens) it on the host's
//! tab.

use std::rc::Rc;

use gpui::{
    AnyElement, App, CursorStyle, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use opnterm_core::main_layout::ToolKind;
use opnterm_state::TabId;

use crate::theme::Theme;

/// What a host tab's strip shows: the host and the tools it has.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolStrip {
    pub name: String,
    /// "10.0.4.21" (empty when none).
    pub address: String,
    /// The strip's tools in order, each with whether it is running (a
    /// tunnel that is up).
    pub tools: Vec<(ToolKind, bool)>,
}

/// Called with the tab that was showing and the tool picked.
pub type OnTool = Rc<dyn Fn(TabId, ToolKind, &mut App)>;

/// The strip, for the host tab whose tab `shown` is showing `active`.
pub fn tool_strip(
    strip: &ToolStrip,
    status: gpui::Hsla,
    shown: TabId,
    active: Option<ToolKind>,
    on_tool: Option<OnTool>,
    theme: &Theme,
) -> AnyElement {
    let mut tools = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_end()
        .gap(px(2.0));
    for (i, (tool, running)) in strip.tools.iter().copied().enumerate() {
        let on = active == Some(tool);
        let handler = on_tool.clone();
        tools = tools.child(
            div()
                .id(("host-tool", i))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .h(px(30.0))
                .px(px(10.0))
                .border_b_2()
                .border_color(if on {
                    theme.accent
                } else {
                    gpui::transparent_black()
                })
                .text_color(if on { theme.text } else { theme.text_muted })
                .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.text_color(theme.text))
                .when(running, |d| {
                    d.child(div().size(px(6.0)).rounded_full().bg(theme.success))
                })
                .child(tool.label())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if let Some(h) = &handler {
                        h(shown, tool, cx);
                    }
                }),
        );
    }
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_end()
        .gap(px(14.0))
        .px(px(20.0))
        .pt(px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.bg)
        .font_family(theme.ui_font.clone())
        .text_size(theme.ui_size)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(8.0))
                .h(px(30.0))
                .child(crate::chrome::status_dot(status, 8.0, theme))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(SharedString::from(strip.name.clone())),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(strip.address.clone())),
                ),
        )
        .child(
            div()
                .id("host-tools")
                .flex()
                .flex_shrink_0()
                .max_w_full()
                .overflow_x_scroll()
                .child(tools),
        )
        .into_any_element()
}
