// SPDX-License-Identifier: GPL-3.0-or-later
//! The Scheduled jobs tool on the phone (page 6): a host's cron jobs and
//! systemd timers over a command connection ([`Core::open_tmux`] opens
//! one), filtered and searched; add, edit, pause, resume, delete and Run
//! now; root through the host's sudo password (read here, never handed to
//! the app). Built and read by `opnterm_core::scheduled_jobs`, as on the
//! desktop and the web. Blocking: call them off the main thread.

use std::sync::Arc;

use opnterm_core::run_history::RunKind;
use opnterm_core::scheduled_jobs::{
    Access, DraftKind, Job, JobDraft, JobFilter, JobList, LastRun, RunAs, Schedule, ScheduleDraft,
    Source, add_command, counts_text, delete_command, delete_confirm, draft_approval_text,
    edit_command, failed_jobs_probe, job_approval_text, new_job_id, parse_failed, parse_list,
    pause_command, read_command, resume_command, run_now_command, shown_jobs, when_text,
};
use opnterm_core::services::{action_error, needs_password};

use crate::core::Core;
use crate::error::MobileError;
use crate::session::Session;

/// One scheduled job of a host. Hand it back unchanged to pause, resume,
/// edit, delete or run it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JobInfo {
    pub id: String,
    pub name: String,
    pub command: String,
    /// "every day at 2:00".
    pub schedule_words: String,
    /// The cron text ("0 2 * * *"), for the Edit sheet.
    pub schedule_expr: String,
    /// "crontab", "crond" or "timer".
    pub source_kind: String,
    /// "root · crontab", "/etc/cron.d", "systemd timer".
    pub source_label: String,
    /// The crontab's user, the cron.d file or the timer's unit.
    pub source_name: String,
    pub run_as: String,
    pub paused: bool,
    /// "Alert me if it fails" (crontab jobs; others follow the host).
    pub alert: bool,
    pub failed: bool,
    /// Pause, Resume, Delete and Edit in the sheet: crontab jobs only.
    pub editable: bool,
    /// "Today 2:00 · ok 3m 12s", "unknown".
    pub last_text: String,
    /// "Tomorrow 2:00", or a dash.
    pub next_text: String,
    // What the write commands look for (opaque to the app).
    pub raw: Option<String>,
    pub occurrence: u32,
    pub last_at: Option<i64>,
    pub last_ok: Option<bool>,
    pub last_exit: Option<i32>,
    pub last_took: Option<u32>,
    pub next_at: Option<i64>,
}

impl JobInfo {
    fn of(j: &Job, now: i64) -> JobInfo {
        let (source_kind, source_name) = match &j.source {
            Source::Crontab { user } => ("crontab", user.clone()),
            Source::CronD { file } => ("crond", file.clone()),
            Source::Timer { unit } => ("timer", unit.clone()),
        };
        JobInfo {
            id: j.id.clone(),
            name: j.name.clone(),
            command: j.command.clone(),
            schedule_words: j.schedule.words(),
            schedule_expr: j.schedule.expr(),
            source_kind: source_kind.into(),
            source_label: j.source.label(),
            source_name,
            run_as: j.run_as.clone(),
            paused: j.paused,
            alert: j.alert,
            failed: j.failed(),
            editable: j.editable(),
            last_text: j.last_text(now),
            next_text: j.next_text(now),
            raw: j.raw.clone(),
            occurrence: j.occurrence,
            last_at: j.last.as_ref().map(|l| l.at),
            last_ok: j.last.as_ref().and_then(|l| l.ok),
            last_exit: j.last.as_ref().and_then(|l| l.exit),
            last_took: j.last.as_ref().and_then(|l| l.took),
            next_at: j.next,
        }
    }

