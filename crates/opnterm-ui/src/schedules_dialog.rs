// SPDX-License-Identifier: GPL-3.0-or-later
//! A scheduled snippet the server runs, and its runs.

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::*, px,
};
use opnterm_core::ids::{SnippetId, WorkspaceId};
use opnterm_core::server_work::Place;
use opnterm_proto::level2::{RunList, Schedule, ScheduleRequest, Scheduled};
use opnterm_state::{AppData, ago_text};
use uuid::Uuid;

use crate::dialogs::Dismissed;
use crate::server_sessions::session_call;
use crate::server_tunnels::{OnSaved, interrupted, local_offset_minutes, not_signed_in, title};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, dropdown, error_text, field,
    modal_footer, modal_panel,
};

// ----- A scheduled snippet -----

/// The list that is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Hosts,
    Snippets,
}

/// The place and snippet a schedule starts with: its own while they are
/// there, or the first of a new one.
pub fn starts_with(
    places: &[Place],
    existing: Option<&Scheduled>,
) -> (Option<usize>, Option<SnippetId>) {
    match existing {
        None => {
            let first = places.iter().position(|p| !p.snippets.is_empty());
            (first, first.map(|i| places[i].snippets[0].0))
        }
        Some(s) => {
            let place = places.iter().position(|p| p.host.0 == s.host);
            let own = s.snippet.map(SnippetId);
            (place, own.filter(|id| offered(places, place, *id)))
        }
    }
}

fn offered(places: &[Place], place: Option<usize>, id: SnippetId) -> bool {
    place.is_some_and(|i| places[i].snippets.iter().any(|(s, _)| *s == id))
}

pub struct ScheduleDialog {
    data: Entity<AppData>,
    ws: WorkspaceId,
    existing: Option<Uuid>,
    /// Where it can run, and what.
    places: Vec<Place>,
    /// The chosen place, in `places`; none: its host was deleted.
    place: Option<usize>,
    snippet: Option<SnippetId>,
    open: Option<List>,
    when: Entity<TextField>,
    enabled: bool,
    /// What it ran, when its snippet was not found.
    old_commands: Option<String>,
    error: Option<String>,
    saving: bool,
    on_saved: OnSaved,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ScheduleDialog {}

impl Focusable for ScheduleDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.when.focus_handle(cx)
    }
}

