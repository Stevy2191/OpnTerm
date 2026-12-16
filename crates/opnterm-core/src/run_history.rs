// SPDX-License-Identifier: GPL-3.0-or-later
//! Run history (#19, #108): what was run, on which hosts, and how each
//! ended, with its log. A run is one [`RunEntry`]; its hosts are
//! [`RunTarget`]s. The same entry is the live model of a run in progress
//! (the Run view shows it as it changes) and the record kept afterwards.
//!
//! #19 keeps the last [`MAX_RUNS`] runs on the device ([`LocalHistory`]);
//! #108 syncs the same entries, end-to-end encrypted, so every field is
//! plain data and unknown kinds and states read back as `Other`.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::docker::{ContainerAction, ProjectAction, ResourceKind};
use crate::ids::{HostId, ScriptId, SnippetId, WorkspaceId};
use crate::services::ServiceAction;

/// Runs kept on the device.
pub const MAX_RUNS: usize = 100;
/// The most log kept per host; past it the start is dropped.
pub const MAX_TARGET_LOG: usize = 64 * 1024;
/// The most log kept over every run; past it the oldest runs lose theirs.
pub const MAX_TOTAL_LOG: usize = 3 * 1024 * 1024;
/// Hosts run at once unless the user says otherwise.
pub const DEFAULT_PARALLEL: usize = 4;
pub const MAX_PARALLEL: usize = 32;
/// Put at the start of a log whose beginning was dropped.
pub const CUT_MARK: &str = "[\u{2026} earlier output dropped]\n";

/// What kind of action a run was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    Script,
    Snippet,
    Docker,
    Service,
    Tunnel,
    Scheduled,
    /// An approval request (#110), listed from the server.
    Approval,
    /// A kind a newer app wrote.
    #[serde(other)]
    Other,
}

impl RunKind {
    pub fn label(self) -> &'static str {
        match self {
            RunKind::Script => "Script",
            RunKind::Snippet => "Snippet",
            RunKind::Docker => "Docker",
            RunKind::Service => "Service",
            RunKind::Tunnel => "Tunnel",
            RunKind::Scheduled => "Scheduled",
            RunKind::Approval => "Approval",
            RunKind::Other => "Other",
        }
    }
}

/// How one host's part of a run stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetState {
    Queued,
    Running,
    /// Finished with exit code 0 (or a device script that ended).
    Done,
    Failed,
    Cancelled,
    #[serde(other)]
    Other,
}

impl TargetState {
    pub fn label(self) -> &'static str {
        match self {
            TargetState::Queued => "Queued",
            TargetState::Running => "Running",
            TargetState::Done => "Done",
            TargetState::Failed => "Failed",
            TargetState::Cancelled => "Cancelled",
            TargetState::Other => "Unknown",
        }
    }

    /// Over: it will not change again.
    pub fn over(self) -> bool {
        !matches!(self, TargetState::Queued | TargetState::Running)
    }

    /// A colour role for the UIs: "ok", "bad", "busy" or "muted".
    pub fn tone(self) -> &'static str {
        match self {
            TargetState::Done => "ok",
            TargetState::Failed => "bad",
            TargetState::Running => "busy",
            _ => "muted",
        }
    }
}

/// One host's part of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTarget {
    #[serde(default)]
    pub host: Option<HostId>,
    pub name: String,
    pub state: TargetState,
    #[serde(default)]
    pub exit_code: Option<i64>,
    #[serde(default)]
    pub started_ms: Option<i64>,
    #[serde(default)]
    pub ended_ms: Option<i64>,
    /// What it printed (stdout and stderr together), at most
    /// [`MAX_TARGET_LOG`] bytes: the end is kept.
    #[serde(default)]
    pub log: String,
    /// Why it failed, when not its exit code ("Sign-in failed: ...").
    #[serde(default)]
    pub error: Option<String>,
    /// Files it wrote (names only).
    #[serde(default)]
    pub files: Vec<String>,
}

impl RunTarget {
    pub fn new(host: Option<HostId>, name: &str) -> RunTarget {
        RunTarget {
            host,
            name: name.to_string(),
            state: TargetState::Queued,
            exit_code: None,
            started_ms: None,
            ended_ms: None,
            log: String::new(),
            error: None,
            files: Vec::new(),
        }
    }

    pub fn start(&mut self, now_ms: i64) {
        self.state = TargetState::Running;
        self.started_ms = Some(now_ms);
    }

    /// Adds output to the log, dropping the start past [`MAX_TARGET_LOG`].
    pub fn append(&mut self, text: &str) {
        self.log.push_str(text);
        trim_log(&mut self.log, MAX_TARGET_LOG);
    }

