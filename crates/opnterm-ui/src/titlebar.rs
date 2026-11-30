// SPDX-License-Identifier: GPL-3.0-or-later
//! The 44 px title bar: traffic-light inset above the sidebar, then the tab
//! strip.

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
}

impl TitleBar {
    pub fn new(workbench: Entity<Workbench>) -> Self {
        TitleBar { workbench }
    }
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
                    .w(px(m::SIDEBAR_WIDTH))
                    .px(px(m::TRAFFIC_LIGHT_INSET_X))
                    .border_r_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(lights)
                    .children(title.map(|t| div().flex_1().flex().justify_center().child(t))),
            )
            .child(TabStrip::new(self.workbench))
    }
}
