// SPDX-License-Identifier: GPL-3.0-or-later
//! Scheduled jobs (page 6), the Services tool's middle tab: a host's cron
//! jobs (crontabs, `/etc/cron.d`) and systemd timers in plain words, with
//! their last run and next run; Run now, Pause, Resume, Edit and Delete
//! (Delete asks first); and the New / Edit panel. Every command is built
//! and read by `opnterm_core::scheduled_jobs` and runs on the Services
//! tab's own SSH connection. Only crontab jobs are changed in the panel: a
//! `/etc/cron.d` file or a timer opens in Files.

use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::core::run_history::RunKind;
use opnterm_web_core::core::scheduled_jobs::{
    Access, DAY_CHIPS, DraftKind, Job, JobDraft, JobError, JobFilter, JobList, RunAs,
    ScheduleDraft, Source, add_command, counts_text, delete_command, delete_confirm,
    draft_approval_text, edit_command, job_approval_text, new_job_id, parse_list, pause_command,
    read_command, resume_command, run_now_command, shown_jobs,
};
use opnterm_web_core::core::services::{NEEDS_SUDO_TEXT, action_error};

use crate::modal::{Ask, ask_then};
use crate::services::Sv;

/// What the New / Edit panel holds. Every field is a handle.
#[derive(Clone, Copy)]
struct Form {
    name: RwSignal<String>,
    command: RwSignal<String>,
    kind: RwSignal<DraftKind>,
    days: RwSignal<Vec<u8>>,
    /// "at": `4:00`, or the minute for Hourly.
    time: RwSignal<String>,
    day_of_month: RwSignal<String>,
    custom: RwSignal<String>,
    root: RwSignal<bool>,
    alert: RwSignal<bool>,
    error: RwSignal<Option<String>>,
}

impl Form {
    fn new() -> Form {
        let f = Form {
            name: RwSignal::new(String::new()),
            command: RwSignal::new(String::new()),
            kind: RwSignal::new(DraftKind::Daily),
            days: RwSignal::new(vec![0]),
            time: RwSignal::new(String::new()),
            day_of_month: RwSignal::new(String::new()),
            custom: RwSignal::new(String::new()),
            root: RwSignal::new(false),
            alert: RwSignal::new(true),
            error: RwSignal::new(None),
        };
        f.fill(&ScheduleDraft::default(), "", "", false, true);
        f
    }

    /// The panel's fields for a schedule and the rest.
    fn fill(self, s: &ScheduleDraft, name: &str, command: &str, root: bool, alert: bool) {
        self.name.set(name.to_string());
        self.command.set(command.to_string());
        self.kind.set(s.kind);
        self.days.set(s.days.clone());
        self.time.set(if s.kind == DraftKind::Hourly {
            s.minute.to_string()
        } else {
            format!("{}:{:02}", s.hour, s.minute)
        });
        self.day_of_month.set(s.day_of_month.to_string());
        self.custom.set(s.custom.clone());
        self.root.set(root);
        self.alert.set(alert);
        self.error.set(None);
    }

    /// The schedule as typed.
    fn schedule(self) -> Result<ScheduleDraft, String> {
        let kind = self.kind.get();
        let time = self.time.get();
        let time = time.trim();
        let (hour, minute) = if kind == DraftKind::Hourly {
            (
                0,
                time.parse::<u8>().map_err(|_| "Give a minute, 0 to 59.")?,
            )
        } else if kind == DraftKind::Custom {
            (0, 0)
        } else {
            let (h, m) = time
                .split_once(':')
                .ok_or("Give the time as hours and minutes, like 4:00.")?;
            (
                h.trim()
                    .parse::<u8>()
                    .map_err(|_| "Give the time as hours and minutes, like 4:00.")?,
                m.trim()
                    .parse::<u8>()
                    .map_err(|_| "Give the time as hours and minutes, like 4:00.")?,
            )
        };
        let day_of_month = if kind == DraftKind::Monthly {
            self.day_of_month
                .get()
                .trim()
                .parse::<u8>()
                .map_err(|_| "Give the day of the month, 1 to 31.")?
        } else {
            1
        };
        Ok(ScheduleDraft {
            kind,
            days: self.days.get(),
            hour,
            minute,
            day_of_month,
            custom: self.custom.get(),
        })
    }

