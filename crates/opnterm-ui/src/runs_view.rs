// SPDX-License-Identifier: GPL-3.0-or-later
//! The Runs tab (#19): the scripts run from this computer, newest first.
//! For the picked run, each host's state and how long it took, the picked
//! host's output (live while it runs), Cancel, "Show files" (the folder a
//! device script's files went in), Run again… and Delete.

use std::collections::HashMap;

use gpui::{
    AppContext, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use opnterm_core::run_history::{RunEntry, duration_text};
use opnterm_state::AppData;
use uuid::Uuid;

use crate::modal::ModalLayer;
use crate::run_dialog::RunDialog;
use crate::runs::{self, ScriptRuns};
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, caption};

pub struct RunsView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    picked: Option<Uuid>,
    /// The host shown, by run.
    host: HashMap<Uuid, usize>,
    _sub: gpui::Subscription,
}

fn tone(t: &str, theme: &Theme) -> Hsla {
    match t {
        "ok" => theme.success,
        "bad" => theme.danger,
        "busy" => theme.accent,
        _ => theme.text_muted,
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// "14:05" today, else "8 Dec 14:05".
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

impl RunsView {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe_global::<ScriptRuns>(|_, cx| cx.notify());
        RunsView {
            data,
            modals,
            picked: None,
            host: HashMap::new(),
            _sub: sub,
        }
    }

    fn runs(cx: &gpui::App) -> Vec<RunEntry> {
        cx.try_global::<ScriptRuns>()
            .map(|r| r.runs().to_vec())
            .unwrap_or_default()
    }

    /// "Run again…": the run dialog with the same script and hosts.
    fn again(&mut self, run: &RunEntry, cx: &mut Context<Self>) {
        let Some(ws) = run.workspace else { return };
        let hosts = run.targets.iter().filter_map(|t| t.host).collect();
        let (data, script) = (self.data.clone(), run.script);
        let view = cx.new(|cx| RunDialog::new(data, ws, script, hosts, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn list(
        &self,
        all: &[RunEntry],
        picked: Option<Uuid>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut list = div()
            .id("runs-list")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .px(px(8.0))
            .overflow_y_scroll();
        if all.is_empty() {
            list = list.child(div().p(px(6.0)).child(caption(
                "No runs yet. Run a script from the Scripts tab (Run on\u{2026}) or from a \
                 host's or folder's menu.",
                theme,
            )));
        }
        for (i, r) in all.iter().enumerate() {
            let id = r.id;
            let on = picked == Some(id);
            let outcome = r.outcome();
            list = list.child(
                div()
                    .id(("run-row", i))
                    .flex()
                    .flex_col()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.accent_soft))
                    .when(!on, |d| d.hover(|h| h.bg(theme.bg_input)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(r.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .text_color(tone(outcome.tone(), theme))
                                    .child(outcome.label()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(format!("{} \u{b7} {}", when(r.started_ms), r.counts_text())),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picked = Some(id);
                        cx.notify();
                    })),
            );
        }
        list
    }

    fn detail(&self, run: &RunEntry, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = run.id;
        let now = now_ms();
        let live = cx.try_global::<ScriptRuns>().is_some_and(|r| r.is_live(id));
        let files_dir = cx
            .try_global::<ScriptRuns>()
            .and_then(|r| r.out_dir(id).map(|p| p.to_path_buf()));
        let shown = self
            .host
            .get(&id)
            .copied()
            .filter(|i| *i < run.targets.len())
            .unwrap_or(0);
        let outcome = run.outcome();
        let took = run
            .ended_ms
            .map(|e| format!(" \u{b7} {}", duration_text(e - run.started_ms)))
            .unwrap_or_default();
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(run.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{} \u{b7} {}{} \u{b7} {}",
                                when(run.started_ms),
                                run.detail,
                                took,
                                run.counts_text()
                            )),
                    ),
            )
            .child(
                div()
                    .text_color(tone(outcome.tone(), theme))
                    .child(outcome.label()),
            );
        if live {
            bar = bar.child(
                button("run-cancel", "Cancel", ButtonKind::Danger, theme)
                    .h(px(28.0))
                    .on_click(cx.listener(move |_, _, _, cx| runs::cancel(id, cx))),
            );
        }
        if let Some(dir) = files_dir.filter(|d| d.exists()) {
            bar = bar.child(
                button("run-files", "Show files", ButtonKind::Secondary, theme)
                    .h(px(28.0))
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&dir))),
            );
        }
        if run.workspace.is_some() && run.script.is_some() {
            let again = run.clone();
            bar = bar.child(
                button(
                    "run-again",
                    "Run again\u{2026}",
                    ButtonKind::Secondary,
                    theme,
                )
                .h(px(28.0))
                .on_click(cx.listener(move |this, _, _, cx| this.again(&again, cx))),
            );
        }
        if !live {
            bar = bar.child(
                button("run-delete", "Delete", ButtonKind::Secondary, theme)
                    .h(px(28.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        runs::delete(id, cx);
                        this.picked = None;
                        cx.notify();
                    })),
            );
        }
        let mut hosts = div()
            .id("run-hosts")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .max_h(px(220.0))
            .overflow_y_scroll();
        for (i, t) in run.targets.iter().enumerate() {
            let on = i == shown;
            hosts = hosts.child(
                div()
                    .id(("run-target", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.accent_soft))
                    .when(!on, |d| d.hover(|h| h.bg(theme.bg_input)))
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded(px(4.0))
                            .flex_shrink_0()
                            .bg(tone(t.state.tone(), theme)),
                    )
                    .child(
                        div()
                            .w(px(200.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(t.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(t.summary(now)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.host.insert(id, i);
                        cx.notify();
                    })),
            );
        }
        let log = run
            .targets
            .get(shown)
            .map(|t| {
                if t.log.is_empty() {
                    match t.state.over() {
                        true => "No output.".to_string(),
                        false => "Waiting for output\u{2026}".to_string(),
                    }
                } else {
                    t.log.clone()
                }
            })
            .unwrap_or_default();
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(14.0))
            .child(bar)
            .child(hosts)
            .child(
                div()
                    .id(SharedString::from(format!("run-log-{id}-{shown}")))
                    .flex_1()
                    .min_h(px(120.0))
                    .p(px(8.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_input)
                    .overflow_y_scroll()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.0))
                    .child(log),
            )
            .into_any_element()
    }
}

