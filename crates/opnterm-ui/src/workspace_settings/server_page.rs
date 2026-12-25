// SPDX-License-Identifier: GPL-3.0-or-later
//! The Server tab's layout (#117), as on the web page: three cards
//! (Running sessions, Tunnels, Scheduled snippets) and the chosen card's
//! list under them, remembered in the settings. The words and rules are
//! shared ([`opnterm_sync::server_page`]).

use gpui::{AppContext, Context, Entity, ParentElement, Styled, div, prelude::*, px, relative};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_proto::server_sessions::{Kind, RunningList};
use opnterm_sync::server_page::{
    Fill, ListChoice, RUNNING_EMPTY, SCHEDULED_EMPTY_BODY, SCHEDULED_EMPTY_TITLE, SCHEDULED_NEEDS,
    TUNNELS_EMPTY, TUNNELS_NOTE, TunnelRow, allowed_text, detached_ids, ended_detached_text, fill,
    fill_share, filter_tunnels, idle_line, scheduled_card, tunnel_label, tunnel_rows, tunnels_card,
    tunnels_text, where_text,
};
use opnterm_sync::server_tabs::{end_all_detached_label, viewers_text};

use super::server_work::Work;
use super::{WorkspacesPane, small, small_i};
use crate::AppSettings;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{ButtonKind, caption, pill};

/// Widths of the tables' fixed columns.
const HOST_W: f32 = 170.0;
const STARTED_W: f32 = 90.0;
const STATUS_W: f32 = 160.0;
const ACT_W: f32 = 170.0;
/// Narrower than this, a table scrolls sideways.
const TABLE_MIN_W: f32 = 760.0;

/// "14:02" today, "Mon 14:02" this week, else the date.
fn started_text(secs: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(t) = Local.timestamp_opt(secs, 0).single() else {
        return String::new();
    };
    let now = Local::now();
    let age = now.timestamp() - secs;
    if age < 86_400 && t.day() == now.day() {
        t.format("%H:%M").to_string()
    } else if age < 6 * 86_400 {
        t.format("%a %H:%M").to_string()
    } else {
        t.format("%Y-%m-%d %H:%M").to_string()
    }
}

impl WorkspacesPane {
    /// Workspace `ws`'s account: the cards, and the chosen card's list.
    pub(super) fn server_page_for(
        &mut self,
        ws: WorkspaceId,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> Option<gpui::Div> {
        let allowed = matches!(self.sessions.get(&ws), Some(Some(Ok(st))) if st.allowed);
        if !allowed {
            return None;
        }
        self.load_running(ws, false, cx);
        self.load_work(ws, false, cx);
        let running = match self.running.get(&ws) {
            Some(Some(Ok(l))) => Some(l.clone()),
            _ => None,
        };
        let work = match self.work.get(&ws) {
            Some(Some(Ok(w))) => Some(w.clone()),
            _ => None,
        };
        let chosen = AppSettings::get(cx).server_page_list;
        let mut cards = div().flex().flex_row().gap(px(12.0)).pt(px(10.0));
        for (i, c) in ListChoice::ALL.into_iter().enumerate() {
            let body =
                match c {
                    ListChoice::Running => running.as_ref().map(|l| running_card(l, theme)),
                    ListChoice::Tunnels => work.as_ref().map(|w| {
                        let (line, failed) = tunnels_card(&w.tunnels);
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(big(w.tunnels.tunnels.len().to_string()))
                            .child(caption(line, theme))
                            .children(failed.map(|o| {
                                div().text_color(theme.warning).text_size(px(12.0)).child(o)
                            }))
                    }),
                    ListChoice::Scheduled => work.as_ref().map(|k| {
                        let all = k.schedules.schedules.len();
                        let on = k.schedules.schedules.iter().filter(|s| s.enabled).count();
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(big(all.to_string()))
                            .child(caption(scheduled_card(on, all), theme))
                    }),
                };
            let is = chosen == c;
            cards = cards.child(
                div()
                    .id(("server-card", i))
                    .flex_1()
                    .min_w(px(150.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(14.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_panel)
                    .border_1()
                    .border_color(if is { theme.accent } else { theme.border })
                    .cursor_pointer()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(c.title()),
                    )
                    .children(body)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        AppSettings::update(cx, |s| s.server_page_list = c);
                    })),
            );
        }
        let list = match chosen {
            ListChoice::Running => running.map(|l| self.running_table(ws, &l, cx, theme)),
            ListChoice::Tunnels => work.map(|w| self.tunnels_table(ws, &w, cx, theme)),
            ListChoice::Scheduled => work.map(|w| self.scheduled_list(ws, &w, cx, theme)),
        };
        let list = list.or_else(|| {
            // Asking, or the server refused: say so in the list's place.
            let e = match chosen {
                ListChoice::Running => match self.running.get(&ws) {
                    Some(Some(Err(e))) => Some(e.clone()),
                    _ => None,
                },
                _ => match self.work.get(&ws) {
                    Some(Some(Err(e))) => Some(e.clone()),
                    _ => None,
                },
            };
            Some(panel(theme).child(caption(
                e.unwrap_or_else(|| "Asking the server\u{2026}".into()),
                theme,
            )))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(cards)
                .children(list),
        )
    }