    /// Ends with the command's exit code: 0 is done, anything else failed.
    /// `None` (the host did not say) is failed, as is a cancelled run's.
    pub fn exited(&mut self, code: Option<i64>, now_ms: i64) {
        if self.state.over() {
            return;
        }
        self.exit_code = code;
        self.state = if code == Some(0) {
            TargetState::Done
        } else {
            TargetState::Failed
        };
        if code.is_none() && self.error.is_none() {
            self.error = Some("The host did not give an exit code.".into());
        }
        self.ended_ms = Some(now_ms);
    }

    /// Ends successfully without an exit code (a device script).
    pub fn done(&mut self, now_ms: i64) {
        if !self.state.over() {
            self.state = TargetState::Done;
            self.ended_ms = Some(now_ms);
        }
    }

    pub fn fail(&mut self, why: &str, now_ms: i64) {
        if !self.state.over() {
            self.state = TargetState::Failed;
            self.error = Some(why.to_string());
            self.ended_ms = Some(now_ms);
        }
    }

    pub fn cancel(&mut self, now_ms: i64) {
        if !self.state.over() {
            if self.state == TargetState::Running {
                self.ended_ms = Some(now_ms);
            }
            self.state = TargetState::Cancelled;
        }
    }

    /// How long it ran, in milliseconds (so far, while running).
    pub fn duration_ms(&self, now_ms: i64) -> Option<i64> {
        let start = self.started_ms?;
        Some((self.ended_ms.unwrap_or(now_ms) - start).max(0))
    }

    /// The status line of a row: "Done · exit 0 · 3.2 s".
    pub fn summary(&self, now_ms: i64) -> String {
        let mut parts = vec![self.state.label().to_string()];
        if let Some(c) = self.exit_code {
            parts.push(format!("exit {c}"));
        }
        if let Some(d) = self.duration_ms(now_ms) {
            parts.push(duration_text(d));
        }
        parts.join(" \u{b7} ")
    }
}

/// How a script last went on one host, for the library's "Last run".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastRun {
    pub host: Option<HostId>,
    pub name: String,
    /// "ok", "exit 100", "failed", "cancelled", "running", "queued".
    pub text: String,
    /// It finished well.
    pub ok: bool,
    /// It has not finished.
    pub live: bool,
    pub at_ms: i64,
}

/// The newest run of `script` on each host that has had one, newest
/// first. Hosts are told apart by id, else by name.
pub fn last_runs<'a>(
    runs: impl IntoIterator<Item = &'a RunEntry>,
    script: ScriptId,
) -> Vec<LastRun> {
    let mut best: Vec<(String, LastRun)> = Vec::new();
    for run in runs.into_iter().filter(|r| r.script == Some(script)) {
        for t in &run.targets {
            let at_ms = t.started_ms.unwrap_or(run.started_ms);
            let key = t
                .host
                .map_or_else(|| format!("n:{}", t.name), |h| format!("h:{}", h.0));
            let (text, ok) = match t.state {
                TargetState::Done => ("ok".to_string(), true),
                TargetState::Failed => (
                    t.exit_code
                        .map_or_else(|| "failed".to_string(), |c| format!("exit {c}")),
                    false,
                ),
                TargetState::Cancelled => ("cancelled".to_string(), false),
                TargetState::Running => ("running".to_string(), false),
                TargetState::Queued => ("queued".to_string(), false),
                TargetState::Other => ("unknown".to_string(), false),
            };
            let entry = LastRun {
                host: t.host,
                name: t.name.clone(),
                text,
                ok,
                live: matches!(t.state, TargetState::Running | TargetState::Queued),
                at_ms,
            };
            match best.iter_mut().find(|(k, _)| *k == key) {
                Some((_, old)) if old.at_ms >= at_ms => {}
                Some((_, old)) => *old = entry,
                None => best.push((key, entry)),
            }
        }
    }
    let mut out: Vec<LastRun> = best.into_iter().map(|(_, l)| l).collect();
    out.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then_with(|| a.name.cmp(&b.name)));
    out
}

/// "850 ms", "3.2 s", "4 min 5 s", "1 h 2 min".
pub fn duration_text(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1000.0)
    } else if ms < 3_600_000 {
        format!("{} min {} s", ms / 60_000, (ms / 1000) % 60)
    } else {
        format!("{} h {} min", ms / 3_600_000, (ms / 60_000) % 60)
    }
}

