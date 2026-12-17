// SPDX-License-Identifier: GPL-3.0-or-later
//! The Scheduled jobs sub-tab of Services (mockup `ToolScheduledJobs`):
//! the host's crontabs, `/etc/cron.d` and systemd timers in one table
//! (JOB, RUNS, FROM, LAST RUN, NEXT) with Run now / Resume, a menu for
//! Pause, Edit and Delete (Delete asks first), and the New / Edit panel on
//! the right. The reading, the writing and the cron text are
//! `opnterm_core::scheduled_jobs`; this file draws them and runs the
//! commands over the Services connection. Only crontab jobs are edited
//! and deleted in the panel; a cron.d file or a timer opens in Files.

use gpui::{
    AppContext, Context, Entity, FontWeight, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, anchored, deferred, div, prelude::*, px,
};
use opnterm_core::run_history::{RunEntry, RunKind};
use opnterm_core::scheduled_jobs::{
    Access, DAY_CHIPS, DraftKind, Job, JobDraft, JobError, JobFilter, JobList, RunAs,
    ScheduleDraft, Source, add_command, counts_text, delete_command, delete_confirm,
    draft_approval_text, edit_command, job_approval_text, new_job_id, parse_list, pause_command,
    read_command, resume_command, run_now_command, shown_jobs,
};
use opnterm_core::services::{NEEDS_SUDO_TEXT, action_error, needs_password};

use super::{ServicesEvent, ServicesView};
use crate::dialogs::ConfirmDialog;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, button, caption, disabled, error_text, segment, segments, switch,
};

/// The footer under the table, as in the mockup.
const FOOTER: &str =
    "Reads crontabs, /etc/cron.d and systemd timers. Results come from the journal and syslog.";

/// What the ⋯ menu of a row offers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowAction {
    Pause,
    Edit,
    EditInFiles,
    Delete,
}

impl RowAction {
    fn label(self) -> &'static str {
        match self {
            RowAction::Pause => "Pause",
            RowAction::Edit => "Edit",
            RowAction::EditInFiles => "Edit in Files",
            RowAction::Delete => "Delete",
        }
    }
}

/// The New / Edit panel.
pub(super) struct Panel {
    /// The crontab job being edited (`None`: a new job).
    editing: Option<Job>,
    name: Entity<TextField>,
    command: Entity<TextField>,
    /// "04:00" (Hourly: the minute).
    time: Entity<TextField>,
    day_of_month: Entity<TextField>,
    custom: Entity<TextField>,
    kind: DraftKind,
    days: Vec<u8>,
    as_root: bool,
    alert: bool,
    error: Option<String>,
    busy: bool,
    _subs: Vec<Subscription>,
}

pub(super) struct JobsState {
    list: Vec<Job>,
    now: i64,
    needs_sudo: bool,
    last_known: bool,
    pub(super) loaded: bool,
    loading: bool,
    /// Read through sudo (every user's crontab).
    rooted: bool,
    filter: JobFilter,
    pub(super) search: Entity<TextField>,
    panel: Option<Panel>,
    /// The row whose ⋯ menu is open.
    menu: Option<usize>,
    busy: bool,
    note: Option<(String, bool)>,
}

impl JobsState {
    pub(super) fn new(cx: &mut Context<ServicesView>) -> Self {
        JobsState {
            list: Vec::new(),
            now: 0,
            needs_sudo: false,
            last_known: true,
            loaded: false,
            loading: false,
            rooted: false,
            filter: JobFilter::All,
            search: cx.new(|cx| TextField::new("", cx).placeholder("Search jobs")),
            panel: None,
            menu: None,
            busy: false,
            note: None,
        }
    }
}

/// `"04:00"` as (hour, minute); `"5"` or `":05"` as minute only.
fn parse_time(text: &str, hourly: bool) -> Result<(u8, u8), String> {
    let bad = || "Type the time as hours:minutes, like 04:00.".to_string();
    let t = text.trim();
    let num = |s: &str| s.trim().parse::<u8>().map_err(|_| bad());
    match t.split_once(':') {
        Some((h, m)) => Ok((if h.trim().is_empty() { 0 } else { num(h)? }, num(m)?)),
        None if hourly => Ok((0, num(t)?)),
        None => Err(bad()),
    }
}