    fn draft(self) -> Result<JobDraft, String> {
        Ok(JobDraft {
            name: self.name.get().trim().to_string(),
            command: self.command.get(),
            schedule: self.schedule()?,
            run_as: if self.root.get() {
                RunAs::Root
            } else {
                RunAs::User
            },
            alert: self.alert.get(),
        })
    }

    /// "cron: 0 4 * * 0", or why the schedule is not one.
    fn preview(self) -> Result<String, String> {
        self.schedule()?.cron().map_err(|e: JobError| e.to_string())
    }
}

/// The Scheduled jobs tab's state of one Services tab; `Copy`.
#[derive(Clone, Copy)]
pub(crate) struct Jx {
    sv: Sv,
    list: RwSignal<Option<JobList>>,
    /// The list was read through sudo (every user's crontab).
    root: RwSignal<bool>,
    filter: RwSignal<JobFilter>,
    search: RwSignal<String>,
    /// The job whose ⋯ menu is open (its row's key).
    menu: RwSignal<Option<String>>,
    /// The panel: `Some(None)` a new job, `Some(Some(job))` editing one.
    panel: RwSignal<Option<Option<Job>>>,
    busy: RwSignal<bool>,
    note: RwSignal<Option<(String, bool)>>,
    form: Form,
}

fn row_key(j: &Job) -> String {
    format!("{}#{}", j.id, j.occurrence)
}

impl Jx {
    pub(crate) fn new(sv: Sv) -> Jx {
        Jx {
            sv,
            list: RwSignal::new(None),
            root: RwSignal::new(false),
            filter: RwSignal::new(JobFilter::All),
            search: RwSignal::new(String::new()),
            menu: RwSignal::new(None),
            panel: RwSignal::new(None),
            busy: RwSignal::new(false),
            note: RwSignal::new(None),
            form: Form::new(),
        }
    }

    pub(crate) fn load_soon(self) {
        leptos::task::spawn_local(async move { self.load().await });
    }

    fn with_access<R>(self, root: bool, f: impl FnOnce(Access) -> R) -> R {
        let password = self.sv.sudo();
        if root {
            f(Access::Sudo {
                password: password.as_deref(),
            })
        } else {
            f(Access::User)
        }
    }

    /// Reads the host's jobs: as the user, then (when other users' crontabs
    /// are hidden and the host's sudo password is saved) as root.
    async fn load(self) {
        if self.sv.user.get_untracked().is_none()
            && let Some(Ok((t, _))) = self.sv.run("id -un".into()).await
        {
            let u = t.trim().to_string();
            if !u.is_empty() && !u.contains(char::is_whitespace) {
                self.sv.user.set(Some(u));
            }
        }
        let mut root = self.root.get_untracked();
        let mut text = None;
        for _ in 0..2 {
            let cmd = self.with_access(root, read_command);
            match self.sv.run(cmd).await {
                Some(Ok((t, _))) => text = Some(t),
                Some(Err(e)) => {
                    self.note.set(Some((e, true)));
                    return;
                }
                None => return,
            }
            let l = parse_list(text.as_deref().unwrap_or_default());
            if l.needs_sudo && !root && self.sv.sudo().is_some() {
                root = true;
                self.root.set(true);
                continue;
            }
            break;
        }
        if let Some(t) = text {
            let l = parse_list(&t);
            let _ = self.list.try_set(Some(l));
        }
    }