/// Drops the start of `log` so it is at most `max` bytes (plus the
/// [`CUT_MARK`]), cutting at a line start where one is near.
pub(crate) fn trim_log(log: &mut String, max: usize) {
    if log.len() <= max {
        return;
    }
    let body = log.strip_prefix(CUT_MARK).unwrap_or(log);
    let mut cut = body.len() - max.saturating_sub(CUT_MARK.len());
    while !body.is_char_boundary(cut) {
        cut += 1;
    }
    // A whole line if the next line starts within 200 bytes.
    if let Some(nl) = body[cut..].find('\n')
        && nl < 200
    {
        cut += nl + 1;
    }
    *log = format!("{CUT_MARK}{}", &body[cut..]);
}

/// How a whole run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Done,
    /// Some hosts failed or were cancelled, others not.
    Partial,
    Failed,
    Cancelled,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Running => "Running",
            Outcome::Done => "Done",
            Outcome::Partial => "Partly failed",
            Outcome::Failed => "Failed",
            Outcome::Cancelled => "Cancelled",
        }
    }

    pub fn tone(self) -> &'static str {
        match self {
            Outcome::Done => "ok",
            Outcome::Failed | Outcome::Partial => "bad",
            Outcome::Running => "busy",
            Outcome::Cancelled => "muted",
        }
    }
}

/// One run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEntry {
    pub id: Uuid,
    pub kind: RunKind,
    /// What ran: the script's or snippet's name, or the action.
    pub title: String,
    /// More about it: "Bash, with sudo".
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub workspace: Option<WorkspaceId>,
    #[serde(default)]
    pub script: Option<ScriptId>,
    /// The device it was started on ("Steve's MacBook", "Web", "Phone").
    #[serde(default)]
    pub device: String,
    pub started_ms: i64,
    #[serde(default)]
    pub ended_ms: Option<i64>,
    pub targets: Vec<RunTarget>,
    /// Stop starting hosts: Cancel was pressed.
    #[serde(default)]
    pub cancelled: bool,
    /// What Run again does (scripts use `script` and the targets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<Again>,
}

/// What a run did, enough to do it again (#108). Never holds a secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Again {
    /// A snippet typed into the hosts' terminals.
    Snippet {
        snippet: SnippetId,
    },
    Container {
        name: String,
        action: ContainerAction,
    },
    Project {
        name: String,
        action: ProjectAction,
    },
    Prune {
        kind: ResourceKind,
    },
    Service {
        unit: String,
        action: ServiceAction,
    },
    /// The host's port forwards, running without a tab.
    Tunnel,
    /// The host's tunnels on the server, set to these forwards
    /// ("host:port" each; none removes them).
    ServerTunnels {
        forwards: Vec<String>,
    },
    /// A scheduled snippet's run on the server: Run now on that schedule.
    /// Only in the entries made from the server's run list, never sent.
    Schedule {
        schedule: Uuid,
    },
    /// One a newer app wrote.
    #[serde(other)]
    Other,
}
impl RunEntry {
    pub fn new(kind: RunKind, title: &str, targets: Vec<RunTarget>, now_ms: i64) -> RunEntry {
        RunEntry {
            id: Uuid::new_v4(),
            kind,
            title: title.to_string(),
            detail: String::new(),
            workspace: None,
            script: None,
            device: String::new(),
            started_ms: now_ms,
            ended_ms: None,
            targets,
            cancelled: false,
            again: None,
        }
    }

    /// An action on one host (Docker, Services, a tunnel), running from
    /// `now_ms`.
    #[allow(clippy::too_many_arguments)]
    pub fn action(
        kind: RunKind,
        title: &str,
        workspace: WorkspaceId,
        host: HostId,
        host_name: &str,
        device: &str,
        again: Option<Again>,
        now_ms: i64,
    ) -> RunEntry {
        let mut t = RunTarget::new(Some(host), host_name);
        t.start(now_ms);
        let mut e = RunEntry::new(kind, title, vec![t], now_ms);
        e.workspace = Some(workspace);
        e.device = device.to_string();
        e.again = again;
        e
    }

    /// Ends a one-host action with how its command went: its output and
    /// exit status (none: it did not say, taken as done), or why it did not
    /// run.
    pub fn action_result(&mut self, result: &Result<(String, Option<u32>), String>, now_ms: i64) {
        if let Some(t) = self.targets.first_mut() {
            match result {
                Ok((out, status)) => {
                    t.append(out);
                    match status {
                        Some(code) => t.exited(Some(i64::from(*code)), now_ms),
                        None => t.done(now_ms),
                    }
                }
                Err(why) => t.fail(why, now_ms),
            }
        }
        self.finish_if_over(now_ms);
    }

    /// Ends a one-host action that has no command (a tunnel stopping):
    /// done, or failed with why.
    pub fn action_ended(&mut self, failed: Option<&str>, now_ms: i64) {
        for t in &mut self.targets {
            match failed {
                Some(why) => t.fail(why, now_ms),
                None => t.done(now_ms),
            }
        }
        self.finish_if_over(now_ms);
    }

