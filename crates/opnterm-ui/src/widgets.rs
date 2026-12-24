// SPDX-License-Identifier: GPL-3.0-or-later
//! Small building blocks shared by the editors and dialogs: buttons,
//! segmented controls, switches, checkboxes, dropdowns and modal frames.
//! Sizes follow `docs/mockups/HostEditor.dc.html`.

use gpui::{
    AnyElement, App, ClickEvent, CursorStyle, Div, ElementId, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, anchored, deferred, div, prelude::*, px,
};

use opnterm_skin::ButtonStyle;

use crate::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// A 32 px button.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    theme: &Theme,
) -> Stateful<Div> {
    let b = div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .h(px(32.0))
        .px(px(14.0))
        .rounded(px(7.0))
        .cursor(CursorStyle::PointingHand)
        .whitespace_nowrap()
        .child(label.into());
    match kind {
        ButtonKind::Primary => match theme.variants.button {
            ButtonStyle::Flat => b.bg(theme.accent),
            // A gold-plated connector finger.
            ButtonStyle::Connector => {
                let (gold, gold_dark, _) = crate::chrome::gold(theme);
                b.rounded(px(3.0))
                    .border_1()
                    .border_color(gold)
                    .bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(gold, 0.0),
                        gpui::linear_color_stop(gold_dark, 1.0),
                    ))
            }
            // Red wax.
            ButtonStyle::Seal => {
                let (bright, dark) = crate::chrome::blood(theme);
                b.rounded_full().bg(gpui::linear_gradient(
                    160.0,
                    gpui::linear_color_stop(bright, 0.0),
                    gpui::linear_color_stop(dark, 1.0),
                ))
            }
        }
        .text_color(theme.accent_text)
        .font_weight(gpui::FontWeight::SEMIBOLD),
        ButtonKind::Secondary => b
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .hover(|s| s.bg(theme.bg_input)),
        ButtonKind::Ghost => b
            .px(px(4.0))
            .text_color(theme.text_muted)
            .hover(|s| s.text_color(theme.text)),
        ButtonKind::Danger => b
            .bg(theme.danger)
            .text_color(theme.accent_text)
            .font_weight(gpui::FontWeight::SEMIBOLD),
    }
}

/// Greys out an element and removes its pointer cursor. Callers must not
/// attach click handlers to disabled elements.
pub fn disabled<E: Styled>(e: E) -> E {
    e.opacity(0.45).cursor(CursorStyle::OperationNotAllowed)
}

/// Field caption (12 px, muted).
pub fn caption(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .text_size(px(12.0))
        .text_color(theme.text_muted)
        .child(text.into())
}

/// A captioned field.
pub fn field(label: impl Into<SharedString>, input: impl IntoElement, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .min_w_0()
        .child(caption(label, theme))
        .child(input)
}

/// Inline error text.
pub fn error_text(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .text_size(px(12.0))
        .text_color(theme.danger)
        .child(text.into())
}

/// The track of a segmented control.
pub fn segments(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .p(px(3.0))
        .gap(px(2.0))
        .rounded(px(8.0))
        .bg(theme.bg_input)
        .border_1()
        .border_color(theme.border)
}

/// One segment. Disabled segments get a tooltip-like `note` on hover via
/// their title, and no click handler.
pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    enabled: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let s = div()
        .id(id)
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .whitespace_nowrap()
        .child(label.into());
    let s = if selected {
        s.bg(theme.accent_soft)
            .border_1()
            .border_color(theme.accent)
            .text_color(theme.text)
            .font_weight(gpui::FontWeight::SEMIBOLD)
    } else {
        s.text_color(theme.text_muted)
    };
    if enabled {
        s.cursor(CursorStyle::PointingHand)
            .hover(|st| st.text_color(theme.text))
    } else {
        disabled(s)
    }
}

