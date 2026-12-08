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

/// The app's version beside the OpnTerm name, muted; with a newer release
/// out, `v0.4.9 \u{2192} v0.5.0` as a button to Settings (Updates are under
/// General, where Settings opens), like the web page's badge.
fn version_badge(theme: &Theme, cx: &App) -> gpui::AnyElement {
    let newer = cx
        .try_global::<crate::UpdateOffer>()
        .and_then(|o| o.0.as_ref())
        .map(|p| p.info.version.clone());
    let text = opnterm_state::version_badge_text(env!("CARGO_PKG_VERSION"), newer.as_deref());
    let badge = div()
        .id("version-badge")
        .flex_shrink_0()
        .whitespace_nowrap()
        .text_size(px(11.0))
        .child(text);
    if newer.is_none() {
        return badge
            .text_color(theme.text_muted)
            .tooltip(crate::widgets::tooltip("OpnTerm version"))
            .into_any_element();
    }
    let (accent, accent_text) = (theme.accent, theme.accent_text);
    badge
        .px(px(8.0))
        .py(px(1.0))
        .rounded_full()
        .border_1()
        .border_color(accent)
        .text_color(accent)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.bg(accent).text_color(accent_text))
        .tooltip(crate::widgets::tooltip(
            "A newer OpnTerm is out: open Settings to update",
        ))
        .on_click(|_, window, cx| {
            cx.stop_propagation();
            window.dispatch_action(Box::new(crate::OpenSettings), cx)
        })
        .into_any_element()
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
        let collapsed = self.sidebar.is_none();
        let plain = theme.variants.title == opnterm_skin::TitleStyle::Plain;
        // macOS draws the native traffic lights here (positioned by the window
        // options); other platforms keep their own window decorations.
        let lights = if cfg!(target_os = "macos") {
            div().w(px(m::TRAFFIC_LIGHTS_WIDTH)).flex_shrink_0()
        } else if !plain {
            div()
        } else {
            div()
                .text_color(theme.text_muted)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("OpnTerm")
        };
        // Beside the name: after "OpnTerm" in the plain style (alone after
        // the traffic lights on macOS, where the plain style has no name),
        // after the skin's title otherwise. Hidden with the sidebar.
        let plain_badge = (plain && !collapsed).then(|| version_badge(theme, cx));
        let title = crate::chrome::title(theme).map(|t| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .child(t)
                .child(version_badge(theme, cx))
        });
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
                    .children(plain_badge)
                    .children(title.filter(|_| !collapsed))
                    .when(collapsed || plain, |d| d.child(div().flex_1()))
                    .child(toggle),
            )
            .child(TabStrip::new(self.workbench))
    }
}