    pub fn outcome(&self) -> Outcome {
        let states: Vec<TargetState> = self.targets.iter().map(|t| t.state).collect();
        if states.iter().any(|s| !s.over()) {
            return Outcome::Running;
        }
        let done = states.iter().filter(|s| **s == TargetState::Done).count();
        let cancelled = states
            .iter()
            .filter(|s| **s == TargetState::Cancelled)
            .count();
        if done == states.len() {
            Outcome::Done
        } else if cancelled == states.len() || (self.cancelled && done + cancelled == states.len())
        {
            Outcome::Cancelled
        } else if done == 0 {
            Outcome::Failed
        } else {
            Outcome::Partial
        }
    }

    /// The hosts to start now, with at most `parallel` running: the first
    /// queued ones, none once cancelled.
    pub fn startable(&self, parallel: usize) -> Vec<usize> {
        if self.cancelled {
            return Vec::new();
        }
        let running = self
            .targets
            .iter()
            .filter(|t| t.state == TargetState::Running)
            .count();
        let room = parallel.clamp(1, MAX_PARALLEL).saturating_sub(running);
        self.targets
            .iter()
            .enumerate()
            .filter(|(_, t)| t.state == TargetState::Queued)
            .map(|(i, _)| i)
            .take(room)
            .collect()
    }

    /// Cancel: queued hosts will not start; running ones are marked
    /// cancelled (the caller stops them).
    pub fn cancel(&mut self, now_ms: i64) {
        self.cancelled = true;
        for t in &mut self.targets {
            t.cancel(now_ms);
        }
        self.finish_if_over(now_ms);
    }

    /// Sets `ended_ms` once every host is over.
    pub fn finish_if_over(&mut self, now_ms: i64) {
        if self.ended_ms.is_none() && self.targets.iter().all(|t| t.state.over()) {
            self.ended_ms = Some(now_ms);
        }
    }

    /// "3 done, 1 failed" (the states that have hosts, in a fixed order).
    pub fn counts_text(&self) -> String {
        let order = [
            TargetState::Running,
            TargetState::Queued,
            TargetState::Done,
            TargetState::Failed,
            TargetState::Cancelled,
        ];
        order
            .iter()
            .filter_map(|s| {
                let n = self.targets.iter().filter(|t| t.state == *s).count();
                (n > 0).then(|| format!("{n} {}", s.label().to_lowercase()))
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub(crate) fn log_bytes(&self) -> usize {
        self.targets.iter().map(|t| t.log.len()).sum()
    }
}

/// The runs kept on this device: newest first, at most [`MAX_RUNS`], with
/// at most [`MAX_TOTAL_LOG`] of logs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalHistory {
    pub runs: Vec<RunEntry>,
}

impl LocalHistory {
    /// Adds `run`, or replaces the run with its id; then trims.
    pub fn put(&mut self, run: RunEntry) {
        match self.runs.iter().position(|r| r.id == run.id) {
            Some(i) => self.runs[i] = run,
            None => self.runs.insert(0, run),
        }
        self.runs.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
        self.runs.truncate(MAX_RUNS);
        let mut total: usize = self.runs.iter().map(RunEntry::log_bytes).sum();
        for r in self.runs.iter_mut().rev() {
            if total <= MAX_TOTAL_LOG {
                break;
            }
            for t in &mut r.targets {
                if !t.log.is_empty() {
                    total -= t.log.len();
                    t.log = CUT_MARK.to_string();
                    total += t.log.len();
                }
            }
        }
    }

    pub fn get(&self, id: Uuid) -> Option<&RunEntry> {
        self.runs.iter().find(|r| r.id == id)
    }

    pub fn remove(&mut self, id: Uuid) {
        self.runs.retain(|r| r.id != id);
    }

    pub fn clear(&mut self) {
        self.runs.clear();
    }

    /// Reads a saved history; a damaged one reads as empty. Runs that were
    /// still going when the app stopped read as cancelled.
    pub fn from_json(text: &str) -> LocalHistory {
        let mut h: LocalHistory = serde_json::from_str(text).unwrap_or_default();
        for r in &mut h.runs {
            if r.ended_ms.is_none() {
                let end = r
                    .targets
                    .iter()
                    .filter_map(|t| t.ended_ms.or(t.started_ms))
                    .max()
                    .unwrap_or(r.started_ms);
                for t in &mut r.targets {
                    if !t.state.over() {
                        t.error = Some("The app closed during the run.".into());
                    }
                    t.cancel(end);
                }
                r.ended_ms = Some(end);
            }
        }
        h
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"runs\":[]}".into())
    }
}