    fn job(&self) -> Job {
        let schedule = match self.source_kind.as_str() {
            "timer" => Schedule::Timer {
                words: self.schedule_words.clone(),
                expr: self.schedule_expr.clone(),
            },
            _ => Schedule::parse(&self.schedule_expr)
                .unwrap_or_else(|_| Schedule::Raw(self.schedule_expr.clone())),
        };
        Job {
            id: self.id.clone(),
            name: self.name.clone(),
            command: self.command.clone(),
            schedule,
            source: match self.source_kind.as_str() {
                "timer" => Source::Timer {
                    unit: self.source_name.clone(),
                },
                "crond" => Source::CronD {
                    file: self.source_name.clone(),
                },
                _ => Source::Crontab {
                    user: self.source_name.clone(),
                },
            },
            run_as: self.run_as.clone(),
            paused: self.paused,
            alert: self.alert,
            last: self.last_at.map(|at| LastRun {
                at,
                ok: self.last_ok,
                exit: self.last_exit,
                took: self.last_took,
            }),
            next: self.next_at,
            raw: self.raw.clone(),
            occurrence: self.occurrence,
        }
    }
}

/// What reading the host gave.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JobsListing {
    pub jobs: Vec<JobInfo>,
    /// Other users' crontabs need the host's sudo password: ask again
    /// with `as_root`.
    pub needs_sudo: bool,
    /// A journal or syslog was read; otherwise last runs say "unknown".
    pub last_known: bool,
    pub has_timers: bool,
    /// "1 failed · 1 paused", or empty.
    pub counts: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum JobsFilter {
    All,
    Failed,
    Paused,
}