    /// Whether the change goes through sudo: a crontab of somebody else, a
    /// timer, and a `/etc/cron.d` file (root's, whoever its lines run as)
    /// do; Run now of a cron.d line only when it runs as somebody else.
    fn through_sudo(self, j: &Job, run_now: bool) -> bool {
        let me = self.sv.user.get_untracked();
        let owner = match &j.source {
            Source::Timer { .. } => return true,
            Source::Crontab { user } => user.as_str(),
            Source::CronD { .. } if !run_now => return true,
            Source::CronD { .. } => j.run_as.as_str(),
        };
        me.as_deref() != Some(owner)
    }

    /// Runs a write command: approved first (a rule may hold it), then
    /// run, logged, and the list read again.
    /// `text` is what an approver reads: the cron line, never the command.
    fn write(self, title: String, text: String, done: String, cmd: Result<String, JobError>) {
        let cmd = match cmd {
            Ok(c) => c,
            Err(e) => {
                if self.panel.get_untracked().is_some() {
                    self.form.error.set(Some(e.to_string()));
                } else {
                    self.note.set(Some((e.to_string(), true)));
                }
                return;
            }
        };
        let sv = self.sv;
        self.busy.set(true);
        self.note.set(Some((format!("{title}\u{2026}"), false)));
        let item = crate::approvals::Item::new(
            sv.workspace,
            sv.host,
            opnterm_web_core::proto::approvals::ActionKind::Service,
            &title,
        )
        .text(&text);
        let mut entry = crate::run_book::action(
            sv.ctx,
            RunKind::Service,
            &title,
            sv.workspace,
            sv.host,
            None,
        );
        leptos::task::spawn_local(async move {
            let approved = match crate::approvals::gate(sv.ctx, vec![item]).await {
                Ok(ids) => ids,
                Err(why) => {
                    self.note.set(Some((why, true)));
                    self.busy.set(false);
                    return;
                }
            };
            let Some(r) = sv.run(cmd).await else {
                return;
            };
            crate::approvals::ran(sv.ctx, approved);
            entry.action_result(&r, opnterm_web_core::browser::unix_ms());
            crate::run_book::log(sv.ctx, entry);
            let note = match r {
                Ok((_, Some(0) | None)) => {
                    self.panel.set(None);
                    (done, false)
                }
                // The line is not where it was: the crontab changed.
                Ok((_, Some(3))) => (
                    "That line changed on the host: reload the list.".to_string(),
                    true,
                ),
                Ok((text, status)) => (action_error(&text, status), true),
                Err(e) => (e, true),
            };
            if note.1 && self.panel.get_untracked().is_some() {
                self.form.error.set(Some(note.0.clone()));
            }
            self.note.set(Some(note));
            self.busy.set(false);
            self.load().await;
        });
    }

    fn run_now(self, j: Job) {
        let root = self.through_sudo(&j, true);
        let cmd = self.with_access(root, |a| run_now_command(&j, a));
        self.write(
            format!("Run {}", j.name),
            job_approval_text(&j),
            format!("Started {}.", j.name),
            cmd,
        );
    }

    fn pause(self, j: Job) {
        let root = self.through_sudo(&j, false);
        let cmd = self.with_access(root, |a| pause_command(&j, a));
        self.write(
            format!("Pause {}", j.name),
            job_approval_text(&j),
            format!("Paused {}.", j.name),
            cmd,
        );
    }

    fn resume(self, j: Job) {
        let root = self.through_sudo(&j, false);
        let cmd = self.with_access(root, |a| resume_command(&j, a));
        self.write(
            format!("Resume {}", j.name),
            job_approval_text(&j),
            format!("Resumed {}.", j.name),
            cmd,
        );
    }

    fn delete(self, j: Job) {
        let (title, body) = delete_confirm(&j);
        ask_then(Ask::new(&title, &body, "Delete", true), move || {
            let root = self.through_sudo(&j, false);
            let cmd = self.with_access(root, |a| delete_command(&j, a));
            self.write(
                format!("Delete {}", j.name),
                job_approval_text(&j),
                format!("Deleted {}.", j.name),
                cmd,
            );
        });
    }

