// SPDX-License-Identifier: GPL-3.0-or-later
//! "Watch this network" (#30), from the Discovery tab's network bar: on or
//! off, how often to sweep and to scan ports, "trusted devices only",
//! notifications, and the network's timeline of changes.

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use opnterm_core::discovery_store::NetworkRow;
use opnterm_discovery::inventory::network_label;
use opnterm_discovery::watch::{FULL_HOURS, SWEEP_MINUTES, WatchEvent, WatchSettings};

use crate::dialogs::Dismissed;
use crate::network_watch::NetworkWatch;
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, checkbox, field, modal_footer, modal_panel,
};

/// Timeline lines shown.
const SHOWN_EVENTS: usize = 100;

pub struct WatchDialog {
    watch: Entity<NetworkWatch>,
    row: NetworkRow,
    settings: WatchSettings,
    timeline: Vec<WatchEvent>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for WatchDialog {}

impl Focusable for WatchDialog {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WatchDialog {
    pub fn new(watch: Entity<NetworkWatch>, row: NetworkRow, cx: &mut Context<Self>) -> Self {
        let (settings, timeline) = {
            let w = watch.read(cx);
            (w.settings(&row), w.timeline(&row))
        };
        WatchDialog {
            watch,
            row,
            settings,
            timeline,
            focus: cx.focus_handle(),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (row, s) = (self.row.clone(), self.settings.clone());
        self.watch.update(cx, |w, cx| w.set_settings(&row, s, cx));
        cx.emit(Dismissed);
    }
}

/// "10:40" today, else "8 Dec 10:40".
fn when(ms: i64) -> String {
    let Some(t) = chrono::DateTime::from_timestamp_millis(ms) else {
        return String::new();
    };
    let t = t.with_timezone(&chrono::Local);
    if t.date_naive() == chrono::Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%-d %b %H:%M").to_string()
    }
}

impl Render for WatchDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let chip = |id: (&'static str, usize), label: String, on: bool| {
            div()
                .id(id)
                .px(px(10.0))
                .h(px(26.0))
                .flex()
                .items_center()
                .rounded(px(13.0))
                .border_1()
                .cursor_pointer()
                .when(on, |d| {
                    d.bg(theme.accent_soft)
                        .border_color(theme.accent)
                        .text_color(theme.text)
                })
                .when(!on, |d| {
                    d.border_color(theme.border).text_color(theme.text_muted)
                })
                .child(label)
        };
        let mut sweeps = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, m) in SWEEP_MINUTES.into_iter().enumerate() {
            let label = if m == 60 {
                "1 hour".into()
            } else {
                format!("{m} min")
            };
            sweeps = sweeps.child(
                chip(("watch-sweep", i), label, self.settings.sweep_minutes == m).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.settings.sweep_minutes = m;
                        cx.notify();
                    }),
                ),
            );
        }
        let mut fulls = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, h) in FULL_HOURS.into_iter().enumerate() {
            let label = match h {
                0 => "Never".to_string(),
                1 => "1 hour".to_string(),
                h => format!("{h} hours"),
            };
            fulls = fulls.child(
                chip(("watch-full", i), label, self.settings.full_hours == h).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.settings.full_hours = h;
                        cx.notify();
                    }),
                ),
            );
        }
        let toggle =
            |id: &'static str, on: bool, label: &'static str| checkbox(id, on, true, label, &theme);
        let mut timeline = div()
            .id("watch-timeline")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .max_h(px(220.0))
            .overflow_y_scroll()
            .text_size(px(12.0));
        if self.timeline.is_empty() {
            timeline = timeline.child(
                div()
                    .text_color(theme.text_muted)
                    .child("Nothing yet. Changes the sweeps find are listed here."),
            );
        }
        for e in self.timeline.iter().take(SHOWN_EVENTS) {
            timeline = timeline.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(92.0))
                            .flex_shrink_0()
                            .text_color(theme.text_muted)
                            .child(when(e.at)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(e.alert, |d| d.text_color(theme.warning))
                            .child(e.text()),
                    ),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(format!("Watch {}", network_label(&self.row))),
            )
            .child(caption(
                "While OpnTerm is open and this computer is on this network (known by its \
                 router), it is checked for new devices, devices that went offline and \
                 newly opened ports. Nothing is swept on any other network."
                    .to_string(),
                &theme,
            ))
            .child(
                toggle("watch-on", self.settings.on, "Watch this network").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.settings.on = !this.settings.on;
                        cx.notify();
                    },
                )),
            )
            .child(field("Check for devices every", sweeps, &theme))
            .child(field("Scan ports every", fulls, &theme))
            .child(
                toggle(
                    "watch-trusted",
                    self.settings.trusted_only,
                    "Trusted devices only: alert for every device not marked known",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings.trusted_only = !this.settings.trusted_only;
                    cx.notify();
                })),
            )
            .child(
                toggle(
                    "watch-notify",
                    self.settings.notify,
                    "Show system notifications (alerts are in the Dashboard either way)",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings.notify = !this.settings.notify;
                    cx.notify();
                })),
            )
            .child(caption(
                format!(
                    "{} marked known. Mark a device known from its menu in the table or from \
                     the Dashboard; a known device alerts when it goes offline.",
                    match self.settings.known.len() {
                        1 => "1 device".to_string(),
                        n => format!("{n} devices"),
                    }
                ),
                &theme,
            ))
            .child(field("Timeline", timeline, &theme));
        backdrop().child(
            modal_panel(560.0, &theme)
                .track_focus(&self.focus)
                .child(body)
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button(
                                "cancel",
                                s.get("cancel", false).to_string(),
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .child(
                            button(
                                "save",
                                s.get("save", false).to_string(),
                                ButtonKind::Primary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}
