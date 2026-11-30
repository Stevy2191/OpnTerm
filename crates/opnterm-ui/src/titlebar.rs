// SPDX-License-Identifier: GPL-3.0-or-later
//! The 44 px title bar: traffic-light inset above the sidebar, then the tab
//! strip.

use gpui::prelude::FluentBuilder;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div, px,
};
use opnterm_state::Workbench;

use crate::tabs::TabStrip;
use crate::theme::{Theme, metrics as m};

#[derive(IntoElement)]
pub struct TitleBar {
    workbench: Entity<Workbench>,
    /// The sidebar's width, `None` while it is hidden.
    sidebar: Option<f32>,
}

impl TitleBar {
    pub fn new(workbench: Entity<Workbench>, sidebar: Option<f32>) -> Self {
        TitleBar { workbench, sidebar }
    }
}

/// A small sidebar icon: a box with its left part filled.
fn sidebar_glyph(color: gpui::Hsla) -> gpui::Div {
    div()
        .w(px(15.0))
        .h(px(12.0))
        .rounded(px(2.0))
        .border_1()
        .border_color(color)
        .flex()
        .child(div().w(px(5.0)).h_full().bg(color))
}

impl RenderOnce for TitleBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        // macOS draws the native traffic lights here (positioned by the window
        // options); other platforms keep their own window decorations.
        let lights = if cfg!(target_os = "macos") {
            div().w(px(m::TRAFFIC_LIGHTS_WIDTH)).flex_shrink_0()
        } else if theme.variants.title != opnterm_skin::TitleStyle::Plain {
            div()
        } else {
            div()
                .text_color(theme.text_muted)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("OpnTerm")
        };
        let title = crate::chrome::title(theme);
        let toggle = div()
            .id("toggle-sidebar")
            .flex_shrink_0()
            .p(px(4.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(|s| s.bg(theme.bg_input))
            .tooltip(crate::widgets::tooltip(if cfg!(target_os = "macos") {
                "Show or hide the sidebar (\u{2318}B)"
            } else {
                "Show or hide the sidebar (Ctrl+Shift+B)"
            }))
            .child(sidebar_glyph(theme.text_muted))
            .on_click(|_, window, cx| {
                cx.stop_propagation();
                window.dispatch_action(Box::new(crate::ToggleSidebar), cx)
            });
        let collapsed = self.sidebar.is_none();
        let width = self.sidebar.unwrap_or(m::TRAFFIC_LIGHTS_WIDTH + 70.0);
        div()
            .id("titlebar")
            .flex()
            .flex_row()
            .flex_shrink_0()
            .w_full()
            .h(px(m::TITLEBAR_HEIGHT))
            .bg(theme.bg_titlebar)
            // The bottom line is drawn by each section: a border here, and a
            // line the active tab can cover in `TabStrip`.
            .window_control_area(WindowControlArea::Drag)
            .on_click(|e, window, _| {
                if e.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .h_full()
                    .w(px(width))
                    .px(px(m::TRAFFIC_LIGHT_INSET_X))
                    .gap(px(6.0))
                    .border_r_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(lights)
                    .children(
                        title
                            .filter(|_| !collapsed)
                            .map(|t| div().flex_1().min_w_0().flex().justify_center().child(t)),
                    )
                    .when(
                        collapsed || theme.variants.title == opnterm_skin::TitleStyle::Plain,
                        |d| d.child(div().flex_1()),
                    )
                    .child(toggle),
            )
            .child(TabStrip::new(self.workbench))
    }
}
