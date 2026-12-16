// SPDX-License-Identifier: GPL-3.0-or-later
//! The Services tool of an SSH host (#107), with three sub-tabs: Services,
//! Scheduled jobs (`jobs`, mockup `ToolScheduledJobs`) and Journal (the
//! whole system journal). Services: its systemd services with their
//! state and boot setting, filtered and searched, failed and pinned ones
//! first; Start, Stop, Restart, Reload, Enable and Disable (Stop and
//! Disable ask first; root through the host's sudo password); and a
//! service's status, journal (follow live, search, time range) and unit
//! file. Commands run over the host's SSH connection through
//! [`RemoteTmux`] (the same runner as the tmux tab), built and read by
//! `opnterm_core::services`.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::*, px,
};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::run_history::{Again, RunEntry, RunKind};
use opnterm_core::services::{
    LogQuery, NO_SYSTEMD_STATUS, NO_SYSTEMD_TEXT, Service, ServiceAction, ServiceDetail,
    ServiceFilter, ServiceState, action_command, action_error, detail_command, detail_rows,
    journal_command, list_command, logs_command, parse_detail, parse_logs, parse_services,
    search_logs, shown_services, toggle_pin, unit_file_command,
};
use opnterm_state::AppData;

use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::tmux_view::RemoteTmux;
use crate::widgets::{ButtonKind, button, caption, disabled, error_text, segment, segments};

mod jobs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServicesEvent {
    /// Sign in again after a failure.
    Reconnect,
    /// Open the folder `path` of the host in its Files tool (a cron.d file
    /// or a timer unit is edited there).
    OpenInFiles(String),
}

/// How often the list refreshes.
const LIST_EVERY: Duration = Duration::from_secs(10);
/// How often new log lines are fetched while following.
const FOLLOW_EVERY: Duration = Duration::from_secs(2);
/// Log lines kept while following.
const KEEP_LINES: usize = 5000;
/// The log line counts offered.
const LINE_CHOICES: [u32; 4] = [100, 200, 500, 1000];

enum State {
    Connecting,
    Failed(String),
    NoSystemd,
    Ready,
}

/// The sub-tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SvcTab {
    Services,
    Jobs,
    Journal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Status,
    Logs,
    UnitFile,
}

pub struct ServicesView {
    tab: SvcTab,
    jobs: jobs::JobsState,
    host_name: String,
    data: Entity<AppData>,
    workspace: WorkspaceId,
    host: HostId,
    modals: Entity<ModalLayer>,
    remote: Option<Rc<dyn RemoteTmux>>,
    state: State,
    services: Vec<Service>,
    filter: ServiceFilter,
    search: Entity<TextField>,
    selected: Option<String>,
    pane: Pane,
    detail: Option<ServiceDetail>,
    logs: Vec<String>,
    cursor: Option<String>,
    partial: bool,
    follow: bool,
    lines: u32,
    log_search: Entity<TextField>,
    since: Entity<TextField>,
    until: Entity<TextField>,
    unit_file: Option<String>,
    note: Option<(String, bool)>,
    listing: bool,
    acting: bool,
    /// Run again (#108): the unit and action, done once listed.
    pending: Option<(String, ServiceAction)>,
    _poll: Task<()>,
    _follow: Task<()>,
    _subs: Vec<gpui::Subscription>,
}

impl EventEmitter<ServicesEvent> for ServicesView {}