    fn running_table(
        &mut self,
        ws: WorkspaceId,
        list: &RunningList,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let detached = detached_ids(list);
        let n = detached.len();
        let mut head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(div().flex_1().child(caption(idle_line(list), theme)));
        if n > 0 {
            head = head.child(
                small(
                    "run-end-detached",
                    &end_all_detached_label(n),
                    ButtonKind::Secondary,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.end_running(ws, detached.clone(), ended_detached_text(n), cx)
                })),
            );
        }
        let mut out = panel(theme).child(head);
        if list.sessions.is_empty() {
            return out.child(caption(RUNNING_EMPTY, theme).py(px(8.0)));
        }
        let snapshot = self.data.read(cx).snapshot(ws).cloned();
        let mut table = div()
            .flex()
            .flex_col()
            .min_w(px(TABLE_MIN_W))
            .child(header(&["Host", "Where", "Started", "Status"], theme));
        for (i, r) in list.sessions.iter().enumerate() {
            let name = snapshot
                .as_ref()
                .and_then(|s| s.hosts.iter().find(|h| h.id.0 == r.host))
                .map_or_else(|| format!("{}:{}", r.address, r.port), |h| h.name.clone());
            let known = snapshot
                .as_ref()
                .is_some_and(|s| s.hosts.iter().any(|h| h.id.0 == r.host));
            let (id, host) = (r.id, HostId(r.host));
            let end_name = name.clone();
            let attached = r.viewers > 0;
            let mut act = div()
                .flex()
                .flex_row()
                .justify_end()
                .gap(px(6.0))
                .w(px(ACT_W));
            if known && r.kind == Kind::Terminal {
                act = act.child(
                    small_i(("run-attach", i), "Attach", ButtonKind::Primary, theme).on_click(
                        cx.listener(move |_, _, window, cx| {
                            crate::server_sessions::AttachRequest::set(ws, host, id, cx);
                            window.dispatch_action(Box::new(crate::AttachServerSession), cx);
                        }),
                    ),
                );
            }
            act = act.child(
                small_i(("run-end", i), "End", ButtonKind::Secondary, theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.end_running(ws, vec![id], format!("Ended {end_name} session"), cx)
                    },
                )),
            );
            table = table.child(
                table_row(theme)
                    .child(
                        cell(HOST_W)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.0))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.0))
                            .child(where_text(r)),
                    )
                    .child(
                        cell(STARTED_W)
                            .text_color(theme.text_muted)
                            .child(started_text(r.started)),
                    )
                    .child(
                        cell(STATUS_W)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_color(if attached {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .child(div().size(px(7.0)).rounded_full().bg(if attached {
                                theme.success
                            } else {
                                theme.border
                            }))
                            .child(viewers_text(r.viewers)),
                    )
                    .child(act),
            );
        }
        out = out.child(
            div()
                .id(("run-table", ws.0.as_u128() as usize))
                .overflow_x_scroll()
                .child(table),
        );
        out
    }

    fn tunnels_table(
        &mut self,
        ws: WorkspaceId,
        w: &Work,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let rows: Vec<TunnelRow> = tunnel_rows(&self.places(ws, cx), &w.tunnels, |h| {
            self.host_name(ws, h, cx)
        });
        let filter = self.tunnels_filter(cx);
        let q = filter.read(cx).text().to_string();
        let head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(div().flex_1().child(caption(TUNNELS_NOTE, theme)))
            .child(div().w(px(200.0)).child(filter));
        let out = panel(theme).child(head);
        if rows.is_empty() {
            return out.child(caption(TUNNELS_EMPTY, theme).py(px(8.0)));
        }
        let mut table = div()
            .flex()
            .flex_col()
            .min_w(px(TABLE_MIN_W))
            .child(header(&["Host", "Address", "Status", "Tunnels"], theme));
        for (i, r) in filter_tunnels(&rows, &q).into_iter().enumerate() {
            let (host, name) = (r.host, r.name.clone());
            let live: Vec<_> = w
                .tunnels
                .tunnels
                .iter()
                .filter(|t| t.host == host)
                .cloned()
                .collect();
            let data = self.data.clone();
            let on_saved = self.refresher(ws, cx);
            let label = if r.orphan {
                "Remove\u{2026}"
            } else if r.tunnels == 0 {
                "Add tunnel\u{2026}"
            } else {
                "Tunnels\u{2026}"
            };
            let act = div().flex().flex_row().justify_end().w(px(ACT_W));
            let act = act.when(r.can_edit, |d| {
                d.child(
                    small_i(("host-tunnels", i), label, ButtonKind::Secondary, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let (data, on_saved, live, name) =
                                (data.clone(), on_saved.clone(), live.clone(), name.clone());
                            let view = cx.new(|cx| {
                                crate::server_tunnels::ServerTunnelsDialog::new(
                                    data, ws, host, name, live, on_saved, cx,
                                )
                            });
                            this.show(view, cx);
                        }),
                    ),
                )
            });
            let status = tunnel_label(&r).map(|(l, warn)| {
                pill(
                    l,
                    if warn {
                        theme.warning
                    } else {
                        theme.text_muted
                    },
                    theme,
                )
            });
            table = table.child(
                table_row(theme)
                    .child(
                        cell(HOST_W)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(r.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.0))
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(r.address.clone()),
                    )
                    .child(cell(STATUS_W).flex().flex_row().children(status))
                    .child(
                        cell(STARTED_W)
                            .text_color(theme.text_muted)
                            .child(tunnels_text(r.tunnels)),
                    )
                    .child(act),
            );
        }
        out.child(
            div()
                .id(("tunnels-table", ws.0.as_u128() as usize))
                .overflow_x_scroll()
                .child(table),
        )
    }

    fn scheduled_list(
        &mut self,
        ws: WorkspaceId,
        k: &Work,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let (new_btn, rows) = self.schedule_rows(ws, k, cx, theme);
        let mut out = panel(theme);
        if k.schedules.schedules.is_empty() {
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .py(px(6.0))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(SCHEDULED_EMPTY_TITLE),
                    )
                    .child(caption(SCHEDULED_EMPTY_BODY, theme)),
            );
        } else {
            out = out.child(rows);
        }
        out = out.child(div().flex().flex_row().child(new_btn));
        if self.places(ws, cx).iter().all(|p| p.snippets.is_empty()) {
            out = out.child(caption(SCHEDULED_NEEDS, theme));
        }
        out
    }

    /// The Tunnels filter, made the first time it shows.
    fn tunnels_filter(&mut self, cx: &mut Context<Self>) -> Entity<TextField> {
        if let Some(f) = &self.tunnels_filter {
            return f.clone();
        }
        let f = cx.new(|cx| TextField::new("", cx).placeholder("Filter"));
        self._subs
            .push(cx.subscribe(&f, |_, _, e: &TextFieldEvent, cx| {
                if matches!(e, TextFieldEvent::Changed) {
                    cx.notify();
                }
            }));
        self.tunnels_filter = Some(f.clone());
        f
    }
}