    /// Edit: a crontab job in the panel; a cron.d file or a timer's unit
    /// opens in Files.
    fn edit(self, j: Job) {
        match &j.source {
            Source::Crontab { user } if j.editable() => {
                let s = ScheduleDraft::from_schedule(&j.schedule);
                self.form
                    .fill(&s, &j.name, &j.command, user == "root", j.alert);
                self.panel.set(Some(Some(j)));
            }
            Source::CronD { file } => self.open_in_files(file.clone()),
            Source::Timer { unit } => {
                let unit = unit.clone();
                let sv = self.sv;
                self.note
                    .set(Some((format!("Finding {unit}\u{2026}"), false)));
                leptos::task::spawn_local(async move {
                    let q = opnterm_web_core::core::tmux::shell_quote(&unit);
                    let cmd = format!(
                        "systemctl show -p FragmentPath {q} 2>/dev/null | sed 's/^FragmentPath=//'"
                    );
                    let found = match sv.run(cmd).await {
                        Some(Ok((t, _))) => t.trim().to_string(),
                        _ => String::new(),
                    };
                    let path = if found.starts_with('/') {
                        found
                    } else {
                        format!("/etc/systemd/system/{unit}")
                    };
                    self.note.set(None);
                    self.open_in_files(path);
                });
            }
            Source::Crontab { .. } => self
                .note
                .set(Some((JobError::NotCrontab.to_string(), true))),
        }
    }

    fn open_in_files(self, path: String) {
        crate::file_editor::open_path(self.sv.ctx, self.sv.workspace, self.sv.host, path);
    }

    fn new_job(self) {
        self.form
            .fill(&ScheduleDraft::default(), "", "", false, true);
        self.panel.set(Some(None));
    }

    /// "Add job" / "Save".
    fn submit(self) {
        let draft = match self.form.draft() {
            Ok(d) => d,
            Err(e) => return self.form.error.set(Some(e)),
        };
        if draft.name.is_empty() && draft.command.trim().is_empty() {
            return self
                .form
                .error
                .set(Some(JobError::EmptyCommand.to_string()));
        }
        self.form.error.set(None);
        match self.panel.get_untracked() {
            Some(Some(job)) => {
                let root = self.through_sudo(&job, false);
                let cmd = self.with_access(root, |a| edit_command(&job, &draft, a));
                let id = job
                    .id
                    .strip_prefix("opnterm:")
                    .map_or_else(new_job_id, str::to_string);
                self.write(
                    format!("Edit {}", job.name),
                    draft_approval_text(&draft, &id),
                    format!("Saved {}.", draft.name_or(&job.name)),
                    cmd,
                );
            }
            Some(None) => {
                let root = draft.run_as == RunAs::Root;
                let id = new_job_id();
                let cmd = self.with_access(root, |a| add_command(&draft, &id, a));
                let name = draft.name_or("the job");
                self.write(
                    format!("Add {name}"),
                    draft_approval_text(&draft, &id),
                    format!("Added {name}."),
                    cmd,
                );
            }
            None => {}
        }
    }
}

trait NameOr {
    fn name_or(&self, fallback: &str) -> String;
}

impl NameOr for JobDraft {
    fn name_or(&self, fallback: &str) -> String {
        if self.name.is_empty() {
            fallback.to_string()
        } else {
            self.name.clone()
        }
    }
}