impl ServicesView {
    pub fn new(
        host_name: String,
        data: Entity<AppData>,
        workspace: WorkspaceId,
        host: HostId,
        modals: Entity<ModalLayer>,
        cx: &mut Context<Self>,
    ) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIST_EVERY).await;
                let alive = this.update(cx, |v, cx| {
                    v.refresh(cx);
                    v.jobs_poll(cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let follow = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FOLLOW_EVERY).await;
                if this.update(cx, |v, cx| v.follow_tick(cx)).is_err() {
                    break;
                }
            }
        });
        let search = cx.new(|cx| TextField::new("", cx).placeholder("Search services"));
        let log_search = cx.new(|cx| TextField::new("", cx).placeholder("Search the log"));
        let since = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("Since: 2026-12-08 10:00, -1h, today")
        });
        let until = cx.new(|cx| TextField::new("", cx).mono().placeholder("Until"));
        let subs = vec![
            cx.subscribe(&search, |_, _, e: &TextFieldEvent, cx| {
                if matches!(e, TextFieldEvent::Changed) {
                    cx.notify()
                }
            }),
            cx.subscribe(&log_search, |_, _, e: &TextFieldEvent, cx| {
                if matches!(e, TextFieldEvent::Changed) {
                    cx.notify()
                }
            }),
            cx.subscribe(&since, |this: &mut Self, _, e: &TextFieldEvent, cx| {
                if matches!(e, TextFieldEvent::Submit) {
                    this.load_logs(cx)
                }
            }),
            cx.subscribe(&until, |this: &mut Self, _, e: &TextFieldEvent, cx| {
                if matches!(e, TextFieldEvent::Submit) {
                    this.load_logs(cx)
                }
            }),
        ];
        let jobs = jobs::JobsState::new(cx);
        let jobs_sub = cx.subscribe(&jobs.search, |_, _, e: &TextFieldEvent, cx| {
            if matches!(e, TextFieldEvent::Changed) {
                cx.notify()
            }
        });
        let mut subs = subs;
        subs.push(jobs_sub);
        ServicesView {
            tab: SvcTab::Services,
            jobs,
            host_name,
            data,
            workspace,
            host,
            modals,
            remote: None,
            state: State::Connecting,
            services: Vec::new(),
            filter: ServiceFilter::All,
            search,
            selected: None,
            pane: Pane::Status,
            detail: None,
            logs: Vec::new(),
            cursor: None,
            partial: false,
            follow: false,
            lines: opnterm_core::services::DEFAULT_LOG_LINES,
            log_search,
            since,
            until,
            unit_file: None,
            note: None,
            listing: false,
            acting: false,
            pending: None,
            _poll: poll,
            _follow: follow,
            _subs: subs,
        }
    }

    /// Signed in: list the services.
    pub fn connected(&mut self, remote: Rc<dyn RemoteTmux>, cx: &mut Context<Self>) {
        self.remote = Some(remote);
        self.state = State::Ready;
        self.refresh(cx);
        if self.tab == SvcTab::Jobs {
            self.jobs_load(cx);
        } else if self.tab == SvcTab::Journal {
            self.load_logs(cx);
        }
        cx.notify();
    }

    pub fn failed(&mut self, reason: String, cx: &mut Context<Self>) {
        self.remote = None;
        self.state = State::Failed(reason);
        cx.notify();
    }

    /// Closes the connection (the tab is closing).
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.remote.take() {
            r.close(cx);
        }
    }

    fn run(
        &self,
        command: String,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(String, Option<u32>), String>, &mut Context<Self>)
        + 'static,
    ) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let this = cx.weak_entity();
        remote.run(
            command,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| then(v, r, cx));
            }),
        );
    }

    /// The host's sudo password and pinned services, as saved now.
    fn host_bits(&self, cx: &gpui::App) -> (Option<String>, Vec<String>) {
        self.data
            .read(cx)
            .snapshot(self.workspace)
            .and_then(|s| {
                let h = s.hosts.iter().find(|h| h.id == self.host)?;
                Some((
                    opnterm_core::inherit::sudo_password_in(h, &s.folders)
                        .map(|p| p.expose().to_string()),
                    h.settings.about.pinned_services.clone(),
                ))
            })
            .unwrap_or_default()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.listing || self.remote.is_none() || matches!(self.state, State::Failed(_)) {
            return;
        }
        self.listing = true;
        self.run(list_command(), cx, |v, r, cx| {
            v.listing = false;
            match r {
                Ok((_, Some(NO_SYSTEMD_STATUS))) => v.state = State::NoSystemd,
                Ok((text, _)) => {
                    v.state = State::Ready;
                    v.services = parse_services(&text);
                    if v.selected.is_none() && v.tab == SvcTab::Services {
                        let first = shown_services(&v.services, v.filter, "", &v.host_bits(cx).1)
                            .first()
                            .map(|s| s.unit.clone());
                        if let Some(u) = first {
                            v.select(u, cx);
                        }
                    }
                    if let Some((unit, action)) = v.pending.take() {
                        v.do_again(unit, action, cx);
                    }
                }
                Err(e) => {
                    v.remote = None;
                    v.state = State::Failed(e);
                }
            }
            cx.notify();
        });
    }

    /// Run again from the run history (#108), already confirmed: done as
    /// soon as the services are listed (now, if they are).
    pub fn queue_again(&mut self, unit: String, action: ServiceAction, cx: &mut Context<Self>) {
        let ready = matches!(self.state, State::Ready) && !self.listing && self.remote.is_some();
        if ready {
            self.do_again(unit, action, cx);
        } else {
            self.pending = Some((unit, action));
        }
        cx.notify();
    }

    fn do_again(&mut self, unit: String, action: ServiceAction, cx: &mut Context<Self>) {
        if !self.services.iter().any(|s| s.unit == unit) {
            self.note = Some((format!("No service {unit} on this host."), true));
            return;
        }
        self.select(unit, cx);
        self.act(action, cx);
    }

    fn selected_service(&self) -> Option<&Service> {
        let u = self.selected.as_ref()?;
        self.services.iter().find(|s| &s.unit == u)
    }

    fn select(&mut self, unit: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&unit) {
            return;
        }
        self.selected = Some(unit);
        self.detail = None;
        self.logs.clear();
        self.cursor = None;
        self.partial = false;
        self.follow = false;
        self.unit_file = None;
        self.note = None;
        self.load_pane(cx);
        cx.notify();
    }

    fn load_pane(&mut self, cx: &mut Context<Self>) {
        match self.pane {
            Pane::Status => self.load_detail(cx),
            Pane::Logs => self.load_logs(cx),
            Pane::UnitFile => self.load_unit_file(cx),
        }
    }

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(cmd) = self.selected.as_deref().and_then(detail_command) else {
            return;
        };
        let unit = self.selected.clone();
        self.run(cmd, cx, move |v, r, cx| {
            if v.selected == unit
                && let Ok((text, _)) = r
            {
                v.detail = Some(parse_detail(&text));
                cx.notify();
            }
        });
    }

    fn log_query(&self, after: Option<String>, cx: &gpui::App) -> LogQuery {
        let text = |f: &Entity<TextField>| {
            Some(f.read(cx).text().trim().to_string()).filter(|t| !t.is_empty())
        };
        LogQuery {
            lines: self.lines,
            since: text(&self.since),
            until: text(&self.until),
            after,
            // Every line, when the user may not read the system journal.
            password: self.host_bits(cx).0.filter(|_| self.partial),
        }
    }

    /// Whether the log being read is still the one on screen: the whole
    /// journal (Journal tab) or `unit`'s.
    fn log_is(&self, journal: bool, unit: &str) -> bool {
        if journal {
            self.tab == SvcTab::Journal
        } else {
            self.tab != SvcTab::Journal && self.selected.as_deref() == Some(unit)
        }
    }

    fn load_logs(&mut self, cx: &mut Context<Self>) {
        let journal = self.tab == SvcTab::Journal;
        let unit = if journal {
            String::new()
        } else {
            let Some(unit) = self.selected.clone() else {
                return;
            };
            unit
        };
        let query = self.log_query(None, cx);
        let cmd = if journal {
            journal_command(&query)
        } else {
            logs_command(&unit, &query)
        };
        let Some(cmd) = cmd else {
            self.note = Some((
                "That time is not one journalctl reads: try 2026-12-08 10:00, -1h or today.".into(),
                true,
            ));
            cx.notify();
            return;
        };
        let had_password = self.partial && self.host_bits(cx).0.is_some();
        self.run(cmd, cx, move |v, r, cx| {
            if !v.log_is(journal, &unit) {
                return;
            }
            match r {
                Ok((text, _)) => {
                    let logs = parse_logs(&text);
                    v.logs = logs.lines;
                    v.cursor = logs.cursor;
                    // Partly hidden: ask again through sudo, once, if a
                    // password is saved.
                    if logs.partial && !v.partial {
                        v.partial = true;
                        if !had_password && v.host_bits(cx).0.is_some() {
                            v.load_logs(cx);
                        }
                    }
                }
                Err(e) => v.note = Some((e, true)),
            }
            cx.notify();
        });
    }

    fn follow_tick(&mut self, cx: &mut Context<Self>) {
        let journal = self.tab == SvcTab::Journal;
        let showing = match self.tab {
            SvcTab::Journal => true,
            SvcTab::Services => self.pane == Pane::Logs,
            SvcTab::Jobs => false,
        };
        if !self.follow || !showing || self.acting {
            return;
        }
        let Some(cursor) = self.cursor.clone() else {
            return;
        };
        let unit = if journal {
            String::new()
        } else {
            let Some(unit) = self.selected.clone() else {
                return;
            };
            unit
        };
        let query = self.log_query(Some(cursor), cx);
        let cmd = if journal {
            journal_command(&query)
        } else {
            logs_command(&unit, &query)
        };
        let Some(cmd) = cmd else {
            return;
        };
        self.acting = true;
        self.run(cmd, cx, move |v, r, cx| {
            v.acting = false;
            if !v.log_is(journal, &unit) {
                return;
            }
            if let Ok((text, _)) = r {
                let logs = parse_logs(&text);
                if !logs.lines.is_empty() {
                    v.logs.extend(logs.lines);
                    let extra = v.logs.len().saturating_sub(KEEP_LINES);
                    v.logs.drain(..extra);
                    cx.notify();
                }
                if logs.cursor.is_some() {
                    v.cursor = logs.cursor;
                }
            }
        });
    }

    fn load_unit_file(&mut self, cx: &mut Context<Self>) {
        let Some(cmd) = self.selected.as_deref().and_then(unit_file_command) else {
            return;
        };
        let unit = self.selected.clone();
        self.run(cmd, cx, move |v, r, cx| {
            if v.selected == unit {
                v.unit_file = Some(match r {
                    Ok((text, _)) => text,
                    Err(e) => e,
                });
                cx.notify();
            }
        });
    }

    /// Switches the sub-tab: Services, Scheduled jobs or Journal.
    fn set_tab(&mut self, tab: SvcTab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.note = None;
        // The log on screen is another one now.
        self.logs.clear();
        self.cursor = None;
        self.partial = false;
        self.follow = false;
        match tab {
            SvcTab::Services => {
                if self.selected.is_none() {
                    let pinned = self.host_bits(cx).1;
                    let first = shown_services(&self.services, self.filter, "", &pinned)
                        .first()
                        .map(|s| s.unit.clone());
                    if let Some(u) = first {
                        self.select(u, cx);
                    }
                } else {
                    self.load_pane(cx);
                }
            }
            SvcTab::Jobs => {
                if !self.jobs.loaded {
                    self.jobs_load(cx);
                }
            }
            SvcTab::Journal => self.load_logs(cx),
        }
        cx.notify();
    }

    fn set_pane(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.pane = pane;
        self.load_pane(cx);
        cx.notify();
    }

    fn toggle_pin(&mut self, unit: String, cx: &mut Context<Self>) {
        let host = self
            .data
            .read(cx)
            .snapshot(self.workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == self.host).cloned());
        let Some(mut h) = host else {
            return;
        };
        h.settings.about.pinned_services = toggle_pin(&h.settings.about.pinned_services, &unit);
        let r = self.data.update(cx, |d, cx| {
            let r = d.save_host(&h);
            cx.notify();
            r
        });
        if let Err(e) = r {
            self.note = Some((format!("Could not save the pin: {e}"), true));
        }
        cx.notify();
    }

    /// Asks first for Stop and Disable, then does `action`.
    fn ask_then(&mut self, action: ServiceAction, cx: &mut Context<Self>) {
        let Some(s) = self.selected_service().cloned() else {
            return;
        };
        match action.confirm(&s) {
            Some((title, body)) => {
                let this = cx.weak_entity();
                let view = cx.new(|cx| {
                    ConfirmDialog::new(
                        title,
                        body,
                        action.label(),
                        move |cx| {
                            this.update(cx, |v, cx| v.act(action, cx))
                                .map_err(|_| "The tab is closed.".to_string())
                        },
                        cx,
                    )
                });
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
            None => self.act(action, cx),
        }
    }

    /// Does `action`, unless an approval rule holds it (#110): then it is
    /// done once approved.
    fn act(&mut self, action: ServiceAction, cx: &mut Context<Self>) {
        let Some(s) = self.selected_service().cloned() else {
            return;
        };
        let item = crate::approvals::Item::new(
            self.workspace,
            self.host,
            opnterm_proto::approvals::ActionKind::Service,
            &format!("{} {}", action.label(), s.name()),
        )
        .again(Again::Service {
            unit: s.unit.clone(),
            action,
        });
        let this = cx.weak_entity();
        let unit = s.unit.clone();
        crate::approvals::guard(&self.data.clone(), vec![item], cx, move |_, cx| {
            this.update(cx, |v, cx| {
                // The list may have moved on while it waited.
                if v.selected_service().map(|x| x.unit.as_str()) != Some(unit.as_str()) {
                    v.selected = Some(unit.clone());
                }
                v.act_now(action, cx)
            })
            .is_ok()
        });
    }

    fn act_now(&mut self, action: ServiceAction, cx: &mut Context<Self>) {
        let Some(s) = self.selected_service().cloned() else {
            return;
        };
        let password = self.host_bits(cx).0;
        let Some(cmd) = action_command(action, &s.unit, password.as_deref()) else {
            return;
        };
        self.acting = true;
        self.note = Some((format!("{}\u{2026}", action.label()), false));
        cx.notify();
        let mut entry = RunEntry::action(
            RunKind::Service,
            &format!("{} {}", action.label(), s.name()),
            self.workspace,
            self.host,
            &self.host_name,
            &crate::run_books::device_name(),
            Some(Again::Service {
                unit: s.unit.clone(),
                action,
            }),
            opnterm_state::now_ms(),
        );
        self.run(cmd, cx, move |v, r, cx| {
            entry.action_result(&r, opnterm_state::now_ms());
            crate::run_books::log(entry, cx);
            v.acting = false;
            v.note = Some(match r {
                Ok((_, Some(0))) | Ok((_, None)) => (action.done_text(&s), false),
                Ok((text, status)) => (action_error(&text, status), true),
                Err(e) => (e, true),
            });
            v.refresh(cx);
            v.load_pane(cx);
            cx.notify();
        });
    }

    // ----- rendering -----

    fn state_color(&self, s: &ServiceState, theme: &Theme) -> gpui::Hsla {
        match s {
            ServiceState::Running => theme.success,
            ServiceState::Failed => theme.danger,
            ServiceState::Other(_) => theme.warning,
            ServiceState::Exited | ServiceState::Inactive => theme.text_muted,
        }
    }

    fn list(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let pinned = self.host_bits(cx).1;
        let q = self.search.read(cx).text().to_string();
        let shown = shown_services(&self.services, self.filter, &q, &pinned);
        let mut list = div()
            .id("svc-list")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p(px(8.0))
            .overflow_y_scroll();
        for (i, s) in shown.iter().enumerate() {
            let on = self.selected.as_ref() == Some(&s.unit);
            let unit = s.unit.clone();
            let pin_unit = s.unit.clone();
            let is_pinned = pinned.contains(&s.unit);
            list = list.child(
                div()
                    .id(("svc-row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.accent_soft).text_color(theme.text))
                    .when(!on, |d| d.hover(|h| h.bg(theme.bg_input)))
                    .child(crate::chrome::status_dot(
                        self.state_color(&s.state, theme),
                        8.0,
                        theme,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .when(s.state == ServiceState::Failed, |d| {
                                d.text_color(theme.danger).font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(s.name().to_string()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{}{}",
                                s.state.label(),
                                if s.enabled() { " \u{b7} boot" } else { "" }
                            )),
                    )
                    .child(
                        div()
                            .id(("svc-pin", i))
                            .flex_shrink_0()
                            .px(px(2.0))
                            .text_color(if is_pinned {
                                theme.accent
                            } else {
                                theme.text_muted
                            })
                            .hover(|h| h.text_color(theme.text))
                            .child(if is_pinned { "\u{2605}" } else { "\u{2606}" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_pin(pin_unit.clone(), cx)
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.select(unit.clone(), cx))),
            );
        }
        if shown.is_empty() {
            list = list.child(div().p(px(8.0)).child(caption(
                if self.services.is_empty() {
                    "Listing services\u{2026}"
                } else {
                    "No service matches."
                },
                theme,
            )));
        }
        list
    }

    fn actions(&self, s: &Service, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut bar = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, a) in ServiceAction::ALL.into_iter().enumerate() {
            let b = button(("svc-act", i), a.label(), ButtonKind::Secondary, theme).h(px(28.0));
            bar = bar.child(if a.fits(s) && !self.acting {
                b.on_click(cx.listener(move |this, _, _, cx| this.ask_then(a, cx)))
            } else {
                disabled(b)
            });
        }
        bar
    }

    fn status_pane(&self, theme: &Theme) -> gpui::Div {
        let line = |label: &str, value: String| {
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(110.0))
                        .flex_shrink_0()
                        .text_color(theme.text_muted)
                        .child(label.to_string()),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let Some(d) = &self.detail else {
            return div().child(caption("Reading the status\u{2026}", theme));
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(detail_rows(d).into_iter().map(|(k, v)| line(k, v)))
    }

    fn logs_pane(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let q = self.log_search.read(cx).text().to_string();
        let mut body = div()
            .id("svc-logs")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(theme.border)
            .font_family(theme.mono_font.clone())
            .text_size(px(12.0))
            .overflow_y_scroll();
        let shown = search_logs(&self.logs, &q);
        if shown.is_empty() {
            body = body.child(caption("No log lines.", theme));
        }
        for l in shown {
            body = body.child(div().whitespace_nowrap().child(l.clone()));
        }
        let mut counts = segments(theme);
        for (i, n) in LINE_CHOICES.into_iter().enumerate() {
            counts = counts.child(
                segment(
                    ("svc-lines", i),
                    n.to_string(),
                    self.lines == n,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lines = n;
                    this.load_logs(cx);
                })),
            );
        }
        let follow = button(
            "svc-follow",
            if self.follow {
                "Stop following"
            } else {
                "Follow live"
            },
            if self.follow {
                ButtonKind::Primary
            } else {
                ButtonKind::Secondary
            },
            theme,
        )
        .h(px(28.0))
        .on_click(cx.listener(|this, _, _, cx| {
            this.follow = !this.follow;
            cx.notify();
        }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(counts)
                    .child(follow)
                    .child(
                        button("svc-reload-logs", "Refresh", ButtonKind::Secondary, theme)
                            .h(px(28.0))
                            .on_click(cx.listener(|this, _, _, cx| this.load_logs(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(div().flex_1().child(self.since.clone()))
                    .child(div().flex_1().child(self.until.clone()))
                    .child(div().flex_1().child(self.log_search.clone())),
            )
            .when(self.partial, |d| {
                d.child(caption(
                    if self.host_bits(cx).0.is_some() {
                        "Read through sudo, as this user does not see the whole system journal."
                    } else {
                        "This user does not see the whole system journal: save the host\u{2019}s \
                         sudo password to read every line."
                    },
                    theme,
                ))
            })
            .child(body)
    }

    fn unit_pane(&self, theme: &Theme) -> gpui::Stateful<gpui::Div> {
        let mut body = div()
            .id("svc-unit")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(theme.border)
            .font_family(theme.mono_font.clone())
            .text_size(px(12.0))
            .overflow_y_scroll();
        match &self.unit_file {
            None => body = body.child(caption("Reading the unit file\u{2026}", theme)),
            Some(t) => {
                for l in t.lines() {
                    body = body.child(div().whitespace_nowrap().child(l.to_string()));
                }
            }
        }
        body
    }
}

impl ServicesView {
    fn centered(text: String, theme: &Theme) -> gpui::Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .bg(theme.bg)
            .text_color(theme.text_muted)
            .child(text)
    }

    /// The Services sub-tab: the list on the left, a service on the right.
    fn services_body(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut filters = segments(theme);
        for (i, f) in ServiceFilter::ALL.into_iter().enumerate() {
            filters = filters.child(
                segment(("svc-filter", i), f.label(), self.filter == f, true, theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.filter = f;
                        cx.notify();
                    }),
                ),
            );
        }
        let left = div()
            .w(px(340.0))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(6.0))
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.bg_sidebar)
            .child(
                div()
                    .px(px(14.0))
                    .pt(px(12.0))
                    .child(crate::chrome::section_header("Services", theme)),
            )
            .child(div().px(px(10.0)).child(filters))
            .child(div().px(px(10.0)).child(self.search.clone()))
            .child(self.list(theme, cx).flex_1().min_h_0());
        let right = match self.selected_service().cloned() {
            None => div()
                .flex_1()
                .p(px(14.0))
                .child(caption("Pick a service.", theme)),
            Some(s) => {
                let mut panes = segments(theme);
                for (i, (p, label)) in [
                    (Pane::Status, "Status"),
                    (Pane::Logs, "Logs"),
                    (Pane::UnitFile, "Unit file"),
                ]
                .into_iter()
                .enumerate()
                {
                    panes = panes.child(
                        segment(("svc-pane", i), label, self.pane == p, true, theme)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_pane(p, cx))),
                    );
                }
                let title: SharedString = format!("{} \u{b7} {}", self.host_name, s.name()).into();
                let body = match self.pane {
                    Pane::Status => self.status_pane(theme).into_any_element(),
                    Pane::Logs => self.logs_pane(theme, cx).into_any_element(),
                    Pane::UnitFile => self.unit_pane(theme).into_any_element(),
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(14.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when(!s.description.is_empty(), |d| {
                        d.child(caption(s.description.clone(), theme))
                    })
                    .child(self.actions(&s, theme, cx))
                    .children(self.note.clone().map(|(t, err)| {
                        if err {
                            error_text(t, theme)
                        } else {
                            caption(t, theme)
                        }
                    }))
                    .child(div().w(px(320.0)).child(panes))
                    .child(div().flex().flex_col().flex_1().min_h_0().child(body))
            }
        };
        div().size_full().flex().flex_row().child(left).child(right)
    }

    /// The Journal sub-tab: the whole system journal, with the same
    /// controls as a service's logs.
    fn journal_body(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(20.0))
            .pb(px(14.0))
            .child(self.logs_pane(theme, cx))
            .children(self.note.clone().map(|(t, err)| {
                if err {
                    error_text(t, theme)
                } else {
                    caption(t, theme)
                }
            }))
    }
}

impl Render for ServicesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let message = match &self.state {
            State::Connecting => Some((format!("Connecting to {}\u{2026}", self.host_name), false)),
            State::Failed(e) => Some((e.clone(), true)),
            State::NoSystemd | State::Ready => None,
        };
        if let Some((text, failed)) = message {
            let mut d = Self::centered(text, &theme);
            if failed {
                d = d.child(
                    button("svc-reconnect", "Reconnect", ButtonKind::Primary, &theme)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ServicesEvent::Reconnect))),
                );
            }
            return d.into_any_element();
        }
        // Scheduled jobs reads crontabs too, so it shows on a host
        // without systemd; the others need it.
        let no_systemd = matches!(self.state, State::NoSystemd);
        let mut tabs = segments(&theme);
        for (i, (t, label)) in [
            (SvcTab::Services, "Services"),
            (SvcTab::Jobs, "Scheduled jobs"),
            (SvcTab::Journal, "Journal"),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                segment(("svc-tab", i), label, self.tab == t, true, &theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tab(t, cx))),
            );
        }
        let mut bar = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(10.0))
            .px(px(20.0))
            .py(px(12.0))
            .child(div().flex_shrink_0().child(tabs));
        if self.tab == SvcTab::Jobs {
            bar = self.jobs_toolbar(bar, &theme, cx);
        }
        let body = match self.tab {
            SvcTab::Services | SvcTab::Journal if no_systemd => {
                Self::centered(NO_SYSTEMD_TEXT.to_string(), &theme)
            }
            SvcTab::Services => self.services_body(&theme, cx),
            SvcTab::Journal => self.journal_body(&theme, cx),
            SvcTab::Jobs => self.jobs_body(&theme, cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(bar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(body),
            )
            .into_any_element()
    }
}