/// A 38×22 switch.
pub fn switch(id: impl Into<ElementId>, on: bool, enabled: bool, theme: &Theme) -> Stateful<Div> {
    let track = div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .w(px(38.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded(px(11.0))
        .bg(if on { theme.accent } else { theme.border })
        .when(on, |d| d.justify_end())
        .child(div().size(px(18.0)).rounded_full().bg(gpui::white()));
    if enabled {
        track.cursor(CursorStyle::PointingHand)
    } else {
        disabled(track)
    }
}

/// A checkbox with a label; the whole row is the click target.
pub fn checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    enabled: bool,
    label: impl IntoElement,
    theme: &Theme,
) -> Stateful<Div> {
    let row = div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(15.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(if checked { theme.accent } else { theme.border })
                .bg(if checked {
                    theme.accent
                } else {
                    theme.bg_input
                })
                .text_size(px(11.0))
                .text_color(theme.accent_text)
                .when(checked, |d| d.child("\u{2713}")),
        )
        .child(label);
    if enabled {
        row.cursor(CursorStyle::PointingHand)
    } else {
        disabled(row)
    }
}

/// A small pill ("legacy", "dragging").
pub fn pill(text: impl Into<SharedString>, color: Hsla, theme: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .px(px(5.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(color.opacity(0.5))
        .text_size(px(10.5))
        .text_color(color)
        .bg(theme.bg_input)
        .child(text.into())
}

/// The dimmed backdrop that holds a modal; it swallows clicks.
pub fn backdrop() -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::black().opacity(0.5))
        .occlude()
}

/// The most a modal panel may be tall in `window`: the window's height less
/// a margin, so the header and the footer buttons always stay on screen
/// (the panel's body scrolls). `max_h_full()` alone does not cap a panel
/// inside the centring backdrop, so dialogs set this from the real size.
pub fn modal_room(window: &gpui::Window) -> gpui::Pixels {
    (window.viewport_size().height - px(48.0)).max(px(220.0))
}

/// A modal panel (mockups: 640 px wide, radius 14).
pub fn modal_panel(width: f32, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .w(px(width))
        .max_h_full()
        .bg(theme.bg_sidebar)
        .border_1()
        .border_color(theme.border)
        .rounded(px(14.0))
        .shadow_lg()
        .text_color(theme.text)
        .font_family(theme.ui_font.clone())
        .text_size(theme.ui_size)
}

/// The footer row of a modal: left items, a spacer, right items.
pub fn modal_footer(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(22.0))
        .py(px(14.0))
        .border_t_1()
        .border_color(theme.border)
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// One entry of a [`dropdown`] list.
pub struct DropdownItem {
    pub label: SharedString,
    pub selected: bool,
    pub on_click: ClickHandler,
}

impl DropdownItem {
    pub fn new(
        label: impl Into<SharedString>,
        selected: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        DropdownItem {
            label: label.into(),
            selected,
            on_click: Box::new(on_click),
        }
    }
}

/// A select box: the current value and ▾. When `open`, the items show in a
/// list drawn above everything else. `on_toggle` opens/closes it;
/// `on_dismiss` runs on a click outside the open list.
#[allow(clippy::too_many_arguments)]
pub fn dropdown(
    id: impl Into<SharedString>,
    value: impl Into<SharedString>,
    open: bool,
    enabled: bool,
    items: Vec<DropdownItem>,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    theme: &Theme,
) -> AnyElement {
    let id: SharedString = id.into();
    let mut select = div()
        .id(ElementId::Name(id.clone()))
        .flex()
        .flex_row()
        .items_center()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(8.0))
        .rounded(px(7.0))
        .bg(theme.bg_input)
        .border_1()
        .border_color(if open { theme.accent } else { theme.border })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(value.into()),
        )
        .child(div().text_color(theme.text_muted).child("\u{25be}"));
    select = if enabled {
        select.cursor(CursorStyle::PointingHand).on_click(on_toggle)
    } else {
        disabled(select)
    };
    let mut wrap = div().relative().min_w_0().child(select);
    if open && enabled {
        let mut list = div()
            .id(ElementId::Name(format!("{id}-list").into()))
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(180.0))
            .max_h(px(260.0))
            .overflow_y_scroll()
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .on_mouse_down_out(move |_, window, cx| on_dismiss(window, cx));
        for (i, item) in items.into_iter().enumerate() {
            let on_click = item.on_click;
            list = list.child(
                div()
                    .id(ElementId::NamedInteger(
                        format!("{id}-item").into(),
                        i as u64,
                    ))
                    .flex()
                    .items_center()
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .whitespace_nowrap()
                    .cursor(CursorStyle::PointingHand)
                    .when(item.selected, |d| d.bg(theme.accent_soft))
                    .hover(|s| s.bg(theme.bg_input))
                    .child(item.label)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |e, w, cx| on_click(e, w, cx)),
            );
        }
        wrap = wrap.child(
            div()
                .absolute()
                .top(px(38.0))
                .left_0()
                .child(deferred(anchored().snap_to_window().child(list)).with_priority(1)),
        );
    }
    wrap.into_any_element()
}

/// A hover tooltip with one or more lines of text.
pub struct Tooltip {
    lines: Vec<SharedString>,
    /// When it was made and where the pointer was, for [`crate::tips`].
    built: std::time::Instant,
    pointer: (f32, f32),
}

impl Tooltip {
    fn view(lines: Vec<SharedString>, window: &Window, cx: &mut App) -> gpui::AnyView {
        crate::tips::made(cx);
        let at = window.mouse_position();
        let tip = Tooltip {
            lines,
            built: std::time::Instant::now(),
            pointer: (f32::from(at.x), f32::from(at.y)),
        };
        gpui::AppContext::new(cx, |_| tip).into()
    }
}

impl gpui::Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        // Not over what a click or a shortcut just opened (#141).
        if !crate::tips::may_show(crate::tips::last(cx), self.built, self.pointer) {
            return div();
        }
        let theme = Theme::get(cx);
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(px(12.0))
            .flex()
            .flex_col()
            .children(self.lines.iter().cloned().map(|l| div().child(l)))
    }
}

/// For `.tooltip(...)`: shows `text` on hover.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    let text = text.into();
    move |window, cx| Tooltip::view(vec![text.clone()], window, cx)
}

/// [`tooltip`] with each of `lines` on a line of its own.
pub fn tooltip_lines(lines: Vec<String>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    let lines: Vec<SharedString> = lines.into_iter().map(SharedString::from).collect();
    move |window, cx| Tooltip::view(lines.clone(), window, cx)
}
