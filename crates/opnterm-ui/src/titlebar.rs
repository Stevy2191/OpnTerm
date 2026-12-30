// SPDX-License-Identifier: GPL-3.0-or-later
//! The 40 px title bar (mockup `Main.dc.html`): the traffic lights, the
//! workspace picker on the left, the connect box in the centre (it opens
//! the palette, like \u{2318}K) and the version on the right. The tabs sit
//! in their own row below ([`tab_row`]).

use gpui::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    RenderOnce, StatefulInteractiveElement, Styled, Window, WindowControlArea, div, px,
};
pub use opnterm_core::main_layout::TAB_ROW;
use opnterm_core::main_layout::TITLE_BAR;
use opnterm_state::Workbench;

use crate::tabs::TabStrip;
use crate::theme::{Theme, metrics as m};

#[derive(IntoElement)]
pub struct TitleBar {
    /// The workspace picker (drawn by the host list, which keeps its
    /// state).
    picker: AnyElement,
}

impl TitleBar {
    pub fn new(picker: AnyElement) -> Self {
        TitleBar { picker }
    }
}

/// The 36 px row under the title bar that holds the tab strip.
pub fn tab_row(workbench: Entity<Workbench>, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .w_full()
        .h(px(TAB_ROW))
        .bg(theme.bg_sidebar)
        .child(TabStrip::new(workbench))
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
        .text_size(px(12.0))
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

/// The connect box: "Connect to a host or user@host  \u{2318}K". A click
/// opens the palette, which connects to a typed address or finds a host.
fn connect_box(theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let key = if cfg!(target_os = "macos") {
        "\u{2318}K"
    } else {
        "Ctrl+Shift+K"
    };
    div()
        .id("connect-box")
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .w(px(420.0))
        .min_w(px(160.0))
        .flex_shrink(1.0)
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(theme.bg_sidebar)
        .border_1()
        .border_color(theme.border)
        .text_color(theme.text_muted)
        .cursor_text()
        .hover(|s| s.border_color(theme.accent))
        .child(crate::icons::icon(
            crate::icons::SEARCH,
            14.0,
            theme.text_muted,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child("Connect to a host or user@host"),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(theme.border)
                .child(key),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, window, cx| {
            cx.stop_propagation();
            window.dispatch_action(Box::new(crate::FocusHostSearch), cx)
        })
}

impl RenderOnce for TitleBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let plain = theme.variants.title == opnterm_skin::TitleStyle::Plain;
        // macOS draws the native traffic lights here (positioned by the
        // window options); other platforms keep their own decorations and
        // show the name in the plain style.
        let lights = if cfg!(target_os = "macos") {
            Some(div().w(px(m::TRAFFIC_LIGHTS_WIDTH)).flex_shrink_0())
        } else if plain {
            Some(
                div()
                    .flex_shrink_0()
                    .text_color(theme.text_muted)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("OpnTerm"),
            )
        } else {
            None
        };
        // On the right: the skin's title (Blackletter), then the
        // version.
        let right = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .min_w(px(120.0))
            .children(crate::chrome::title(theme))
            .child(version_badge(theme, cx));
        div()
            .id("titlebar")
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(14.0))
            .w_full()
            .h(px(TITLE_BAR))
            .px(px(m::TRAFFIC_LIGHT_INSET_X))
            .bg(theme.bg_titlebar)
            .border_b_1()
            .border_color(theme.border)
            .window_control_area(WindowControlArea::Drag)
            .on_click(|e, window, _| {
                if e.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
            .children(lights)
            .child(self.picker)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .justify_center()
                    .child(connect_box(theme)),
            )
            .child(right)
    }
}
