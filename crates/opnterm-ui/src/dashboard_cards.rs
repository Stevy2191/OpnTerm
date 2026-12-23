// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dashboard's Blocks and Attention first views and its locked state
//! (page 2 of the layout redesign). The model comes from
//! `opnterm_state::dashboard` ([`host_card`], [`attention_first`]); this file
//! only draws it, with skin tokens (the rings use the meter colour, and the
//! warning and danger colours as a figure gets high, like the list's bars).
//!
//! - Blocks: group headers, then a grid of host cards: name, address, a
//!   menu button, CPU / MEM / DISK rings, the status, "Docker N", the uptime
//!   and the host's buttons. A host that needs attention has a coloured
//!   left edge.
//! - Attention first: the hosts that need attention as large cards, then
//!   compact tiles of the others.
//! - Locked: a centred panel while no workspace is unlocked.
//!
//! The grid is plain flex rows in a scrolling column (not a virtual list:
//! cards differ in height from group headers), which is fine for the few
//! hundred hosts a Dashboard holds.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, CursorStyle, InteractiveElement, IntoElement, MouseButton,
    ParentElement, PathBuilder, Pixels, StatefulInteractiveElement, Styled, Window, canvas, div,
    point, prelude::FluentBuilder, px, relative,
};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::main_layout::{CardHas, HostAction, card_actions, fit_actions};
use opnterm_state::AppData;
use opnterm_state::dashboard::{
    Attention, AttentionRow, Coverage, HostCard, HostGroup, HostRow, HostStatus, age_text,
    attention_first, host_card,
};
use opnterm_state::now_ms;

use crate::dashboard::{DashboardEvent, DashboardView, RowMenu, group_header, level_color};
use crate::sidebar::SidebarEvent;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, caption, pill, tooltip};

/// The narrowest a host card is drawn (the grid fits as many as it can).
const CARD_MIN: f32 = 240.0;
/// The narrowest a compact tile is drawn.
const TILE_MIN: f32 = 150.0;
const GRID_GAP: f32 = 12.0;
const TILE_GAP: f32 = 8.0;
/// Side padding of the views.
const PAD_X: f32 = 16.0;
/// The ring's size and stroke.
const RING: f32 = 46.0;
const RING_STROKE: f32 = 5.0;
/// A host button and the gap between buttons (as on the sidebar's cards).
const BUTTON: f32 = 24.0;
const BUTTON_GAP: f32 = 4.0;
/// Height of a group header in the grid.
const HEADER_H: f32 = 36.0;

/// How many cards fit a row of `width` points: one per [`CARD_MIN`],
/// from 1 to 6.
pub fn card_columns(width: f32) -> usize {
    ((width / CARD_MIN).floor() as usize).clamp(1, 6)
}

/// How many compact tiles fit a row of `width` points: from 1 to 8.
pub fn tile_columns(width: f32) -> usize {
    ((width / TILE_MIN).floor() as usize).clamp(1, 8)
}

/// The points of an arc, for a ring: starts at the top, goes clockwise,
/// `percent` of the circle, with `steps` segments (a whole circle for 100).
fn arc_points(center: (f32, f32), radius: f32, percent: u8, steps: usize) -> Vec<(f32, f32)> {
    let sweep = f32::from(percent.min(100)) / 100.0 * std::f32::consts::TAU;
    let start = -std::f32::consts::FRAC_PI_2;
    (0..=steps)
        .map(|i| {
            let a = start + sweep * i as f32 / steps as f32;
            (center.0 + radius * a.cos(), center.1 + radius * a.sin())
        })
        .collect()
}

/// Segments to draw `percent` of a ring smoothly.
fn arc_steps(percent: u8) -> usize {
    (usize::from(percent.min(100)) * 64 / 100).max(2)
}

fn is_critical(a: &Attention) -> bool {
    matches!(
        a,
        Attention::Down | Attention::HostKeyChanged | Attention::DiskHigh { critical: true, .. }
    )
}

