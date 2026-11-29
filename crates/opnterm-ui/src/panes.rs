// SPDX-License-Identifier: GPL-3.0-or-later
//! The split-pane area. Each pane shows a placeholder (its active tab's title)
//! until the terminal element arrives in Task 21.

use gpui::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    RenderOnce, SharedString, Styled, Window, div, prelude::*, px, relative,
};
use opnterm_state::{Layout, SplitDir, Workbench};

use crate::theme::{Theme, metrics as m};

/// Renders a [`Workbench`] layout: splits with 1 px dividers, and panes.
#[derive(IntoElement)]
pub struct PaneView {
    workbench: Entity<Workbench>,
}

impl PaneView {
    pub fn new(workbench: Entity<Workbench>) -> Self {
        PaneView { workbench }
    }
}

struct Ctx<'a> {
    wb: &'a Workbench,
    entity: &'a Entity<Workbench>,
    theme: &'a Theme,
    split: bool,
}

fn render_layout(l: &Layout, cx: &Ctx) -> AnyElement {
    match l {
        Layout::Split { dir, ratio, a, b } => {
            let first = div().flex().min_w_0().min_h_0().flex_shrink_0();
            let first = match dir {
                SplitDir::Horizontal => first.h_full().w(relative(*ratio)),
                SplitDir::Vertical => first.w_full().h(relative(*ratio)),
            };
            let divider = div().flex_shrink_0().bg(cx.theme.border);
            let divider = match dir {
                SplitDir::Horizontal => divider.h_full().w(px(m::DIVIDER)),
                SplitDir::Vertical => divider.w_full().h(px(m::DIVIDER)),
            };
            let container = div().flex().size_full().min_w_0().min_h_0();
            let container = match dir {
                SplitDir::Horizontal => container.flex_row(),
                SplitDir::Vertical => container.flex_col(),
            };
            container
                .child(first.child(render_layout(a, cx)))
                .child(divider)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(render_layout(b, cx)),
                )
                .into_any_element()
        }
        Layout::Pane { id, active, .. } => {
            let pane = *id;
            let focused = cx.wb.focused() == pane;
            let title: SharedString = active
                .and_then(|t| cx.wb.tab(t))
                .map(|t| t.title.clone())
                .unwrap_or_default()
                .into();
            let entity = cx.entity.clone();
            let theme = cx.theme;
            div()
                .id(("pane", pane.0))
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .bg(theme.bg)
                .font_family(theme.mono_font.clone())
                .text_size(theme.mono_size)
                .text_color(if focused {
                    theme.text
                } else {
                    theme.text_muted
                })
                .when(cx.split, |d| {
                    d.border_1().border_color(if focused {
                        theme.accent_soft
                    } else {
                        gpui::transparent_black()
                    })
                })
                .child(title)
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    entity.update(cx, |w, cx| {
                        if w.focused() != pane {
                            w.focus(pane);
                            cx.notify();
                        }
                    });
                })
                .into_any_element()
        }
    }
}

impl RenderOnce for PaneView {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let wb = self.workbench.read(cx);
        let ctx = Ctx {
            wb,
            entity: &self.workbench,
            theme,
            split: matches!(wb.layout(), Layout::Split { .. }),
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(theme.bg)
            .child(render_layout(wb.layout(), &ctx))
    }
}