impl From<JobsFilter> for JobFilter {
    fn from(f: JobsFilter) -> Self {
        match f {
            JobsFilter::All => JobFilter::All,
            JobsFilter::Failed => JobFilter::Failed,
            JobsFilter::Paused => JobFilter::Paused,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum JobsKind {
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Custom,
}

impl From<JobsKind> for DraftKind {
    fn from(k: JobsKind) -> Self {
        match k {
            JobsKind::Hourly => DraftKind::Hourly,
            JobsKind::Daily => DraftKind::Daily,
            JobsKind::Weekly => DraftKind::Weekly,
            JobsKind::Monthly => DraftKind::Monthly,
            JobsKind::Custom => DraftKind::Custom,
        }
    }
}

impl From<DraftKind> for JobsKind {
    fn from(k: DraftKind) -> Self {
        match k {
            DraftKind::Hourly => JobsKind::Hourly,
            DraftKind::Daily => JobsKind::Daily,
            DraftKind::Weekly => JobsKind::Weekly,
            DraftKind::Monthly => JobsKind::Monthly,
            DraftKind::Custom => JobsKind::Custom,
        }
    }
}

/// What the New / Edit sheet collects. `days` are cron weekday numbers
/// (Monday 1 … Saturday 6, Sunday 0).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JobInput {
    pub name: String,
    pub command: String,
    pub kind: JobsKind,
    pub days: Vec<u8>,
    pub hour: u8,
    pub minute: u8,
    pub day_of_month: u8,
    pub custom: String,
    /// Run as root (through the host's sudo password); new jobs only.
    pub as_root: bool,
    /// "Alert me if it fails", kept in the crontab line.
    pub alert: bool,
}

impl JobInput {
    fn schedule(&self) -> ScheduleDraft {
        ScheduleDraft {
            kind: self.kind.into(),
            days: self.days.clone(),
            hour: self.hour,
            minute: self.minute,
            day_of_month: self.day_of_month,
            custom: self.custom.clone(),
        }
    }

    fn draft(&self) -> JobDraft {
        JobDraft {
            name: self.name.clone(),
            command: self.command.clone(),
            schedule: self.schedule(),
            run_as: if self.as_root {
                RunAs::Root
            } else {
                RunAs::User
            },
            alert: self.alert,
        }
    }
}

/// The sheet's values for an existing job.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JobInputDefaults {
    pub kind: JobsKind,
    pub days: Vec<u8>,
    pub hour: u8,
    pub minute: u8,
    pub day_of_month: u8,
    pub custom: String,
}

/// The "cron: 0 4 * * 0" line of the sheet; an error says what is wrong.
#[uniffi::export]
pub fn job_cron_preview(input: JobInput) -> Result<String, MobileError> {
    input
        .schedule()
        .cron()
        .map_err(|e| MobileError::Invalid(e.to_string()))
}

/// A cron schedule in plain words ("every day at 2:00").
#[uniffi::export]
pub fn job_schedule_words(cron: String) -> Result<String, MobileError> {
    Schedule::parse(&cron)
        .map(|s| s.words())
        .map_err(|e| MobileError::Invalid(e.to_string()))
}

/// The Edit sheet's starting values for `job`.
#[uniffi::export]
pub fn job_input_defaults(job: JobInfo) -> JobInputDefaults {
    let d = ScheduleDraft::from_schedule(&job.job().schedule);
    JobInputDefaults {
        kind: d.kind.into(),
        days: d.days,
        hour: d.hour,
        minute: d.minute,
        day_of_month: d.day_of_month,
        custom: d.custom,
    }
}

/// The jobs to show: those the filter and the search keep, in the
/// host's order.
#[uniffi::export]
pub fn jobs_shown(all: Vec<JobInfo>, filter: JobsFilter, search: String) -> Vec<JobInfo> {
    let list: Vec<Job> = all.iter().map(JobInfo::job).collect();
    let keep: Vec<String> = shown_jobs(&list, filter.into(), &search)
        .into_iter()
        .map(|j| j.id.clone())
        .collect();
    all.into_iter().filter(|j| keep.contains(&j.id)).collect()
}

/// "Delete Nightly backup?" and what happens.
#[uniffi::export]
pub fn job_delete_confirm(job: JobInfo) -> Vec<String> {
    let (title, body) = delete_confirm(&job.job());
    vec![title, body]
}

/// What an approver reads for a write to `job`: its cron line (never the
/// shell command, which can hold the sudo password).
#[uniffi::export]
pub fn job_approval_line(job: JobInfo) -> String {
    job_approval_text(&job.job())
}

/// What an approver reads for adding `input` (a new job) or saving it over
/// `job`: the cron line it makes. An error says what is wrong with the
/// input, before anything is asked.
#[uniffi::export]
pub fn job_input_line(input: JobInput, job: Option<JobInfo>) -> Result<String, MobileError> {
    let id = job
        .as_ref()
        .and_then(|j| j.id.strip_prefix("opnterm:").map(str::to_string))
        .unwrap_or_else(new_job_id);
    let draft = input.draft();
    opnterm_core::scheduled_jobs::job_line(&draft, &id)
        .map_err(|e| MobileError::Invalid(e.to_string()))?;
    Ok(draft_approval_text(&draft, &id))
}

/// "Today 2:00" for `at` seen from `now` (a listing's host seconds).
#[uniffi::export]
pub fn job_when_text(at: i64, now: i64) -> String {
    when_text(at, now)
}

/// A short id for a new job (the app passes it to `job_add`).
#[uniffi::export]
pub fn job_new_id() -> String {
    new_job_id()
}

/// The failed jobs `failed_jobs_probe`'s output lists (names).
#[uniffi::export]
pub fn jobs_failed_names(output: String) -> Vec<String> {
    parse_failed(&output).into_iter().map(|f| f.name).collect()
}

/// The command the failed-jobs check runs (the server and the desktop
/// run it; exported for completeness).
#[uniffi::export]
pub fn jobs_failed_probe_command() -> String {
    failed_jobs_probe()
}

impl Core {
    /// Runs a write command, kept in the run history as a Service action
    /// (the same as on the desktop and the web); what to say, or the reason
    /// it failed.
    fn job_run(
        &self,
        session: &Session,
        host_id: &str,
        title: &str,
        cmd: Result<String, opnterm_core::scheduled_jobs::JobError>,
        done: String,
    ) -> Result<String, MobileError> {
        let cmd = cmd.map_err(|e| MobileError::Invalid(e.to_string()))?;
        let entry = self.run_action(RunKind::Service, title, host_id, None);
        let r = session.exec(&cmd);
        if let Some(mut e) = entry {
            let kept = match &r {
                Ok(ran) => Ok(ran.clone()),
                Err(err) => Err(err.to_string()),
            };
            e.action_result(&kept, opnterm_state::now_ms());
            self.log_run(e);
        }
        match r? {
            (_, Some(0) | None) => Ok(done),
            (text, status) => Err(MobileError::Invalid(if needs_password(&text) {
                opnterm_core::services::NEEDS_SUDO_TEXT.to_string()
            } else {
                action_error(&text, status)
            })),
        }
    }