impl ScheduleDialog {
    pub fn new(
        data: Entity<AppData>,
        ws: WorkspaceId,
        existing: Option<Scheduled>,
        places: Vec<Place>,
        on_saved: OnSaved,
        cx: &mut Context<Self>,
    ) -> Self {
        let e = existing.as_ref();
        let when_text = e.map_or_else(|| "every 1h".to_string(), |s| s.schedule.text());
        let when = cx.new(|cx| {
            TextField::new(&when_text, cx)
                .mono()
                .placeholder("every 30m, every 2h or daily 03:30")
        });
        let subs = vec![cx.subscribe(&when, |this: &mut Self, _, e, cx| match e {
            TextFieldEvent::Submit => this.save(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => cx.notify(),
        })];
        let (place, snippet) = starts_with(&places, e);
        ScheduleDialog {
            data,
            ws,
            existing: e.map(|s| s.id),
            places,
            place,
            snippet,
            open: None,
            when,
            // One the server turned off is put right to turn it on again.
            enabled: e.is_none_or(|s| s.enabled || s.off_reason.is_some()),
            old_commands: e.and_then(|s| s.old_commands()).map(str::to_string),
            error: None,
            saving: false,
            on_saved,
            _subs: subs,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let when = self.when.read(cx).text().to_string();
        let checked = (|| {
            let place = self.place.ok_or("Choose a host.")?;
            let snippet = self.snippet.ok_or("Choose a snippet.")?;
            let schedule = Schedule::parse(&when, local_offset_minutes())?;
            Ok::<_, String>(ScheduleRequest {
                host: self.places[place].host.0,
                snippet: snippet.0,
                schedule,
                enabled: self.enabled,
            })
        })();
        let req = match checked {
            Ok(r) => r,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let existing = self.existing;
        let Some(rx) = session_call(&self.data, self.ws, cx, move |client, shared| async move {
            match existing {
                Some(id) => {
                    opnterm_sync::hub_work::update_schedule(&client, &shared, id, &req).await
                }
                None => opnterm_sync::hub_work::add_schedule(&client, &shared, &req).await,
            }
        }) else {
            self.error = Some(not_signed_in());
            cx.notify();
            return;
        };
        self.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match r {
                    Ok(_) => {
                        (this.on_saved)(cx);
                        cx.emit(Dismissed);
                    }
                    Err(e) => {
                        this.error = Some(e.user_message());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

impl ScheduleDialog {
    fn toggle(&mut self, list: List, cx: &mut Context<Self>) {
        self.open = (self.open != Some(list)).then_some(list);
        cx.notify();
    }

    fn closer(&self, cx: &mut Context<Self>) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity();
        move |_, cx| {
            this.update(cx, |this, cx| {
                this.open = None;
                cx.notify();
            })
        }
    }

    fn host_list(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let items = self
            .places
            .iter()
            .enumerate()
            .map(|(i, p)| {
                DropdownItem::new(
                    p.name.clone(),
                    self.place == Some(i),
                    cx.listener(move |this, _, _, cx| {
                        this.place = Some(i);
                        // The snippet stays when it can run there too.
                        let own = this.snippet;
                        this.snippet = own.filter(|id| offered(&this.places, Some(i), *id));
                        this.open = None;
                        cx.notify();
                    }),
                )
            })
            .collect();
        let value = self
            .place
            .map_or_else(|| "Choose a host".into(), |i| self.places[i].name.clone());
        dropdown(
            "sched-host",
            value,
            self.open == Some(List::Hosts),
            true,
            items,
            cx.listener(|this, _, _, cx| this.toggle(List::Hosts, cx)),
            self.closer(cx),
            theme,
        )
    }

    fn snippet_list(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let all = self.place.map_or(&[][..], |i| &self.places[i].snippets[..]);
        let name = |id: SnippetId| all.iter().find(|(s, _)| *s == id).map(|(_, n)| n.clone());
        let value = match self.snippet.and_then(name) {
            Some(n) => n,
            None if all.is_empty() && self.place.is_some() => "No snippet can run here".into(),
            None => "Choose a snippet".into(),
        };
        let items = all
            .iter()
            .map(|(id, n)| {
                let id = *id;
                DropdownItem::new(
                    n.clone(),
                    self.snippet == Some(id),
                    cx.listener(move |this, _, _, cx| {
                        this.snippet = Some(id);
                        this.open = None;
                        cx.notify();
                    }),
                )
            })
            .collect();
        dropdown(
            "sched-snippet",
            value,
            self.open == Some(List::Snippets),
            !all.is_empty(),
            items,
            cx.listener(|this, _, _, cx| this.toggle(List::Snippets, cx)),
            self.closer(cx),
            theme,
        )
    }
}

impl Render for ScheduleDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let hosts = self.host_list(&theme, cx);
        let snippets = self.snippet_list(&theme, cx);
        let when = Schedule::parse(self.when.read(cx).text(), local_offset_minutes());
        backdrop().child(
            modal_panel(560.0, &theme)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(title(if self.existing.is_some() {
                            "Edit scheduled snippet"
                        } else {
                            "New scheduled snippet"
                        }))
                        .child(field("Runs on", hosts, &theme))
                        .child(field("Snippet", snippets, &theme))
                        .children(self.old_commands.clone().map(|old| {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(caption(opnterm_proto::level2::OLD_COMMANDS, &theme))
                                .child(
                                    div()
                                        .id("old-commands")
                                        .max_h(px(120.0))
                                        .overflow_y_scroll()
                                        .p(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(theme.bg_input)
                                        .font_family(theme.mono_font.clone())
                                        .text_size(px(12.0))
                                        .child(old),
                                )
                        }))
                        .child(field("When", self.when.clone(), &theme))
                        .child(caption(
                            match &when {
                                Ok(s) => format!(
                                    "Runs {} on the server, as one command with no terminal, \
                                     stopped after 5 minutes. The last 20 runs (7 days) are \
                                     kept, with the end of their output, encrypted.",
                                    s.describe(local_offset_minutes())
                                ),
                                Err(e) => e.clone(),
                            },
                            &theme,
                        ))
                        .child(
                            checkbox("sched-on", self.enabled, true, "Enabled", &theme).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.enabled = !this.enabled;
                                    cx.notify();
                                }),
                            ),
                        )
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button("cancel", "Cancel", ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .child(
                            button(
                                "save",
                                if self.saving {
                                    "Saving\u{2026}"
                                } else {
                                    "Save"
                                },
                                ButtonKind::Primary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}

// ----- Runs of a scheduled snippet -----

pub struct RunsDialog {
    data: Entity<AppData>,
    ws: WorkspaceId,
    id: Uuid,
    name: String,
    runs: Option<Result<RunList, String>>,
    /// The run whose output is shown.
    open: usize,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for RunsDialog {}

impl Focusable for RunsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RunsDialog {
    pub fn new(
        data: Entity<AppData>,
        ws: WorkspaceId,
        id: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut d = RunsDialog {
            data,
            ws,
            id,
            name,
            runs: None,
            open: 0,
            focus: cx.focus_handle(),
        };
        d.load(cx);
        d
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let id = self.id;
        let Some(rx) = session_call(&self.data, self.ws, cx, move |client, shared| async move {
            opnterm_sync::hub_work::schedule_runs(&client, &shared, id).await
        }) else {
            self.runs = Some(Err(not_signed_in()));
            cx.notify();
            return;
        };
        self.runs = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.runs = Some(r.map_err(|e| e.user_message()));
                this.open = 0;
                cx.notify();
            });
        })
        .detach();
    }
}

/// "exit 0 · 3 min ago · 1.2 s", "failed: why · 3 min ago".
pub fn run_text(r: &opnterm_proto::level2::RunSummary, now: i64) -> String {
    let how = match (&r.error, r.exit) {
        (Some(e), _) => format!("failed: {e}"),
        (None, Some(n)) => format!("exit {n}"),
        (None, None) => "ended".to_string(),
    };
    format!(
        "{how} \u{b7} {} \u{b7} {:.1} s",
        ago_text(now, r.at),
        r.duration_ms as f64 / 1000.0
    )
}

impl Render for RunsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let now = chrono::Utc::now().timestamp();
        let body: gpui::AnyElement = match &self.runs {
            None => caption("Loading\u{2026}", &theme).into_any_element(),
            Some(Err(e)) => error_text(e.clone(), &theme).into_any_element(),
            Some(Ok(l)) if l.runs.is_empty() => {
                caption("It has not run yet.", &theme).into_any_element()
            }
            Some(Ok(l)) => {
                let mut list = div().flex().flex_col().gap(px(4.0));
                for (i, r) in l.runs.iter().enumerate() {
                    let on = i == self.open;
                    list = list.child(
                        div()
                            .id(("run", i))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .when(on, |d| d.bg(theme.accent_soft))
                            .child(run_text(&r.summary, now))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open = i;
                                cx.notify();
                            })),
                    );
                }
                let shown = l.runs.get(self.open);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("runs-list")
                            .max_h(px(160.0))
                            .overflow_y_scroll()
                            .child(list),
                    )
                    .children(shown.map(|r| {
                        let text = if r.output.is_empty() {
                            "(no output)".to_string()
                        } else if r.truncated {
                            format!("\u{2026} (earlier output not kept)\n{}", r.output)
                        } else {
                            r.output.clone()
                        };
                        div()
                            .id("run-output")
                            .max_h(px(300.0))
                            .overflow_y_scroll()
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .bg(theme.bg_input)
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.0))
                            .whitespace_normal()
                            .children(
                                text.lines()
                                    .map(|l| div().child(l.to_string()))
                                    .collect::<Vec<_>>(),
                            )
                    }))
                    .into_any_element()
            }
        };
        backdrop().child(
            modal_panel(680.0, &theme)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(title(format!("Runs of {}", self.name)))
                        .child(body),
                )
                .child(
                    modal_footer(&theme)
                        .child(
                            button("refresh", "Refresh", ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                        )
                        .child(div().flex_1())
                        .child(
                            button("close", "Close", ButtonKind::Primary, &theme)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::HostId;

    #[test]
    fn a_schedule_starts_with_what_is_still_there() {
        let (up, df) = (SnippetId::new(), SnippetId::new());
        let place = |name: &str, snippets: Vec<(SnippetId, String)>| Place {
            host: HostId::new(),
            name: name.into(),
            address: String::new(),
            can_edit: true,
            snippets,
        };
        let all = [
            place("bare", vec![]),
            place("web", vec![(up, "Up".into()), (df, "Disk".into())]),
        ];
        assert_eq!(starts_with(&all, None), (Some(1), Some(up)));
        assert_eq!(starts_with(&[], None), (None, None));
        let of = |host: Uuid, snippet: Option<Uuid>| Scheduled {
            id: Uuid::new_v4(),
            host,
            snippet,
            name: "Disk".into(),
            body: String::new(),
            schedule: Schedule::Interval { minutes: 60 },
            enabled: false,
            next_run: None,
            last: None,
            off_reason: None,
        };
        let web = all[1].host.0;
        assert_eq!(
            starts_with(&all, Some(&of(web, Some(df.0)))),
            (Some(1), Some(df))
        );
        // A deleted snippet or host is picked again, never swapped for
        // another.
        assert_eq!(
            starts_with(&all, Some(&of(web, Some(Uuid::new_v4())))),
            (Some(1), None)
        );
        assert_eq!(starts_with(&all, Some(&of(web, None))), (Some(1), None));
        assert_eq!(
            starts_with(&all, Some(&of(Uuid::new_v4(), Some(df.0)))),
            (None, None)
        );
    }
}