impl ServicesView {
    // ----- reading -----

    fn job_access(password: Option<&str>) -> Access<'_> {
        Access::Sudo { password }
    }

    /// Reads the host's jobs. Never an error wall: what the host lacks
    /// shows as "unknown" or "needs sudo".
    pub(super) fn jobs_load(&mut self, cx: &mut Context<Self>) {
        if self.jobs.loading || self.remote.is_none() {
            return;
        }
        self.jobs.loading = true;
        let password = self.host_bits(cx).0;
        let rooted = self.jobs.rooted;
        let cmd = if rooted {
            read_command(Self::job_access(password.as_deref()))
        } else {
            read_command(Access::User)
        };
        self.run(cmd, cx, move |v, r, cx| {
            v.jobs.loading = false;
            match r {
                Ok((text, _)) => {
                    let list: JobList = parse_list(&text);
                    v.jobs.now = list.now;
                    v.jobs.needs_sudo = list.needs_sudo;
                    v.jobs.last_known = list.last_known;
                    v.jobs.list = list.jobs;
                    v.jobs.loaded = true;
                    v.jobs.menu = None;
                    // Other users' crontabs need root: ask again through
                    // the saved sudo password, once.
                    if v.jobs.needs_sudo && !rooted && v.host_bits(cx).0.is_some() {
                        v.jobs.rooted = true;
                        v.jobs_load(cx);
                    }
                }
                Err(e) => {
                    v.jobs.loaded = true;
                    v.jobs.note = Some((e, true));
                }
            }
            cx.notify();
        });
    }

    /// Every list refresh while the tab shows (not under an open panel).
    pub(super) fn jobs_poll(&mut self, cx: &mut Context<Self>) {
        if self.tab == super::SvcTab::Jobs && self.jobs.panel.is_none() && !self.jobs.busy {
            self.jobs_load(cx);
        }
    }

    // ----- doing -----

    /// A write: held for approval when a rule says so (as a Service
    /// action; the approver reads the cron line `text`, never the shell
    /// command, which can hold the sudo password), then run, kept in the
    /// run history, and the list read again. A command that can't be
    /// built is said at once.
    fn job_do(
        &mut self,
        title: String,
        text: String,
        cmd: Result<String, JobError>,
        done: String,
        cx: &mut Context<Self>,
        after: impl FnOnce(&mut Self, Result<(), String>, &mut Context<Self>) + 'static,
    ) {
        let cmd = match cmd {
            Ok(c) => c,
            Err(e) => return after(self, Err(e.to_string()), cx),
        };
        let item = crate::approvals::Item::new(
            self.workspace,
            self.host,
            opnterm_proto::approvals::ActionKind::Service,
            &title,
        )
        .text(&text);
        let this = cx.weak_entity();
        crate::approvals::guard(&self.data.clone(), vec![item], cx, move |_, cx| {
            this.update(cx, |v, cx| v.job_run(title, cmd, done, cx, after))
                .is_ok()
        });
    }

    fn job_run(
        &mut self,
        title: String,
        cmd: String,
        done: String,
        cx: &mut Context<Self>,
        after: impl FnOnce(&mut Self, Result<(), String>, &mut Context<Self>) + 'static,
    ) {
        self.jobs.busy = true;
        if let Some(p) = &mut self.jobs.panel {
            p.error = None;
            p.busy = true;
        }
        cx.notify();
        let mut entry = RunEntry::action(
            RunKind::Service,
            &title,
            self.workspace,
            self.host,
            &self.host_name,
            &crate::run_books::device_name(),
            None,
            opnterm_state::now_ms(),
        );
        self.run(cmd, cx, move |v, r, cx| {
            entry.action_result(&r, opnterm_state::now_ms());
            crate::run_books::log(entry, cx);
            v.jobs.busy = false;
            let result = match r {
                Ok((_, Some(0) | None)) => Ok(()),
                Ok((_, Some(3))) => Err("That line changed on the host: reload the list.".into()),
                Ok((text, status)) => Err(if needs_password(&text) {
                    NEEDS_SUDO_TEXT.to_string()
                } else {
                    action_error(&text, status)
                }),
                Err(e) => Err(e),
            };
            if result.is_ok() {
                v.jobs.note = Some((done, false));
            }
            after(v, result, cx);
            v.jobs.loading = false;
            v.jobs_load(cx);
            cx.notify();
        });
    }

    fn job_simple(
        &mut self,
        job: Job,
        verb: &str,
        done: String,
        make: impl Fn(&Job, Access) -> Result<String, JobError>,
        cx: &mut Context<Self>,
    ) {
        let password = self.host_bits(cx).0;
        let cmd = make(&job, Self::job_access(password.as_deref()));
        self.jobs.menu = None;
        let (title, text) = (format!("{verb} {}", job.name), job_approval_text(&job));
        self.job_do(title, text, cmd, done, cx, |v, r, _| {
            if let Err(e) = r {
                v.jobs.note = Some((e, true));
            }
        });
    }

    fn job_run_now(&mut self, job: Job, cx: &mut Context<Self>) {
        let done = format!("Started {}.", job.name);
        self.job_simple(job, "Run", done, run_now_command, cx);
    }

    fn job_pause(&mut self, job: Job, cx: &mut Context<Self>) {
        let done = format!("Paused {}.", job.name);
        self.job_simple(job, "Pause", done, pause_command, cx);
    }

    fn job_resume(&mut self, job: Job, cx: &mut Context<Self>) {
        let done = format!("Resumed {}.", job.name);
        self.job_simple(job, "Resume", done, resume_command, cx);
    }

    /// Delete asks first.
    fn job_delete(&mut self, job: Job, cx: &mut Context<Self>) {
        self.jobs.menu = None;
        let (title, body) = delete_confirm(&job);
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                "Delete",
                move |cx| {
                    let job = job.clone();
                    this.update(cx, |v, cx| {
                        let done = format!("Deleted {}.", job.name);
                        v.job_simple(job, "Delete", done, delete_command, cx)
                    })
                    .map_err(|_| "The tab is closed.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Edit: a crontab job in the panel; a cron.d file or a timer in Files.
    fn job_edit(&mut self, job: Job, cx: &mut Context<Self>) {
        self.jobs.menu = None;
        if job.editable() {
            self.open_panel(Some(job), cx);
            return;
        }
        let folder = match &job.source {
            Source::CronD { file } => file
                .rsplit_once('/')
                .map(|(d, _)| if d.is_empty() { "/" } else { d })
                .unwrap_or("/etc")
                .to_string(),
            Source::Timer { .. } => "/etc/systemd/system".to_string(),
            Source::Crontab { .. } => "/var/spool/cron/crontabs".to_string(),
        };
        cx.emit(ServicesEvent::OpenInFiles(folder));
    }

    // ----- the panel -----

    fn open_panel(&mut self, editing: Option<Job>, cx: &mut Context<Self>) {
        let draft = editing
            .as_ref()
            .map(|j| ScheduleDraft::from_schedule(&j.schedule))
            .unwrap_or_default();
        let time = match draft.kind {
            DraftKind::Hourly => format!("{:02}", draft.minute),
            _ => format!("{:02}:{:02}", draft.hour, draft.minute),
        };
        let (name, command) = editing
            .as_ref()
            .map(|j| (j.name.clone(), j.command.clone()))
            .unwrap_or_default();
        let mk = |text: &str, ph: &str, mono: bool, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| {
                let f = TextField::new(text, cx).placeholder(ph);
                if mono { f.mono() } else { f }
            })
        };
        let name = mk(&name, "Weekly updates", false, cx);
        let command = mk(&command, "apt update && apt -y upgrade", true, cx);
        let time = mk(&time, "04:00", true, cx);
        let day_of_month = mk(&draft.day_of_month.to_string(), "1", true, cx);
        let custom = mk(&draft.custom, "0 4 * * 0", true, cx);
        let redraw = |_: &mut Self, _, e: &TextFieldEvent, cx: &mut Context<Self>| {
            if matches!(e, TextFieldEvent::Changed) {
                cx.notify()
            }
        };
        let subs = [&name, &command, &time, &day_of_month, &custom]
            .into_iter()
            .map(|f| cx.subscribe(f, redraw))
            .collect();
        self.jobs.panel = Some(Panel {
            as_root: editing
                .as_ref()
                .is_some_and(|j| matches!(&j.source, Source::Crontab { user } if user == "root")),
            alert: editing.as_ref().is_none_or(|j| j.alert),
            editing,
            name,
            command,
            time,
            day_of_month,
            custom,
            kind: draft.kind,
            days: draft.days,
            error: None,
            busy: false,
            _subs: subs,
        });
        self.jobs.menu = None;
        cx.notify();
    }

    /// The host's Scheduled job alerts setting, as it resolves now.
    fn job_alerts_on(&self, cx: &gpui::App) -> bool {
        let d = self.data.read(cx);
        let (Some(snap), Some(ws)) = (d.snapshot(self.workspace), d.workspace(self.workspace))
        else {
            return false;
        };
        snap.hosts
            .iter()
            .find(|h| h.id == self.host)
            .is_some_and(|h| {
                opnterm_core::inherit::monitor_scope(h, &snap.folders, &ws.defaults).job_alerts
            })
    }

    /// The host's user name for "Run as" (as on the web and the phone).
    fn job_user(&self, cx: &gpui::App) -> String {
        let d = self.data.read(cx);
        let (Some(snap), Some(ws)) = (d.snapshot(self.workspace), d.workspace(self.workspace))
        else {
            return "this user".into();
        };
        snap.hosts
            .iter()
            .find(|h| h.id == self.host)
            .and_then(|h| opnterm_core::credentials::username_hint(h, snap, ws))
            .unwrap_or_else(|| "this user".into())
    }

    /// The draft the panel's fields make.
    fn panel_draft(&self, cx: &gpui::App) -> Result<JobDraft, String> {
        let p = self.jobs.panel.as_ref().ok_or("No panel.")?;
        let text = |f: &Entity<TextField>| f.read(cx).text().to_string();
        let (hour, minute) = match p.kind {
            DraftKind::Custom => (0, 0),
            k => parse_time(&text(&p.time), k == DraftKind::Hourly)?,
        };
        let day_of_month = if p.kind == DraftKind::Monthly {
            text(&p.day_of_month)
                .trim()
                .parse::<u8>()
                .map_err(|_| "Type the day of the month, 1 to 31.".to_string())?
        } else {
            1
        };
        Ok(JobDraft {
            name: text(&p.name),
            command: text(&p.command),
            schedule: ScheduleDraft {
                kind: p.kind,
                days: p.days.clone(),
                hour,
                minute,
                day_of_month,
                custom: text(&p.custom),
            },
            run_as: if p.as_root { RunAs::Root } else { RunAs::User },
            alert: p.alert,
        })
    }

    /// The "cron: 0 4 * * 0" line, or why there is none.
    fn cron_preview(&self, cx: &gpui::App) -> Result<String, String> {
        self.panel_draft(cx)
            .and_then(|d| d.schedule.cron().map_err(|e| e.to_string()))
    }

    fn submit_panel(&mut self, cx: &mut Context<Self>) {
        let draft = match self.panel_draft(cx) {
            Ok(d) => d,
            Err(e) => {
                if let Some(p) = &mut self.jobs.panel {
                    p.error = Some(e);
                }
                cx.notify();
                return;
            }
        };
        let editing = self.jobs.panel.as_ref().and_then(|p| p.editing.clone());
        let password = self.host_bits(cx).0;
        let access = Self::job_access(password.as_deref());
        let id = match &editing {
            Some(job) => job
                .id
                .strip_prefix("opnterm:")
                .map_or_else(new_job_id, str::to_string),
            None => new_job_id(),
        };
        let name = draft.name.trim().to_string();
        let (cmd, done, title) = match &editing {
            Some(job) => (
                edit_command(job, &draft, access),
                format!("Saved {name}."),
                format!("Edit {}", job.name),
            ),
            None => (
                add_command(&draft, &id, access),
                format!("Added {name}."),
                format!("Add {}", if name.is_empty() { "a job" } else { &name }),
            ),
        };
        let text = draft_approval_text(&draft, &id);
        self.job_do(title, text, cmd, done, cx, |v, r, _| match r {
            Ok(()) => v.jobs.panel = None,
            Err(e) => {
                if let Some(p) = &mut v.jobs.panel {
                    p.error = Some(e);
                    p.busy = false;
                }
            }
        });
    }

    // ----- drawing -----

    /// The sub-tab bar's extras: search, filters, counts and + New job.
    pub(super) fn jobs_toolbar(
        &self,
        bar: gpui::Div,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut filters = segments(theme);
        for (i, f) in JobFilter::ALL.into_iter().enumerate() {
            filters = filters.child(
                segment(
                    ("job-filter", i),
                    f.label(),
                    self.jobs.filter == f,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.jobs.filter = f;
                    this.jobs.menu = None;
                    cx.notify();
                })),
            );
        }
        let counts = counts_text(&self.jobs.list);
        bar.child(
            div()
                .w(px(240.0))
                .flex_shrink_0()
                .child(self.jobs.search.clone()),
        )
        .child(div().flex_shrink_0().child(filters))
        .child(div().flex_1())
        .child(caption(counts, theme))
        .child(
            button("job-new", "+ New job", ButtonKind::Primary, theme)
                .h(px(28.0))
                .on_click(cx.listener(|this, _, _, cx| this.open_panel(None, cx))),
        )
    }

    fn job_dot(job: &Job, theme: &Theme) -> gpui::Hsla {
        if job.paused {
            theme.text_muted
        } else if job.failed() {
            theme.danger
        } else {
            theme.success
        }
    }

    fn job_row(&self, i: usize, job: &Job, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let now = self.jobs.now;
        let busy = self.jobs.busy;
        let last = if job.paused {
            "Paused".to_string()
        } else {
            job.last_text(now)
        };
        let main = if job.paused {
            ("Resume", true)
        } else {
            ("Run now", false)
        };
        let a = job.clone();
        let main_button = button(("job-main", i), main.0, ButtonKind::Secondary, theme)
            .h(px(24.0))
            .px(px(8.0))
            .text_size(px(11.0));
        let main_button = if busy {
            disabled(main_button)
        } else {
            main_button.on_click(cx.listener(move |this, _, _, cx| {
                if main.1 {
                    this.job_resume(a.clone(), cx)
                } else {
                    this.job_run_now(a.clone(), cx)
                }
            }))
        };
        let mut actions = Vec::new();
        if !job.paused {
            actions.push(RowAction::Pause);
        }
        actions.push(if job.editable() {
            RowAction::Edit
        } else {
            RowAction::EditInFiles
        });
        if job.editable() {
            actions.push(RowAction::Delete);
        }
        let open = self.jobs.menu == Some(i);
        let mut more = div().relative().flex_shrink_0().child(
            div()
                .id(("job-more", i))
                .px(px(6.0))
                .text_color(theme.text_muted)
                .cursor_pointer()
                .hover(|s| s.text_color(theme.text))
                .child("\u{22ef}")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.jobs.menu = if this.jobs.menu == Some(i) {
                        None
                    } else {
                        Some(i)
                    };
                    cx.notify();
                })),
        );
        if open {
            let mut list = div()
                .id(("job-menu", i))
                .occlude()
                .flex()
                .flex_col()
                .min_w(px(150.0))
                .p(px(4.0))
                .rounded(px(8.0))
                .bg(theme.bg_panel)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .text_color(theme.text)
                .font_family(theme.ui_font.clone())
                .text_size(theme.ui_size)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.jobs.menu = None;
                    cx.notify();
                }));
            for (n, act) in actions.into_iter().enumerate() {
                let job = job.clone();
                list = list.child(
                    div()
                        .id(("job-menu-item", i * 10 + n))
                        .flex()
                        .items_center()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.accent_soft))
                        .when(act == RowAction::Delete, |d| d.text_color(theme.danger))
                        .child(act.label())
                        .on_click(cx.listener(move |this, _, _, cx| match act {
                            RowAction::Pause => this.job_pause(job.clone(), cx),
                            RowAction::Edit | RowAction::EditInFiles => {
                                this.job_edit(job.clone(), cx)
                            }
                            RowAction::Delete => this.job_delete(job.clone(), cx),
                        })),
                );
            }
            more = more.child(
                div()
                    .absolute()
                    .top(px(18.0))
                    .right_0()
                    .child(deferred(anchored().snap_to_window().child(list)).with_priority(1)),
            );
        }
        let failed = job.failed() && !job.paused;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border)
            .when(failed, |d| d.bg(theme.danger.opacity(0.08)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(div().pt(px(4.0)).child(crate::chrome::status_dot(
                        Self::job_dot(job, theme),
                        8.0,
                        theme,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(SharedString::from(job.name.clone())),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(theme.mono_font.clone())
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(job.command.clone())),
                            ),
                    ),
            )
            .child(
                div()
                    .w(px(150.0))
                    .flex_shrink_0()
                    .child(SharedString::from(job.schedule.words())),
            )
            .child(
                div()
                    .w(px(130.0))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(job.source.label())),
            )
            .child(
                div()
                    .w(px(210.0))
                    .flex_shrink_0()
                    .text_color(if failed { theme.danger } else { theme.text })
                    .child(SharedString::from(last)),
            )
            .child(
                div()
                    .w(px(110.0))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(job.next_text(now))),
            )
            .child(
                div()
                    .w(px(120.0))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(main_button)
                    .child(more),
            )
    }

    /// The table (and the panel beside it).
    pub(super) fn jobs_body(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let q = self.jobs.search.read(cx).text().to_string();
        let shown: Vec<Job> = shown_jobs(&self.jobs.list, self.jobs.filter, &q)
            .into_iter()
            .cloned()
            .collect();
        let head = |text: &'static str, w: Option<f32>| {
            let d = div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(text);
            match w {
                Some(w) => d.w(px(w)).flex_shrink_0(),
                None => d.flex_1().min_w(px(160.0)),
            }
        };
        let mut table = div()
            .id("job-table")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .px(px(20.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(head("JOB", None))
                    .child(head("RUNS", Some(150.0)))
                    .child(head("FROM", Some(130.0)))
                    .child(head("LAST RUN", Some(210.0)))
                    .child(head("NEXT", Some(110.0)))
                    .child(div().w(px(120.0)).flex_shrink_0()),
            );
        for (i, job) in shown.iter().enumerate() {
            table = table.child(self.job_row(i, job, theme, cx));
        }
        if shown.is_empty() {
            table = table.child(div().py(px(12.0)).child(caption(
                if !self.jobs.loaded {
                    "Reading the scheduled jobs\u{2026}"
                } else if self.jobs.list.is_empty() {
                    "No scheduled jobs on this host."
                } else {
                    "No job matches."
                },
                theme,
            )));
        }
        if self.jobs.needs_sudo {
            let why = if self.jobs.rooted {
                "needs sudo: the saved sudo password was refused, so other users\u{2019} crontabs \
                 are not shown. Check it in the host\u{2019}s editor."
            } else {
                "needs sudo: other users\u{2019} crontabs are not shown. Save the host\u{2019}s \
                 sudo password in its editor to read them."
            };
            table = table.child(
                div()
                    .pt(px(10.0))
                    .text_color(theme.warning)
                    .text_size(px(12.0))
                    .child(why),
            );
        }
        if self.jobs.loaded && !self.jobs.last_known {
            table = table.child(div().pt(px(10.0)).child(caption(
                "Last runs are unknown: this host has no journal or cron log to read.",
                theme,
            )));
        }
        if let Some((t, err)) = self.jobs.note.clone() {
            table = table.child(div().pt(px(10.0)).child(if err {
                error_text(t, theme)
            } else {
                caption(t, theme)
            }));
        }
        table = table.child(
            div()
                .pt(px(14.0))
                .pb(px(14.0))
                .child(caption(FOOTER, theme)),
        );
        let mut body = div().size_full().flex().flex_row().child(table);
        if self.jobs.panel.is_some() {
            body = body.child(self.panel_view(theme, cx));
        }
        body
    }

    fn panel_view(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let p = self.jobs.panel.as_ref().expect("panel is open");
        let editing = p.editing.is_some();
        let field = |label: &'static str, input: Entity<TextField>| {
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(caption(label, theme))
                .child(input)
        };
        let mut kinds = segments(theme);
        for (i, k) in DraftKind::ALL.into_iter().enumerate() {
            kinds = kinds.child(
                segment(("job-kind", i), k.label(), p.kind == k, true, theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(p) = &mut this.jobs.panel {
                            p.kind = k;
                        }
                        cx.notify();
                    }),
                ),
            );
        }
        let mut runs = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(caption("Runs", theme))
            .child(kinds);
        if p.kind == DraftKind::Weekly {
            let mut days = div().flex().flex_row().gap(px(4.0));
            for (i, (label, n)) in DAY_CHIPS.into_iter().enumerate() {
                let on = p.days.contains(&n);
                days = days.child(
                    div()
                        .id(("job-day", i))
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .h(px(28.0))
                        .rounded(px(6.0))
                        .border_1()
                        .cursor_pointer()
                        .border_color(if on { theme.accent } else { theme.border })
                        .bg(if on {
                            theme.accent_soft
                        } else {
                            theme.bg_input
                        })
                        .text_color(if on { theme.text } else { theme.text_muted })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = &mut this.jobs.panel {
                                if p.days.contains(&n) {
                                    p.days.retain(|d| *d != n);
                                } else {
                                    p.days.push(n);
                                }
                            }
                            cx.notify();
                        })),
                );
            }
            runs = runs.child(days);
        }
        let at = |label: &'static str, input: Entity<TextField>| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(caption(label, theme))
                .child(div().w(px(110.0)).child(input))
        };
        match p.kind {
            DraftKind::Hourly => runs = runs.child(at("at minute", p.time.clone())),
            DraftKind::Daily | DraftKind::Weekly => runs = runs.child(at("at", p.time.clone())),
            DraftKind::Monthly => {
                runs = runs
                    .child(at("on day", p.day_of_month.clone()))
                    .child(at("at", p.time.clone()))
            }
            DraftKind::Custom => runs = runs.child(p.custom.clone()),
        }
        let preview = match self.cron_preview(cx) {
            Ok(c) => div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .font_family(theme.mono_font.clone())
                .text_size(px(12.0))
                .child(div().text_color(theme.text_muted).child("cron:"))
                .child(div().child(c)),
            Err(e) => div()
                .text_size(px(12.0))
                .text_color(theme.danger)
                .child(SharedString::from(e)),
        };
        let run_as = {
            let mut s = segments(theme);
            let me = self.job_user(cx);
            for (i, (root, label)) in [(false, me), (true, "root (sudo)".to_string())]
                .into_iter()
                .enumerate()
            {
                let seg = segment(("job-as", i), label, p.as_root == root, !editing, theme);
                s = s.child(if editing {
                    seg
                } else {
                    seg.on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = &mut this.jobs.panel {
                            p.as_root = root;
                        }
                        cx.notify();
                    }))
                });
            }
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(caption("Run as", theme))
                .child(s)
        };
        let alerts_on = self.job_alerts_on(cx);
        let alert = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        switch("job-alert", p.alert, true, theme).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(p) = &mut this.jobs.panel {
                                    p.alert = !p.alert;
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child("Alert me if it fails"),
            )
            .child(caption(
                "A failed run is recorded in the host's system log (opnterm-job).",
                theme,
            ))
            .when(p.alert && !alerts_on, |d| {
                d.child(caption(
                    "Scheduled job alerts are off for this host: turn them on in its \
                     Monitoring settings.",
                    theme,
                ))
            });
        let submit = button(
            "job-submit",
            if editing { "Save job" } else { "Add job" },
            ButtonKind::Primary,
            theme,
        );
        let submit = if p.busy {
            disabled(submit)
        } else {
            submit.on_click(cx.listener(|this, _, _, cx| this.submit_panel(cx)))
        };
        div()
            .id("job-panel")
            .w(px(340.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(18.0))
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if editing {
                        "Edit scheduled job"
                    } else {
                        "New scheduled job"
                    }),
            )
            .child(field("Name", p.name.clone()))
            .child(field("Command", p.command.clone()))
            .child(runs)
            .child(preview)
            .child(run_as)
            .child(alert)
            .children(p.error.clone().map(|e| error_text(e, theme)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        button("job-cancel", "Cancel", ButtonKind::Secondary, theme).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.jobs.panel = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(submit),
            )
    }
}