fn big(text: String) -> gpui::Div {
    div()
        .text_size(px(24.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(text)
}

fn running_card(l: &RunningList, theme: &Theme) -> gpui::Div {
    let n = l.sessions.len();
    let color = match fill(n, l.max_per_user) {
        Fill::Room => theme.success,
        Fill::Nearly => theme.warning,
        Fill::Full => theme.danger,
    };
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(big(n.to_string()))
        .child(caption(allowed_text(l), theme))
        .child(
            div()
                .mt(px(6.0))
                .h(px(6.0))
                .w_full()
                .rounded(px(3.0))
                .bg(theme.border)
                .child(
                    div()
                        .h_full()
                        .w(relative(fill_share(n, l.max_per_user)))
                        .rounded(px(3.0))
                        .bg(color),
                ),
        )
}

fn panel(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(14.0))
        .rounded(px(8.0))
        .bg(theme.bg_panel)
        .border_1()
        .border_color(theme.border)
}

fn cell(w: f32) -> gpui::Div {
    div()
        .w(px(w))
        .flex_shrink_0()
        .overflow_hidden()
        .whitespace_nowrap()
}

fn table_row(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(theme.border)
}

/// The header row: `cols` are Host, the flexible column, then two fixed
/// ones; the actions column has no title.
fn header(cols: &[&str; 4], theme: &Theme) -> gpui::Div {
    let label = |t: &str| {
        div()
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child(t.to_string())
    };
    table_row(theme)
        .py(px(6.0))
        .child(cell(HOST_W).child(label(cols[0])))
        .child(div().flex_1().min_w(px(120.0)).child(label(cols[1])))
        .child(
            cell(if cols[2] == "Status" {
                STATUS_W
            } else {
                STARTED_W
            })
            .child(label(cols[2])),
        )
        .child(
            cell(if cols[3] == "Tunnels" {
                STARTED_W
            } else {
                STATUS_W
            })
            .child(label(cols[3])),
        )
        .child(div().w(px(ACT_W)))
}