/// The Scheduled jobs tab: the toolbar, the table and the panel.
pub(crate) fn jobs_view(jx: Jx) -> impl IntoView {
    // Read again every so often, for as long as the tab is shown.
    jx.load_soon();
    if let Ok(h) = set_interval_with_handle(move || jx.load_soon(), Duration::from_secs(20)) {
        on_cleanup(move || h.clear());
    }
    let counts = move || {
        jx.list
            .with(|l| l.as_ref().map(|l| counts_text(&l.jobs)))
            .unwrap_or_default()
    };
    let filters = JobFilter::ALL
        .into_iter()
        .map(|f| {
            view! {
                <button
                    type="button"
                    class="seg"
                    class:on=move || jx.filter.get() == f
                    on:click=move |_| jx.filter.set(f)
                >
                    {f.label()}
                </button>
            }
        })
        .collect_view();
    let table = move || {
        let Some(l) = jx.list.get() else {
            return view! { <p class="muted">"Reading the jobs\u{2026}"</p> }.into_any();
        };
        let now = l.now;
        let shown: Vec<Job> = shown_jobs(&l.jobs, jx.filter.get(), &jx.search.get())
            .into_iter()
            .cloned()
            .collect();
        let notes = view! {
            {l.needs_sudo.then(|| view! {
                <p class="muted small job-needs">
                    "needs sudo: other users\u{2019} crontabs can\u{2019}t be read. "
                    {if jx.root.get() {
                        "The saved sudo password was refused: check it in the host\u{2019}s editor."
                    } else {
                        NEEDS_SUDO_TEXT
                    }}
                </p>
            })}
            {(!l.last_known && !l.jobs.is_empty()).then(|| view! {
                <p class="muted small">
                    "Last runs are unknown: this host has no journal or syslog to read."
                </p>
            })}
        };
        let rows = if shown.is_empty() {
            view! {
                <tr><td colspan="6" class="muted">
                    {if l.jobs.is_empty() { "No scheduled jobs." } else { "No job matches." }}
                </td></tr>
            }
            .into_any()
        } else {
            shown
                .into_iter()
                .map(|j| job_row(jx, j, now))
                .collect_view()
                .into_any()
        };
        view! {
            <table class="t jobs-table">
                <thead>
                    <tr>
                        <th>"JOB"</th>
                        <th>"RUNS"</th>
                        <th>"FROM"</th>
                        <th>"LAST RUN"</th>
                        <th>"NEXT"</th>
                        <th></th>
                    </tr>
                </thead>
                <tbody>{rows}</tbody>
            </table>
            {notes}
        }
        .into_any()
    };
    view! {
        <div class="jobs-tab">
            <div class="jobs-bar">
                <input
                    type="text"
                    class="jobs-search"
                    placeholder="Search jobs"
                    aria-label="Search jobs"
                    prop:value=move || jx.search.get()
                    on:input=move |ev| jx.search.set(event_target_value(&ev))
                />
                <div class="segs">{filters}</div>
                <span class="spacer"></span>
                <span class="muted small jobs-counts">{counts}</span>
                <button type="button" class="small" on:click=move |_| jx.new_job()>
                    "+ New job"
                </button>
            </div>
            {move || jx.note.get().map(|(t, err)| view! {
                <p class=if err { "err small jobs-note" } else { "muted small jobs-note" } role="status">{t}</p>
            })}
            <div class="jobs-body">
                <div class="jobs-main">
                    {table}
                    <p class="muted small">
                        "Reads crontabs, /etc/cron.d and systemd timers. Results come from the journal and syslog."
                    </p>
                </div>
                {move || jx.panel.get().map(|editing| panel(jx, editing))}
            </div>
        </div>
    }
}