/// One ring: the label under it and the whole percent in it ("\u{2014}"
/// while there is no figure; the ring is then empty).
fn ring(
    id: (&'static str, usize),
    label: &'static str,
    percent: Option<u8>,
    note: String,
    theme: &Theme,
) -> impl IntoElement {
    let color = level_color(percent.map_or(0.0, f32::from), theme);
    let track = theme.border;
    let paint = move |b: gpui::Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
        let c = (
            f32::from(b.origin.x) + f32::from(b.size.width) / 2.0,
            f32::from(b.origin.y) + f32::from(b.size.height) / 2.0,
        );
        let r = f32::from(b.size.width.min(b.size.height)) / 2.0 - RING_STROKE / 2.0;
        let stroke = |pts: Vec<(f32, f32)>, color, window: &mut Window| {
            let mut p = PathBuilder::stroke(px(RING_STROKE));
            for (i, (x, y)) in pts.into_iter().enumerate() {
                let q = point(px(x), px(y));
                if i == 0 {
                    p.move_to(q);
                } else {
                    p.line_to(q);
                }
            }
            if let Ok(path) = p.build() {
                window.paint_path(path, color);
            }
        };
        stroke(arc_points(c, r, 100, 64), track, window);
        if let Some(p) = percent.filter(|p| *p > 0) {
            stroke(arc_points(c, r, p, arc_steps(p)), color, window);
        }
    };
    div()
        .id(id)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .tooltip(tooltip(note))
        .child(
            div()
                .relative()
                .size(px(RING))
                .flex_shrink_0()
                .child(canvas(|_, _, _| {}, paint).absolute().size_full())
                .child(
                    div()
                        .absolute()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.0))
                        .text_color(if percent.is_some() {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .child(percent.map_or_else(|| "\u{2014}".to_string(), |p| p.to_string())),
                ),
        )
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme.text_muted)
                .child(label),
        )
}

/// A small vertical bar (the Attention first tiles): the fraction filled,
/// from the bottom; empty without a figure.
fn mini_bar(label: &'static str, percent: Option<u8>, theme: &Theme) -> gpui::Div {
    let fill = percent.map(|p| f32::from(p.min(100)) / 100.0);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(2.0))
        .child(
            div()
                .relative()
                .h(px(16.0))
                .rounded(px(3.0))
                .bg(theme.bg_input)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .when_some(fill, |d, f| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(relative(f))
                            .bg(level_color(f * 100.0, theme)),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(9.0))
                .text_color(theme.text_muted)
                .flex()
                .justify_center()
                .child(label),
        )
}

/// The big figure and its words for a host in the top section of
/// Attention first: "93 %" and "Disk /volume1"; a down host says so.
fn reason_parts(
    kind: &Attention,
    cpu: Option<f32>,
    mem: Option<u8>,
    text: &str,
) -> (String, String) {
    let pct = |v: Option<String>| v.map_or_else(|| "\u{2014}".to_string(), |v| format!("{v} %"));
    match kind {
        Attention::Down => ("Not answering".into(), String::new()),
        Attention::DiskHigh {
            mount, percent: p, ..
        } => (format!("{p} %"), format!("Disk {mount}")),
        Attention::MemHigh => (pct(mem.map(|m| m.to_string())), "Memory".into()),
        Attention::CpuHigh => (pct(cpu.map(|c| format!("{c:.0}"))), "CPU".into()),
        Attention::Container { .. } => ("Docker".into(), text.to_string()),
        Attention::Job { .. } => ("Job failed".into(), text.to_string()),
        Attention::NeedsSignIn => ("Sign in needed".into(), String::new()),
        Attention::HostKeyChanged => ("Host key changed".into(), String::new()),
    }
}

/// "14 of 16 online \u{b7} updated 12 s ago" under the Attention first title.
fn online_text(online: usize, total: usize, offline: bool, since: Option<Duration>) -> String {
    let online = if offline {
        "\u{2014}".to_string()
    } else {
        online.to_string()
    };
    let mut out = format!("{online} of {total} online");
    if let Some(d) = since {
        let secs = d.as_secs();
        let ago = match secs {
            0..60 => format!("{secs} s"),
            60..3600 => format!("{} min", secs / 60),
            _ => format!("{} h", secs / 3600),
        };
        out.push_str(&format!(" \u{b7} updated {ago} ago"));
    }
    out
}

