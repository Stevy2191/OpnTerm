// SPDX-License-Identifier: GPL-3.0-or-later
//! The 52 px icon rail on the window's left edge (mockup `Main.dc.html`):
//! Hosts, Dashboard, Discovery, Nmap and Credentials at the top, Settings at the
//! bottom. A click emits [`RailEvent::Picked`]; the window decides what it
//! opens (Hosts toggles the host drawer).

use gpui::prelude::FluentBuilder;
use gpui::{
    Context, CursorStyle, EventEmitter, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use opnterm_core::main_layout::{RAIL, RailItem};

use crate::theme::Theme;

/// What the rail tells the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailEvent {
    Picked(RailItem),
}

/// The icon rail. `active` is the item drawn as current: Hosts while the
/// drawer is open, else the page in front (set by the window).
#[derive(Default)]
pub struct Rail {
    active: Option<RailItem>,
}

impl EventEmitter<RailEvent> for Rail {}

impl Rail {
    pub fn new() -> Self {
        Rail::default()
    }

    /// Marks `item` as current (no redraw: the window draws the rail).
    pub fn set_active(&mut self, item: Option<RailItem>) {
        self.active = item;
    }
}

fn label(item: RailItem) -> String {
    let mac = cfg!(target_os = "macos");
    match item {
        RailItem::Hosts => format!("Hosts ({})", if mac { "\u{2318}B" } else { "Ctrl+Shift+B" }),
        RailItem::Dashboard => format!(
            "Dashboard ({})",
            if mac { "\u{2318}0" } else { "Ctrl+Shift+0" }
        ),
        RailItem::Discovery => "Discovery".into(),
        RailItem::Nmap => "Nmap".into(),
        RailItem::Credentials => "Credentials".into(),
        RailItem::Settings => format!(
            "Settings ({})",
            if mac { "\u{2318}," } else { "Ctrl+Shift+," }
        ),
    }
}

impl Render for Rail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let button = |item: RailItem, cx: &mut Context<Self>| {
            let active = self.active == Some(item);
            let color = if active {
                theme.accent
            } else {
                theme.text_muted
            };
            div()
                .id(("rail", item as usize))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(36.0))
                .rounded(px(8.0))
                .cursor(CursorStyle::PointingHand)
                .when(active, |d| d.bg(theme.accent_soft))
                .when(!active, |d| d.hover(|s| s.bg(theme.bg_input)))
                .tooltip(crate::widgets::tooltip(label(item)))
                .child(crate::icons::icon(
                    crate::icons::rail_item(item),
                    18.0,
                    color,
                ))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(RailEvent::Picked(item));
                }))
        };
        let mut rail = div()
            .id("rail")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .w(px(RAIL))
            .h_full()
            .py(px(10.0))
            .bg(theme.bg_sidebar)
            .border_r_1()
            .border_color(theme.border);
        for item in RailItem::DESKTOP_TOP {
            rail = rail.child(button(item, cx));
        }
        rail.child(div().flex_1())
            .child(button(RailItem::Settings, cx))
    }
}