fn job_row(jx: Jx, j: Job, now: i64) -> impl IntoView {
    let key = row_key(&j);
    let failed = j.failed();
    let paused = j.paused;
    let dot = if failed {
        "svc-dot bad"
    } else if paused {
        "svc-dot"
    } else {
        "svc-dot ok"
    };
    let (last, next) = (j.last_text(now), j.next_text(now));
    let (words, from) = (j.schedule.words(), j.source.label());
    let main = j.clone();
    let primary = if paused {
        view! {
            <button
                type="button"
                class="secondary small job-resume"
                disabled=move || jx.busy.get()
                on:click=move |_| jx.resume(main.clone())
            >
                "Resume"
            </button>
        }
        .into_any()
    } else {
        view! {
            <button
                type="button"
                class="secondary small job-run"
                disabled=move || jx.busy.get()
                on:click=move |_| jx.run_now(main.clone())
            >
                "Run now"
            </button>
        }
        .into_any()
    };
    let open = {
        let key = key.clone();
        move || jx.menu.get().as_deref() == Some(key.as_str())
    };
    let toggle = {
        let key = key.clone();
        move |_| {
            let k = key.clone();
            jx.menu.update(|m| {
                *m = if m.as_deref() == Some(k.as_str()) {
                    None
                } else {
                    Some(k)
                }
            });
        }
    };
    let menu = {
        let (pj, ej, dj) = (j.clone(), j.clone(), j.clone());
        let editable = j.editable();
        move || {
            let (pj, ej, dj) = (pj.clone(), ej.clone(), dj.clone());
            view! {
                <div class="menu-backdrop" on:click=move |_| jx.menu.set(None)></div>
                <div class="job-menu" role="menu">
                    {(!paused).then(|| view! {
                        <button type="button" role="menuitem" class="menu-item job-pause"
                            on:click=move |_| { jx.menu.set(None); jx.pause(pj.clone()); }>
                            "Pause"
                        </button>
                    })}
                    <button type="button" role="menuitem" class="menu-item job-edit"
                        on:click=move |_| { jx.menu.set(None); jx.edit(ej.clone()); }>
                        {if editable { "Edit\u{2026}" } else { "Edit in Files" }}
                    </button>
                    {editable.then(|| view! {
                        <button type="button" role="menuitem" class="menu-item danger job-delete"
                            on:click=move |_| { jx.menu.set(None); jx.delete(dj.clone()); }>
                            "Delete"
                        </button>
                    })}
                </div>
            }
        }
    };
    view! {
        <tr class="job-row" class:failed=failed class:paused=paused data-job=j.name.clone()>
            <td>
                <span class=dot></span>
                <span class="job-name">{j.name.clone()}</span>
                <div class="muted small mono job-command">{j.command.clone()}</div>
            </td>
            <td class="job-words">{words}</td>
            <td class="muted small">{from}</td>
            <td class="job-last" class:err=failed>{last}</td>
            <td class="muted small">{next}</td>
            <td class="job-actions">
                {primary}
                <button
                    type="button"
                    class="ghost job-more"
                    aria-label=format!("More for {}", j.name)
                    aria-haspopup="menu"
                    on:click=toggle
                >
                    "\u{22ef}"
                </button>
                <Show when=open>{menu.clone()}</Show>
            </td>
        </tr>
    }
}

