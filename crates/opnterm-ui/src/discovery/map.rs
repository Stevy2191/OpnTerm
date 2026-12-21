// SPDX-License-Identifier: GPL-3.0-or-later
//! The address map and the type chips above the table.

use std::net::Ipv4Addr;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, ScrollStrategy,
    StatefulInteractiveElement, Styled, canvas, div, prelude::FluentBuilder, px,
};
use opnterm_state::device_kind::DeviceKind;
use opnterm_state::page::{self, Square};

use super::DiscoveryView;
use crate::device_icons::device_icon;
use crate::theme::Theme;
use crate::widgets::{caption, tooltip_lines};

/// Squares in a row of the map.
const PER_ROW: usize = 43;
/// A square at full size, the least it shrinks to, and the gap.
const SQUARE_MAX: f32 = 11.0;
const SQUARE_MIN: f32 = 8.0;
const SQUARE_GAP: f32 = 3.0;
/// With more than one block the map scrolls at this height.
const MAP_MAX_H: f32 = 180.0;

/// The words of a square, in the key and the tooltip.
pub(super) fn square_words(s: Square) -> &'static str {
    match s {
        Square::Answered => "Answered",
        Square::Quiet => "Found, but ignores ping",
        Square::Nothing => "Nothing there",
        Square::Waiting => "Not checked yet",
        Square::Left => "Not in this scan",
    }
}

/// The side of a square when the map has `width` points (0: not measured
/// yet): 11 px, shrinking with the window but never under 8.
pub(super) fn square_size(width: f32) -> f32 {
    if width <= 0.0 {
        return SQUARE_MAX;
    }
    let fit = (width - SQUARE_GAP * (PER_ROW - 1) as f32) / PER_ROW as f32;
    fit.clamp(SQUARE_MIN, SQUARE_MAX).floor()
}