    fn job_password(&self, host_id: &str) -> Result<Option<String>, MobileError> {
        Ok(self
            .host_about(host_id)?
            .sudo_password
            .map(|p| p.expose().to_string()))
    }
}

#[uniffi::export]
impl Core {
    /// The host's scheduled jobs on `session`'s host. `as_root`: through
    /// the host's sudo password, to read every user's crontab. Never an
    /// error for what the host lacks (no journal, no crontab, no sudo):
    /// see `JobsListing`.
    pub fn jobs_list(
        &self,
        session: Arc<Session>,
        host_id: String,
        as_root: bool,
    ) -> Result<JobsListing, MobileError> {
        let password = if as_root {
            self.job_password(&host_id)?
        } else {
            None
        };
        let access = if as_root {
            Access::Sudo {
                password: password.as_deref(),
            }
        } else {
            Access::User
        };
        let (text, _) = session.exec(&read_command(access))?;
        let list: JobList = parse_list(&text);
        Ok(JobsListing {
            counts: counts_text(&list.jobs),
            jobs: list.jobs.iter().map(|j| JobInfo::of(j, list.now)).collect(),
            needs_sudo: list.needs_sudo,
            last_known: list.last_known,
            has_timers: list.has_timers,
        })
    }

    /// Adds a job; returns what to say.
    pub fn job_add(
        &self,
        session: Arc<Session>,
        host_id: String,
        input: JobInput,
    ) -> Result<String, MobileError> {
        let pw = self.job_password(&host_id)?;
        let access = Access::Sudo {
            password: pw.as_deref(),
        };
        let draft = input.draft();
        let cmd = add_command(&draft, &new_job_id(), access);
        self.job_run(
            &session,
            &host_id,
            &format!("Add {}", draft.name),
            cmd,
            format!("Added {}.", draft.name),
        )
    }

    /// Changes `job` (a crontab job) to `input`.
    pub fn job_edit(
        &self,
        session: Arc<Session>,
        host_id: String,
        job: JobInfo,
        input: JobInput,
    ) -> Result<String, MobileError> {
        let pw = self.job_password(&host_id)?;
        let access = Access::Sudo {
            password: pw.as_deref(),
        };
        let cmd = edit_command(&job.job(), &input.draft(), access);
        self.job_run(
            &session,
            &host_id,
            &format!("Edit {}", job.name),
            cmd,
            format!("Saved {}.", input.name),
        )
    }

    pub fn job_pause(
        &self,
        session: Arc<Session>,
        host_id: String,
        job: JobInfo,
    ) -> Result<String, MobileError> {
        let pw = self.job_password(&host_id)?;
        let cmd = pause_command(
            &job.job(),
            Access::Sudo {
                password: pw.as_deref(),
            },
        );
        self.job_run(
            &session,
            &host_id,
            &format!("Pause {}", job.name),
            cmd,
            format!("Paused {}.", job.name),
        )
    }

    pub fn job_resume(
        &self,
        session: Arc<Session>,
        host_id: String,
        job: JobInfo,
    ) -> Result<String, MobileError> {
        let pw = self.job_password(&host_id)?;
        let cmd = resume_command(
            &job.job(),
            Access::Sudo {
                password: pw.as_deref(),
            },
        );
        self.job_run(
            &session,
            &host_id,
            &format!("Resume {}", job.name),
            cmd,
            format!("Resumed {}.", job.name),
        )
    }

    /// Deletes a crontab job (the app asks first: `job_delete_confirm`).
    pub fn job_delete(
        &self,
        session: Arc<Session>,
        host_id: String,
        job: JobInfo,
    ) -> Result<String, MobileError> {
        let pw = self.job_password(&host_id)?;
        let cmd = delete_command(
            &job.job(),
            Access::Sudo {
                password: pw.as_deref(),
            },
        );
        self.job_run(
            &session,
            &host_id,
            &format!("Delete {}", job.name),
            cmd,
            format!("Deleted {}.", job.name),
        )
    }

    /// Starts the job now, in the background.
    pub fn job_run_now(
        &self,
        session: Arc<Session>,
        host_id: String,
        job: JobInfo,
    ) -> Result<String, MobileError> {
        let pw = self.job_password(&host_id)?;
        let cmd = run_now_command(
            &job.job(),
            Access::Sudo {
                password: pw.as_deref(),
            },
        );
        self.job_run(
            &session,
            &host_id,
            &format!("Run {}", job.name),
            cmd,
            format!("Started {}.", job.name),
        )
    }
}