impl Render for RunsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let all = Self::runs(cx);
        let picked = self
            .picked
            .filter(|p| all.iter().any(|r| r.id == *p))
            .or_else(|| all.first().map(|r| r.id));
        let has_old = all.iter().any(|r| {
            !cx.try_global::<ScriptRuns>()
                .is_some_and(|g| g.is_live(r.id))
        });
        let mut head = div().flex().flex_row().items_center().px(px(14.0)).child(
            div()
                .flex_1()
                .child(crate::chrome::section_header("Runs", &theme)),
        );
        if has_old {
            head = head.child(
                button("runs-clear", "Clear", ButtonKind::Secondary, &theme)
                    .h(px(24.0))
                    .on_click(cx.listener(|_, _, _, cx| runs::clear(cx))),
            );
        }
        let left = div()
            .w(px(300.0))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.0))
            .pt(px(12.0))
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.bg_sidebar)
            .child(head)
            .child(self.list(&all, picked, &theme, cx).flex_1().min_h_0());
        let right = match picked.and_then(|p| all.iter().find(|r| r.id == p)) {
            Some(run) => self.detail(run, &theme, cx),
            None => div()
                .flex_1()
                .p(px(16.0))
                .child(caption(
                    "Each run's hosts and their output show here.",
                    &theme,
                ))
                .into_any_element(),
        };
        div()
            .id("runs-tab")
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .child(left)
            .child(right)
    }
}