/// The New / Edit panel.
fn panel(jx: Jx, editing: Option<Job>) -> impl IntoView {
    let f = jx.form;
    let editing_job = editing.is_some();
    let who = editing.as_ref().map(|j| match &j.source {
        Source::Crontab { user } => user.clone(),
        _ => j.run_as.clone(),
    });
    let me = move || jx.sv.user.get().unwrap_or_else(|| "this user".to_string());
    let kind_chips = DraftKind::ALL
        .into_iter()
        .map(|k| {
            view! {
                <button
                    type="button"
                    class="seg"
                    class:on=move || f.kind.get() == k
                    on:click=move |_| f.kind.set(k)
                >
                    {k.label()}
                </button>
            }
        })
        .collect_view();
    let day_chips = move || {
        (f.kind.get() == DraftKind::Weekly).then(|| {
            view! {
                <div class="day-chips">
                    {DAY_CHIPS
                        .into_iter()
                        .map(|(label, d)| view! {
                            <button
                                type="button"
                                class="chip"
                                class:on=move || f.days.with(|x| x.contains(&d))
                                aria-pressed=move || f.days.with(|x| x.contains(&d)).to_string()
                                on:click=move |_| f.days.update(|x| {
                                    if let Some(i) = x.iter().position(|y| *y == d) {
                                        x.remove(i);
                                    } else {
                                        x.push(d);
                                    }
                                })
                            >
                                {label}
                            </button>
                        })
                        .collect_view()}
                </div>
            }
        })
    };
    let when = move || {
        match f.kind.get() {
        DraftKind::Custom => view! {
            <input
                type="text"
                class="mono"
                aria-label="Cron schedule"
                placeholder="*/15 * * * *"
                prop:value=move || f.custom.get()
                on:input=move |ev| f.custom.set(event_target_value(&ev))
            />
        }
        .into_any(),
        k => view! {
            <div class="job-at">
                {(k == DraftKind::Monthly).then(|| view! {
                    <span class="muted small">"on day"</span>
                    <input
                        type="text"
                        class="mono job-dom"
                        aria-label="Day of the month"
                        prop:value=move || f.day_of_month.get()
                        on:input=move |ev| f.day_of_month.set(event_target_value(&ev))
                    />
                })}
                <span class="muted small">{if k == DraftKind::Hourly { "at minute" } else { "at" }}</span>
                <input
                    type="text"
                    class="mono job-time"
                    aria-label="Time"
                    prop:value=move || f.time.get()
                    on:input=move |ev| f.time.set(event_target_value(&ev))
                />
            </div>
        }
        .into_any(),
    }
    };
    let preview = move || match f.preview() {
        Ok(c) => {
            view! { <span class="muted small">"cron: "</span><span class="job-cron">{c}</span> }
                .into_any()
        }
        Err(e) => view! { <span class="err small job-cron-err">{e}</span> }.into_any(),
    };
    let run_as = match who {
        Some(u) => view! {
            <div class="muted small">"Run as"</div>
            <div class="job-who">{u}</div>
        }
        .into_any(),
        None => view! {
            <div class="muted small">"Run as"</div>
            <div class="segs">
                <button type="button" class="seg" class:on=move || !f.root.get()
                    on:click=move |_| f.root.set(false)>
                    {me}
                </button>
                <button type="button" class="seg" class:on=move || f.root.get()
                    on:click=move |_| f.root.set(true)>
                    "root (sudo)"
                </button>
            </div>
        }
        .into_any(),
    };
    view! {
        <aside class="job-panel" aria-label="Scheduled job">
            <div class="job-panel-title">
                {if editing_job { "Edit scheduled job" } else { "New scheduled job" }}
            </div>
            <div class="muted small">"Name"</div>
            <input
                type="text"
                aria-label="Job name"
                prop:value=move || f.name.get()
                on:input=move |ev| f.name.set(event_target_value(&ev))
            />
            <div class="muted small">"Command"</div>
            <input
                type="text"
                class="mono"
                aria-label="Command"
                prop:value=move || f.command.get()
                on:input=move |ev| f.command.set(event_target_value(&ev))
            />
            <div class="muted small">"Runs"</div>
            <div class="segs">{kind_chips}</div>
            {day_chips}
            {when}
            <div class="mono job-preview">{preview}</div>
            {run_as}
            <label class="job-alert">
                <input
                    type="checkbox"
                    role="switch"
                    prop:checked=move || f.alert.get()
                    on:change=move |ev| f.alert.set(event_target_checked(&ev))
                />
                "Alert me if it fails"
            </label>
            <p class="muted small">"A failed run is recorded in the host's system log (opnterm-job)."</p>
            {move || f.error.get().map(|e| view! { <p class="err small job-error" role="alert">{e}</p> })}
            <div class="job-panel-actions">
                <button type="button" class="secondary" on:click=move |_| jx.panel.set(None)>
                    "Cancel"
                </button>
                <button
                    type="button"
                    class="job-submit"
                    disabled=move || jx.busy.get()
                    on:click=move |_| jx.submit()
                >
                    {if editing_job { "Save" } else { "Add job" }}
                </button>
            </div>
        </aside>
    }
}