/// "4 hosts need attention".
fn attention_title(n: usize) -> String {
    match n {
        0 => "No host needs attention".into(),
        1 => "1 host needs attention".into(),
        n => format!("{n} hosts need attention"),
    }
}

impl DashboardView {
    /// The buttons a host's card shows: its protocol's, as its Features
    /// switches and what it has allow, without More (the card's menu button
    /// is that), fitted to `room`.
    fn card_buttons(&self, data: &AppData, r: &HostRow, room: usize) -> Vec<HostAction> {
        let Some(h) = data
            .snapshot(r.workspace)
            .and_then(|s| s.hosts.iter().find(|x| x.id == r.host))
        else {
            return vec![HostAction::Terminal];
        };
        let has = CardHas {
            forwards: !h.settings.forwards.is_empty(),
            tunnel_running: self.tunnels.get(&r.host).is_some_and(|t| t.active),
            metrics: r.coverage == Coverage::Metrics,
        };
        let buttons = card_actions(r.protocol, &h.settings.about.features, has)
            .into_iter()
            .filter(|a| *a != HostAction::More)
            .collect();
        fit_actions(buttons, room)
    }

    /// What a card's button does: the same as the sidebar's.
    fn card_action(&mut self, w: WorkspaceId, h: HostId, a: HostAction, cx: &mut Context<Self>) {
        self.selected = Some(h);
        self.row_menu = None;
        match a {
            HostAction::Terminal => cx.emit(SidebarEvent::OpenHost(w, h)),
            HostAction::Files => cx.emit(SidebarEvent::OpenFiles(w, h)),
            HostAction::Tmux => cx.emit(SidebarEvent::OpenTmux(w, h)),
            HostAction::Metrics => cx.emit(SidebarEvent::OpenMetrics(w, h)),
            HostAction::Docker => cx.emit(SidebarEvent::OpenDocker(w, h)),
            HostAction::Services => cx.emit(SidebarEvent::OpenServices(w, h)),
            HostAction::Tunnels => {
                if self.tunnels.get(&h).is_some_and(|t| t.active) {
                    cx.emit(SidebarEvent::StopTunnels(h))
                } else {
                    cx.emit(SidebarEvent::StartTunnels(w, h))
                }
            }
            // The card's menu button opens it, where its position is known.
            HostAction::More => {}
        }
        cx.notify();
    }

    /// The host's menu (right-click, or a card's menu button) at `position`.
    fn open_row_menu(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        position: gpui::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(host);
        self.row_menu = Some(RowMenu {
            host,
            workspace,
            position,
        });
        cx.notify();
    }

    /// "Last seen 1 h ago" for a host that does not answer: when it last did.
    fn last_seen(&self, host: HostId) -> Option<String> {
        let at = self
            .history
            .get(&host)?
            .iter()
            .rev()
            .find(|s| s.status != HostStatus::Down)?
            .at_ms;
        Some(format!(
            "Last seen {}",
            age_text(Duration::from_millis((now_ms() - at).max(0) as u64))
        ))
    }

    /// The colour of a host's mark: its status badge's.
    fn edge_color(row: &HostRow, theme: &Theme) -> gpui::Hsla {
        if row.badge == opnterm_state::dashboard::Badge::Down
            || row.attention.iter().any(is_critical)
        {
            theme.danger
        } else {
            theme.warning
        }
    }