impl DiscoveryView {
    /// A click on a square with a device: select it, clear the type filter
    /// if it would hide it, and scroll the table to it.
    fn select_from_map(&mut self, addr: Ipv4Addr, cx: &mut Context<Self>) {
        if let Some(k) = self.kind_filter
            && self.device(addr).is_some_and(|d| d.kind() != k)
        {
            self.kind_filter = None;
        }
        self.row_menu = None;
        self.select(Some(addr), cx);
        self.rebuild(cx);
        let at = self
            .rows
            .iter()
            .position(|ix| self.devices.get(*ix).is_some_and(|d| d.ip() == addr));
        if let Some(i) = at {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
    }

    /// The map: a square for each address of the scan, a block for each
    /// /24, and the key.
    pub(super) fn render_map(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let side = square_size(self.map_width.get());
        let many = self.map_blocks.len() > 1;
        let mut blocks = div().flex().flex_col().gap(px(9.0));
        for (b, block) in self.map_blocks.iter().enumerate() {
            let mut grid = div().flex().flex_col().gap(px(SQUARE_GAP));
            for (r, line_cells) in block.cells.chunks(PER_ROW).enumerate() {
                let mut line = div().flex().flex_row().gap(px(SQUARE_GAP));
                for (c, (ip, in_scan)) in line_cells.iter().copied().enumerate() {
                    let d = self.device(ip);
                    let sq = page::square(in_scan, self.checked.contains(&ip), d);
                    let color = match sq {
                        Square::Answered => theme.success,
                        Square::Quiet => theme.warning,
                        Square::Nothing => theme.border,
                        Square::Waiting => theme.border.opacity(0.45),
                        Square::Left => theme.border.opacity(0.2),
                    };
                    let dim = self
                        .kind_filter
                        .is_some_and(|k| !d.is_some_and(|d| d.kind() == k));
                    let mut el = div()
                        .id(("disc-sq", (b * 1000 + r) * PER_ROW + c))
                        .size(px(side))
                        .flex_shrink_0()
                        .rounded(px(2.5))
                        .bg(if dim { color.opacity(0.25) } else { color });
                    let words = square_words(sq);
                    el = match d {
                        Some(d) => {
                            let tip = vec![
                                match d.display_name() {
                                    Some(n) => format!("{ip} \u{b7} {n}"),
                                    None => ip.to_string(),
                                },
                                words.to_string(),
                            ];
                            el.cursor_pointer()
                                .when(self.selected == Some(ip), |s| {
                                    s.border_2().border_color(theme.text)
                                })
                                .tooltip(tooltip_lines(tip))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_from_map(ip, cx);
                                }))
                        }
                        None => el.tooltip(tooltip_lines(vec![ip.to_string(), words.to_string()])),
                    };
                    line = line.child(el);
                }
                grid = grid.child(line);
            }
            blocks = blocks.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .when(many, |d| d.child(caption(block.label.clone(), theme)))
                    .child(grid),
            );
        }
        let key = |c: gpui::Hsla, t: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(div().size(px(9.0)).rounded(px(2.0)).bg(c))
                .child(caption(t, theme).text_size(px(11.0)))
        };
        // Measures the map as laid out; a new width draws the squares again.
        let measure = {
            let cell = self.map_width.clone();
            let view = cx.entity().downgrade();
            canvas(
                move |bounds, _, cx| {
                    let w = f32::from(bounds.size.width);
                    if (w - cell.get()).abs() >= 1.0 {
                        cell.set(w);
                        cx.defer(move |cx| {
                            let _ = view.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        let full = SQUARE_MAX * PER_ROW as f32 + SQUARE_GAP * (PER_ROW - 1) as f32;
        let least = SQUARE_MIN * PER_ROW as f32 + SQUARE_GAP * (PER_ROW - 1) as f32;
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_shrink(1.0)
            .w(px(full))
            .min_w(px(least))
            .max_w_full()
            .gap(px(9.0))
            .child(measure)
            .child(if many {
                div()
                    .id("disc-map-scroll")
                    .max_h(px(MAP_MAX_H))
                    .overflow_y_scroll()
                    .child(blocks)
                    .into_any_element()
            } else {
                blocks.into_any_element()
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(14.0))
                    .child(key(theme.success, square_words(Square::Answered)))
                    .child(key(theme.warning, square_words(Square::Quiet)))
                    .child(key(theme.border, square_words(Square::Nothing))),
            )
    }

    /// What was found, by type; a click lists only that type, a second
    /// click lists all again.
    pub(super) fn render_chips(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let (chips, identifying) = page::chips(&self.devices, self.state.running);
        let chip = |id: usize, on: bool| {
            div()
                .id(("disc-chip", id))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(if on { theme.accent } else { theme.border })
                .bg(if on {
                    theme.accent_soft
                } else {
                    theme.bg_input
                })
                .text_size(px(12.0))
                .cursor_pointer()
        };
        let mut row = div().flex().flex_row().flex_wrap().gap(px(6.0));
        if !self.devices.is_empty() {
            row = row.child(
                chip(usize::MAX, self.kind_filter.is_none())
                    .child("All")
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(self.devices.len().to_string()),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.kind_filter = None;
                        this.rebuild(cx);
                    })),
            );
        }
        for (i, c) in chips.into_iter().enumerate() {
            let kind = c.kind;
            row = row.child(
                chip(i, self.kind_filter == Some(kind))
                    .child(device_icon(kind, theme.text, 14.0))
                    .child(if kind == DeviceKind::Unknown {
                        "Unknown"
                    } else {
                        kind.label()
                    })
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(c.count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kind_filter = (this.kind_filter != Some(kind)).then_some(kind);
                        this.rebuild(cx);
                    })),
            );
        }
        if identifying > 0 {
            row = row.child(
                caption(format!("{identifying} being identified\u{2026}"), theme)
                    .h(px(28.0))
                    .flex()
                    .items_center(),
            );
        }
        // Takes the room beside the map, or goes under it when there is
        // none.
        div()
            .flex_grow(1.0)
            .flex_basis(px(280.0))
            .min_w_0()
            .max_w_full()
            .child(row)
    }

    /// The map and the chips, side by side; nothing before a scan.
    pub(super) fn render_overview(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.map_blocks.is_empty() && self.devices.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .flex_shrink_0()
                .gap_x(px(24.0))
                .gap_y(px(10.0))
                .when(!self.map_blocks.is_empty(), |d| {
                    d.child(self.render_map(theme, cx))
                })
                .child(self.render_chips(theme, cx))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squares_shrink_with_the_window_but_not_under_eight() {
        assert_eq!(square_size(0.0), 11.0);
        assert_eq!(square_size(2000.0), 11.0);
        assert_eq!(square_size(599.0), 11.0);
        assert_eq!(square_size(500.0), 8.0);
        assert_eq!(square_size(100.0), 8.0);
        let mid = square_size(540.0);
        assert!((8.0..=11.0).contains(&mid));
    }
}