    /// The host card of the Blocks view.
    #[allow(clippy::too_many_arguments)]
    fn host_card_element(
        &self,
        ix: usize,
        card: &HostCard,
        row: &HostRow,
        compact: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (host, ws) = (row.host, row.workspace);
        let selected = self.selected == Some(host);
        let badge_color = crate::dashboard::status_color(row.badge, theme);
        let problem = card.attention.then(|| Self::edge_color(row, theme));
        let pill_color = problem.unwrap_or(badge_color);
        let tunnel_on = self.tunnels.get(&host).is_some_and(|t| t.active);
        let metrics = row.coverage == Coverage::Metrics;

        let head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(crate::chrome::status_dot(badge_color, 8.0, theme))
            .child(
                div()
                    .id(("dash-card-name", ix))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(card.name.clone()),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(card.address.clone()),
                    )
                    .tooltip(tooltip(match row.explanation() {
                        Some(why) => format!("{}\n{why}", card.name),
                        None => card.name.clone(),
                    })),
            )
            .child(
                div()
                    .id(("dash-card-more", ix))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .size(px(BUTTON))
                    .rounded(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.bg_input))
                    .tooltip(tooltip(
                        "More: edit, duplicate, move, rename, delete, export",
                    ))
                    .child(crate::icons::icon(
                        crate::icons::host_action(HostAction::More),
                        14.0,
                        theme.text_muted,
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_row_menu(ws, host, e.position, cx);
                        }),
                    ),
            );

        // The rings, or why there are none: a host checked for up/down only.
        let body = if metrics || row.cpu.is_some() || row.mem.is_some() {
            let disk_note = match &row.disk_worst {
                Some((mount, p)) => format!("Disk {mount} {p} %"),
                None => "Disk".to_string(),
            };
            let note = |label: &str, p: Option<u8>| match p {
                Some(p) => format!("{label} {p} %"),
                None => format!("{label}: no figure yet"),
            };
            let notes = [
                note("CPU", card.rings[0].percent),
                note("Memory", card.rings[1].percent),
                if card.rings[2].percent.is_some() {
                    disk_note
                } else {
                    note("Disk", None)
                },
            ];
            let mut rings = div().flex().flex_row().justify_around();
            for (k, (r, note)) in card.rings.iter().zip(notes).enumerate() {
                rings = rings.child(ring(
                    ("dash-ring", ix * 3 + k),
                    r.label,
                    r.percent,
                    note,
                    theme,
                ));
            }
            rings.into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .h(px(RING + 16.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child("Up/down only, no metrics")
                .into_any_element()
        };

        let status = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .child(pill(card.status_text.clone(), pill_color, theme))
            .child(div().flex_1())
            .children(
                card.docker_text
                    .clone()
                    .map(|t| div().flex_shrink_0().whitespace_nowrap().child(t)),
            )
            .children(
                card.uptime_text
                    .clone()
                    .map(|t| div().flex_shrink_0().whitespace_nowrap().child(t)),
            );

        let buttons = (!compact).then(|| {
            let mut row_el = div().flex().flex_row().gap(px(BUTTON_GAP));
            for (k, &a) in card.actions.iter().enumerate() {
                let on = a == HostAction::Tunnels && tunnel_on;
                row_el = row_el.child(
                    div()
                        .id(("dash-card-button", ix * HostAction::ORDER.len() + k))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(BUTTON))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(if on { theme.success } else { theme.border })
                        .bg(theme.bg)
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(theme.bg_input))
                        .tooltip(tooltip(crate::sidebar::action_tip(a, on)))
                        .child(crate::icons::icon(
                            crate::icons::host_action(a),
                            14.0,
                            if on { theme.success } else { theme.text },
                        ))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.card_action(ws, host, a, cx)
                        })),
                );
            }
            row_el
        });

        // Quick actions: chips that open the host's terminal and run it.
        let quick = (!compact && !card.quick.is_empty()).then(|| {
            let mut chips = div().flex().flex_row().flex_wrap().gap(px(4.0));
            for (k, q) in card.quick.iter().enumerate() {
                let command = q.command.clone();
                chips = chips.child(
                    div()
                        .id(("dash-card-quick", ix * 64 + k.min(63)))
                        .max_w(px(140.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg)
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.text_color(theme.text).border_color(theme.accent))
                        .tooltip(tooltip(q.command.clone()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.selected = Some(host);
                            cx.emit(SidebarEvent::RunQuick(ws, host, command.clone()));
                        }))
                        .child(q.label.clone()),
                );
            }
            chips
        });

        div()
            .id(("dash-card", ix))
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(if compact { 6.0 } else { 10.0 }))
            .p(px(if compact { 8.0 } else { 12.0 }))
            .rounded(px(10.0))
            .border_1()
            .border_color(if selected { theme.accent } else { theme.border })
            .bg(if selected {
                theme.accent_soft
            } else {
                theme.bg_panel
            })
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.border_color(theme.accent.opacity(0.6)))
            // A host that needs attention has a coloured left edge.
            .children(problem.map(|c| {
                div()
                    .absolute()
                    .left_0()
                    .top(px(8.0))
                    .bottom(px(8.0))
                    .w(px(3.0))
                    .rounded_r(px(2.0))
                    .bg(c)
            }))
            .child(head)
            .child(body)
            .child(status)
            .children(buttons)
            .children(quick)
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                this.selected = Some(host);
                this.row_menu = None;
                if e.click_count() >= 2 {
                    cx.emit(SidebarEvent::OpenHost(ws, host));
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    this.open_row_menu(ws, host, e.position, cx);
                }),
            )
            .into_any_element()
    }

    /// What the Blocks and Attention first views show instead of cards when
    /// there is nothing to draw.
    fn nothing_to_show(&self, theme: &Theme) -> Option<AnyElement> {
        let m = &self.model;
        if m.no_hosts {
            return Some(self.no_hosts_panel(theme));
        }
        m.hosts.is_empty().then(|| {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .text_color(theme.text_muted)
                .child("No host matches the filter")
                .into_any_element()
        })
    }

    /// Blocks: group headers, then a grid of host cards. `width` is the
    /// width of the area.
    pub(crate) fn blocks_body(
        &self,
        width: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(other) = self.nothing_to_show(theme) {
            return other;
        }
        let m = self.model.clone();
        let compact = self.prefs.compact;
        let inner = (width - 2.0 * PAD_X).max(0.0);
        let cols = card_columns(inner);
        let card_w = (inner - GRID_GAP * (cols - 1) as f32) / cols as f32;
        // Buttons that fit a card (padding 12 and a 1 px border each side).
        let room = (((card_w - 26.0) + BUTTON_GAP) / (BUTTON + BUTTON_GAP)).max(0.0) as usize;
        let cards: HashMap<HostId, HostCard> = {
            let data = self.data.read(cx);
            m.hosts
                .iter()
                .map(|r| {
                    let mut card = host_card(r, self.card_buttons(data, r, room));
                    card.quick = data
                        .snapshot(r.workspace)
                        .and_then(|s| s.hosts.iter().find(|x| x.id == r.host))
                        .map(|h| h.settings.quick_actions.clone())
                        .unwrap_or_default();
                    (r.host, card)
                })
                .collect()
        };
        let headers = self.prefs.grouping != opnterm_state::dashboard::Grouping::None;
        let weak = cx.entity().downgrade();
        let mut column = div()
            .id("dash-blocks")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(12.0));
        let mut ix = 0;
        for (gi, g) in m.groups.iter().enumerate() {
            if headers {
                column = column.child(group_header(&m, gi, HEADER_H, weak.clone(), theme));
            }
            if headers && g.collapsed {
                continue;
            }
            let mut grid = div()
                .flex()
                .flex_col()
                .gap(px(GRID_GAP))
                .px(px(PAD_X))
                .py(px(10.0));
            for chunk in g.rows.chunks(cols) {
                let mut line = div().flex().flex_row().gap(px(GRID_GAP));
                for row in chunk {
                    if let Some(card) = cards.get(&row.host) {
                        line =
                            line.child(self.host_card_element(ix, card, row, compact, theme, cx));
                        ix += 1;
                    }
                }
                // Keeps the last row's cards as wide as the others.
                for _ in chunk.len()..cols {
                    line = line.child(div().flex_1().min_w_0());
                }
                grid = grid.child(line);
            }
            column = column.child(grid);
        }
        column.into_any_element()
    }

    /// A compact tile of the Attention first view's groups.
    fn tile(&self, ix: usize, row: &HostRow, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (host, ws) = (row.host, row.workspace);
        let selected = self.selected == Some(host);
        let bars = if row.badge == opnterm_state::dashboard::Badge::Down {
            div()
                .h(px(22.0))
                .text_size(px(11.0))
                .text_color(theme.danger)
                .child("Not answering")
        } else if row.coverage != Coverage::Metrics {
            div()
                .h(px(22.0))
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child("up/down only")
        } else {
            div()
                .flex()
                .flex_row()
                .gap(px(4.0))
                .child(mini_bar("CPU", row.cpu.map(|c| c.floor() as u8), theme))
                .child(mini_bar("MEM", row.mem_percent(), theme))
                .child(mini_bar("DSK", row.disk_worst.as_ref().map(|d| d.1), theme))
        };
        div()
            .id(("dash-tile", ix))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(6.0))
            .p(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(if selected { theme.accent } else { theme.border })
            .bg(theme.bg_panel)
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.border_color(theme.accent.opacity(0.6)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .child(crate::chrome::status_dot(
                        crate::dashboard::status_color(row.badge, theme),
                        6.0,
                        theme,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(row.name.clone()),
                    ),
            )
            .child(bars)
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                this.selected = Some(host);
                this.row_menu = None;
                if e.click_count() >= 2 {
                    cx.emit(SidebarEvent::OpenHost(ws, host));
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    this.open_row_menu(ws, host, e.position, cx);
                }),
            )
            .into_any_element()
    }

    /// A large card of the top section of Attention first.
    fn urgent_card(
        &self,
        ix: usize,
        row: &HostRow,
        reason: Option<(&AttentionRow, usize)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (host, ws) = (row.host, row.workspace);
        let color = Self::edge_color(row, theme);
        let (big, small) = match reason {
            Some((a, _)) => reason_parts(&a.kind, row.cpu, row.mem_percent(), &a.text),
            None => (String::new(), String::new()),
        };
        let more = reason
            .map(|(_, n)| n)
            .filter(|n| *n > 1)
            .map(|n| format!(" \u{b7} +{} more", n - 1))
            .unwrap_or_default();
        let down = row.badge == opnterm_state::dashboard::Badge::Down;
        let selected = self.selected == Some(host);
        div()
            .id(("dash-urgent", ix))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(if selected {
                theme.accent
            } else {
                color.opacity(0.55)
            })
            .bg(theme.bg_panel)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(crate::chrome::status_dot(color, 8.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(row.name.clone()),
                    )
                    .child(
                        div()
                            .id(("dash-urgent-open", ix))
                            .flex()
                            .flex_row()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(4.0))
                            .h(px(BUTTON))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(11.0))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(theme.bg_input))
                            .tooltip(tooltip(crate::sidebar::action_tip(
                                HostAction::Terminal,
                                false,
                            )))
                            .child(crate::icons::icon(
                                crate::icons::host_action(HostAction::Terminal),
                                12.0,
                                theme.text,
                            ))
                            .child("Open")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.card_action(ws, host, HostAction::Terminal, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_size(px(if down { 16.0 } else { 20.0 }))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(big),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(format!("{small}{more}")),
                    ),
            )
            .when(down, |d| {
                d.child(caption(
                    self.last_seen(host)
                        .or_else(|| row.age.map(|a| format!("Last seen {}", age_text(a))))
                        .unwrap_or_else(|| "Not seen yet".to_string()),
                    theme,
                ))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(host);
                this.row_menu = None;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    this.open_row_menu(ws, host, e.position, cx);
                }),
            )
            .into_any_element()
    }

    /// A group's small title in Attention first: "LAB 8", folds on click.
    fn tile_group_header(
        &self,
        gi: usize,
        g: &HostGroup,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = g.key.clone();
        div()
            .id(("dash-tile-group", gi))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .mt(px(14.0))
            .mb(px(8.0))
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .cursor(CursorStyle::PointingHand)
            .child(if g.collapsed { "\u{25b8}" } else { "\u{25be}" })
            .child(g.title.to_uppercase())
            .child(
                div()
                    .text_color(theme.text_muted.opacity(0.7))
                    .child(g.rows.len().to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_group(key.clone(), cx)))
            .into_any_element()
    }

    /// Attention first: the hosts that need attention as large cards, then
    /// compact tiles of the others, then a line of recent activity.
    pub(crate) fn attention_body(
        &self,
        width: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = self.model.clone();
        let s = &m.summary;
        let (urgent, groups) = attention_first(&m);
        let since = s
            .last_update_ms
            .map(|t| Duration::from_millis((now_ms() - t).max(0) as u64));
        let inner = (width - 2.0 * PAD_X).max(0.0);

        // The title row: what is wrong, the filter and the View button.
        let title = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(16.0))
            .px(px(PAD_X))
            .pt(px(16.0))
            .pb(px(4.0))
            .child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_size(px(15.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(attention_title(urgent.len())),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(online_text(s.online, s.total, s.offline, since)),
            )
            .child(div().flex_1())
            .child(div().w(px(200.0)).child(self.filter.clone()))
            .child(self.view_button(theme, cx));

        let mut column = div()
            .id("dash-attention-view")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(12.0));

        if let Some(other) = self.nothing_to_show(theme) {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(title)
                .child(other)
                .into_any_element();
        }

        // The worst reason of each host, and how many it has.
        let mut reasons: HashMap<HostId, (&AttentionRow, usize)> = HashMap::new();
        for a in &m.attention {
            reasons
                .entry(a.host)
                .and_modify(|(_, n)| *n += 1)
                .or_insert((a, 1));
        }
        let cols = card_columns(inner).min(4);
        let card_gap = GRID_GAP;
        let mut ix = 0;
        if !urgent.is_empty() {
            let mut top = div()
                .flex()
                .flex_col()
                .gap(px(card_gap))
                .px(px(PAD_X))
                .py(px(8.0));
            for chunk in urgent.chunks(cols) {
                let mut line = div().flex().flex_row().gap(px(card_gap));
                for row in chunk {
                    line = line.child(self.urgent_card(
                        ix,
                        row,
                        reasons.get(&row.host).copied(),
                        theme,
                        cx,
                    ));
                    ix += 1;
                }
                for _ in chunk.len()..cols {
                    line = line.child(div().flex_1().min_w_0());
                }
                top = top.child(line);
            }
            column = column.child(top);
        }

        let tiles = tile_columns(inner);
        let headers = self.prefs.grouping != opnterm_state::dashboard::Grouping::None;
        let mut grouped = div().flex().flex_col().px(px(PAD_X));
        let mut tile_ix = 0;
        for (gi, g) in groups.iter().enumerate() {
            if headers {
                grouped = grouped.child(self.tile_group_header(gi, g, theme, cx));
            } else {
                grouped = grouped.child(div().h(px(10.0)));
            }
            if headers && g.collapsed {
                continue;
            }
            let mut grid = div().flex().flex_col().gap(px(TILE_GAP));
            for chunk in g.rows.chunks(tiles) {
                let mut line = div().flex().flex_row().gap(px(TILE_GAP));
                for row in chunk {
                    line = line.child(self.tile(tile_ix, row, theme, cx));
                    tile_ix += 1;
                }
                for _ in chunk.len()..tiles {
                    line = line.child(div().flex_1().min_w_0());
                }
                grid = grid.child(line);
            }
            grouped = grouped.child(grid);
        }
        column = column.child(grouped);

        // Recent activity: the newest three on one line; "Show all" opens
        // the whole list.
        let newest: Vec<String> = m
            .activity
            .iter()
            .take(3)
            .map(|a| format!("{} {}", a.when, a.text))
            .collect();
        let activity = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.0))
            .px(px(PAD_X))
            .pt(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(crate::chrome::section_header("Recent activity", theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(if newest.is_empty() {
                                "No activity on this device yet".to_string()
                            } else {
                                newest.join(" \u{b7} ")
                            }),
                    )
                    .when(m.activity.len() > 3 || self.show_all_activity, |d| {
                        d.child(
                            div()
                                .id("dash-activity-all")
                                .flex_shrink_0()
                                .text_color(theme.accent)
                                .cursor(CursorStyle::PointingHand)
                                .child(if self.show_all_activity {
                                    "Show less"
                                } else {
                                    "Show all"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_all_activity = !this.show_all_activity;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(self.show_all_activity, |d| {
                d.child(self.activity_panel(theme).h(px(170.0)))
            });
        column = column.child(activity);

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(title)
            .child(column)
            .into_any_element()
    }

    /// The locked state: a centred panel while no workspace is unlocked.
    pub(crate) fn locked_panel(
        &self,
        workspace: WorkspaceId,
        name: &str,
        place: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let touch_id = self.touch_id_available;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(14.0))
            .text_center()
            .child(crate::icons::icon(
                crate::icons::LOCK,
                40.0,
                theme.text_muted,
            ))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(format!("{name} is locked")),
            )
            .child(
                div()
                    .max_w(px(380.0))
                    .text_color(theme.text_muted)
                    .child(LOCKED_BODY),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(
                        button("dash-unlock", "Unlock", ButtonKind::Primary, theme).on_click(
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(SidebarEvent::Unlock(workspace))
                            }),
                        ),
                    )
                    .when(touch_id, |d| {
                        d.child(
                            button(
                                "dash-touch-id",
                                "Use Touch ID",
                                ButtonKind::Secondary,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |_, _, _, cx| cx.emit(DashboardEvent::UseTouchId(workspace)),
                            )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(place.to_string())
                    .child("\u{b7}")
                    .child(
                        div()
                            .id("dash-switch-workspace")
                            .text_color(theme.accent)
                            .cursor(CursorStyle::PointingHand)
                            .child("Switch workspace")
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(crate::SwitchAccount), cx)
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// The locked panel's text.
const LOCKED_BODY: &str = if cfg!(target_os = "macos") {
    "Unlock it to see its hosts, metrics and alerts. This Mac's local shell works without unlocking."
} else {
    "Unlock it to see its hosts, metrics and alerts. This computer's local shell works without unlocking."
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_per_row() {
        assert_eq!(card_columns(230.0), 1);
        assert_eq!(card_columns(500.0), 2);
        assert_eq!(card_columns(2000.0), 6);
        // A row never has no card, and 480 is exactly two.
        assert_eq!(card_columns(0.0), 1);
        assert_eq!(card_columns(-5.0), 1);
        assert_eq!(card_columns(479.0), 1);
        assert_eq!(card_columns(480.0), 2);
    }

    #[test]
    fn tiles_per_row() {
        assert_eq!(tile_columns(100.0), 1);
        assert_eq!(tile_columns(1248.0), 8);
        assert_eq!(tile_columns(5000.0), 8);
    }

    #[test]
    fn arcs_start_at_the_top_and_go_round() {
        let c = (50.0, 50.0);
        let quarter = arc_points(c, 10.0, 25, 16);
        let (x0, y0) = quarter[0];
        assert!(
            (x0 - 50.0).abs() < 1e-3 && (y0 - 40.0).abs() < 1e-3,
            "{x0},{y0}"
        );
        // A quarter ends at the right (3 o'clock).
        let (x1, y1) = quarter[quarter.len() - 1];
        assert!(
            (x1 - 60.0).abs() < 1e-3 && (y1 - 50.0).abs() < 1e-3,
            "{x1},{y1}"
        );
        // A whole ring comes back to its start.
        let full = arc_points(c, 10.0, 100, 64);
        let (a, b) = (full[0], full[full.len() - 1]);
        assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3);
        assert!(arc_steps(1) >= 2 && arc_steps(100) == 64);
    }

    #[test]
    fn the_big_figure_names_the_reason() {
        let disk = Attention::DiskHigh {
            mount: "/volume1".into(),
            percent: 93,
            critical: true,
        };
        assert_eq!(
            reason_parts(&disk, None, None, ""),
            ("93 %".into(), "Disk /volume1".into())
        );
        assert_eq!(
            reason_parts(&Attention::MemHigh, None, Some(81), ""),
            ("81 %".into(), "Memory".into())
        );
        assert_eq!(
            reason_parts(&Attention::CpuHigh, Some(94.7), None, ""),
            ("95 %".into(), "CPU".into())
        );
        // No figure is a dash, never 0 %.
        assert_eq!(
            reason_parts(&Attention::MemHigh, None, None, "").0,
            "\u{2014}"
        );
        assert_eq!(
            reason_parts(&Attention::Down, None, None, ""),
            ("Not answering".into(), String::new())
        );
    }

    #[test]
    fn titles_agree_with_the_count() {
        assert_eq!(attention_title(0), "No host needs attention");
        assert_eq!(attention_title(1), "1 host needs attention");
        assert_eq!(attention_title(4), "4 hosts need attention");
        assert_eq!(
            online_text(14, 16, false, Some(Duration::from_secs(12))),
            "14 of 16 online \u{b7} updated 12 s ago"
        );
        assert_eq!(online_text(0, 16, true, None), "\u{2014} of 16 online");
    }
}
