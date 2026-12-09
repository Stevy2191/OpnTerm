// SPDX-License-Identifier: GPL-3.0-or-later
//! The Docker tool (#106): commands run over a host's SSH connection with
//! the `docker` command (no agent), and what they print read back, for the
//! desktop, the web page and the phone alike. Containers with their state,
//! uptime, ports and use, grouped by Compose project; their actions and the
//! projects'; a container's logs, live stats, inspect and shell; images,
//! volumes and networks with what uses them, and prune.
//!
//! Docker runs as the user, or through `sudo` with the host's sudo password
//! ([`Access`]) when the user may not use it: a client tries as the user
//! first and switches when [`denied`] says so and a password is saved.

use serde_json::Value;

use crate::services::{as_root, sh};
use crate::tmux::shell_quote;

/// The exit status of a command when the host has no `docker`.
pub const NO_DOCKER_STATUS: u32 = 127;
pub const NO_DOCKER_TEXT: &str = "Docker is not installed on this host (no docker command).";
/// Shown when the user may not use Docker and no sudo password is saved.
pub const NO_PERMISSION_TEXT: &str = "This user may not use Docker. Save the host's sudo password in \
     its editor (About > Sudo password) to use sudo docker, or add the user to the docker group.";
/// Log lines asked for at most.
pub const MAX_LOG_LINES: u32 = 5000;
pub const DEFAULT_LOG_LINES: u32 = 200;

const MARK: &str = "@@opnterm-docker@@";

/// How `docker` runs: as the user, or through sudo with this password.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Access {
    pub sudo: Option<String>,
}

impl Access {
    pub fn user() -> Self {
        Access { sudo: None }
    }

    pub fn sudo(password: &str) -> Self {
        Access {
            sudo: Some(password.to_string()),
        }
    }

    /// `docker <args>` (args already quoted), as this access runs it.
    fn docker(&self, args: &str) -> String {
        let cmd = format!("docker {args}");
        match &self.sudo {
            None => cmd,
            Some(p) => as_root(&cmd, Some(p)),
        }
    }
}

/// `body` in `sh -c`, after checking that `docker` is there.
fn run(body: &str) -> String {
    sh(&format!(
        "command -v docker >/dev/null 2>&1 || exit {NO_DOCKER_STATUS}; {body}"
    ))
}

/// The user may not use Docker (the daemon's socket refused them, or sudo
/// wants a password it did not get).
pub fn denied(out: &str) -> bool {
    let o = out.to_lowercase();
    (o.contains("permission denied") && o.contains("docker"))
        || crate::services::needs_password(out)
}

/// A container's id or name, as Docker allows them: safe to put in a
/// command (quoted all the same).
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 256
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// What to say when a command failed: the needs-sudo or no-Docker text,
/// else its last line.
pub fn error_text(out: &str, status: Option<u32>) -> String {
    if status == Some(NO_DOCKER_STATUS) {
        return NO_DOCKER_TEXT.into();
    }
    if denied(out) {
        return NO_PERMISSION_TEXT.into();
    }
    out.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("it failed with no message")
        .chars()
        .take(300)
        .collect()
}

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// `a,b,c` as a list (Docker's `Mounts`, `Networks` and `Labels` columns).
fn list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

/// Each line of `out` that is a JSON object.
fn objects(out: &str) -> impl Iterator<Item = Value> + '_ {
    out.lines()
        .filter(|l| l.trim_start().starts_with('{'))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(Value::is_object)
}

// ----- containers -----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContainerState {
    Running,
    Healthy,
    Unhealthy,
    /// Still starting its health check.
    Starting,
    Restarting,
    Paused,
    Exited(i32),
    Created,
    Dead,
    Other(String),
}

impl ContainerState {
    /// From `docker ps`'s `State` and `Status` columns.
    pub fn read(state: &str, status: &str) -> Self {
        let s = status.to_lowercase();
        match state.to_lowercase().as_str() {
            "running" if s.contains("(unhealthy)") => ContainerState::Unhealthy,
            "running" if s.contains("(healthy)") => ContainerState::Healthy,
            "running" if s.contains("(health: starting)") => ContainerState::Starting,
            "running" => ContainerState::Running,
            "restarting" => ContainerState::Restarting,
            "paused" => ContainerState::Paused,
            "exited" => ContainerState::Exited(
                s.strip_prefix("exited (")
                    .and_then(|r| r.split_once(')'))
                    .and_then(|(c, _)| c.trim().parse().ok())
                    .unwrap_or(0),
            ),
            "created" => ContainerState::Created,
            "dead" => ContainerState::Dead,
            other => ContainerState::Other(other.to_string()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            ContainerState::Running => "running".into(),
            ContainerState::Healthy => "healthy".into(),
            ContainerState::Unhealthy => "unhealthy".into(),
            ContainerState::Starting => "starting".into(),
            ContainerState::Restarting => "restarting".into(),
            ContainerState::Paused => "paused".into(),
            ContainerState::Exited(c) => format!("exited ({c})"),
            ContainerState::Created => "created".into(),
            ContainerState::Dead => "dead".into(),
            ContainerState::Other(s) => s.clone(),
        }
    }

    /// Its processes run (paused counts: they are frozen, not gone).
    pub fn up(&self) -> bool {
        matches!(
            self,
            ContainerState::Running
                | ContainerState::Healthy
                | ContainerState::Unhealthy
                | ContainerState::Starting
                | ContainerState::Restarting
                | ContainerState::Paused
        )
    }

    /// Needs attention: unhealthy, restarting, dead or exited with an error.
    pub fn problem(&self) -> bool {
        match self {
            ContainerState::Unhealthy | ContainerState::Restarting | ContainerState::Dead => true,
            ContainerState::Exited(c) => *c != 0,
            _ => false,
        }
    }

    /// `ok`, `warn`, `err` or `muted`, for the state's dot.
    pub fn tone(&self) -> &'static str {
        match self {
            s if s.problem() => "err",
            ContainerState::Running | ContainerState::Healthy => "ok",
            ContainerState::Paused | ContainerState::Starting => "warn",
            _ => "muted",
        }
    }
}

/// A Compose project, as its containers' labels describe it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    /// The folder it was started from, on the host.
    pub dir: Option<String>,
    /// Its Compose files.
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: ContainerState,
    /// `Up 3 hours (healthy)`, `Exited (0) 2 days ago`.
    pub status: String,
    pub ports: String,
    pub project: Option<Project>,
    /// Its Compose service.
    pub service: Option<String>,
    /// Volumes and bind mounts (names).
    pub mounts: Vec<String>,
    pub networks: Vec<String>,
    /// From `docker stats` (running containers): `0.52%`.
    pub cpu: Option<String>,
    /// `12.3MiB / 1.9GiB`.
    pub memory: Option<String>,
}

impl Container {
    /// How long it has run, or since it stopped: `Up 3 hours` less `Up `.
    pub fn uptime(&self) -> String {
        let s = self.status.trim();
        let s = s.strip_prefix("Up ").unwrap_or(s);
        match s.find(" (") {
            Some(i) if self.state.up() => s[..i].to_string(),
            _ => s.to_string(),
        }
    }
}

fn labels(s: &str) -> Vec<(String, String)> {
    list(s)
        .into_iter()
        .filter_map(|kv| {
            kv.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// The host's containers with their use, in one round trip.
pub fn list_command(access: &Access) -> String {
    run(&format!(
        "{} 2>&1; echo {MARK}; {} 2>&1",
        access.docker("ps -a --no-trunc --format '{{json .}}'"),
        access.docker("stats --no-stream --format '{{json .}}'"),
    ))
}

/// Reads [`list_command`]'s output: containers by name.
pub fn parse_containers(out: &str) -> Vec<Container> {
    let (ps, stats) = out.split_once(MARK).unwrap_or((out, ""));
    let use_of: Vec<Value> = objects(stats).collect();
    let mut list: Vec<Container> = objects(ps)
        .map(|v| {
            let id = text(&v, "ID");
            let name = text(&v, "Names");
            let labels = labels(&text(&v, "Labels"));
            let label = |k: &str| {
                labels
                    .iter()
                    .find(|(l, _)| l == k)
                    .map(|(_, v)| v.clone())
                    .filter(|v| !v.is_empty())
            };
            let project = label("com.docker.compose.project").map(|name| Project {
                name,
                dir: label("com.docker.compose.project.working_dir"),
                files: label("com.docker.compose.project.config_files")
                    .map(|f| list(&f))
                    .unwrap_or_default(),
            });
            let used = use_of.iter().find(|s| {
                let sid = text(s, "ID");
                (!sid.is_empty() && id.starts_with(&sid)) || text(s, "Name") == name
            });
            Container {
                state: ContainerState::read(&text(&v, "State"), &text(&v, "Status")),
                status: text(&v, "Status"),
                image: text(&v, "Image"),
                ports: text(&v, "Ports"),
                service: label("com.docker.compose.service"),
                project,
                mounts: list(&text(&v, "Mounts")),
                networks: list(&text(&v, "Networks")),
                cpu: used.map(|s| text(s, "CPUPerc")).filter(|s| !s.is_empty()),
                memory: used.map(|s| text(s, "MemUsage")).filter(|s| !s.is_empty()),
                id,
                name,
            }
        })
        .filter(|c| !c.name.is_empty())
        .collect();
    list.sort_by_key(|c| c.name.to_lowercase());
    list
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerFilter {
    All,
    Running,
    Stopped,
    Problems,
}

impl ContainerFilter {
    pub const ALL: [ContainerFilter; 4] = [
        ContainerFilter::All,
        ContainerFilter::Running,
        ContainerFilter::Stopped,
        ContainerFilter::Problems,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ContainerFilter::All => "All",
            ContainerFilter::Running => "Running",
            ContainerFilter::Stopped => "Stopped",
            ContainerFilter::Problems => "Problems",
        }
    }

    fn keeps(self, c: &Container) -> bool {
        match self {
            ContainerFilter::All => true,
            ContainerFilter::Running => c.state.up(),
            ContainerFilter::Stopped => !c.state.up(),
            ContainerFilter::Problems => c.state.problem(),
        }
    }
}

/// The containers to show, grouped by Compose project (projects by name,
/// then the containers of none), filtered and searched (name, image or
/// project).
pub fn grouped<'a>(
    list: &'a [Container],
    filter: ContainerFilter,
    search: &str,
) -> Vec<(Option<&'a Project>, Vec<&'a Container>)> {
    let q = search.trim().to_lowercase();
    let mut groups: Vec<(Option<&Project>, Vec<&Container>)> = Vec::new();
    for c in list.iter().filter(|c| filter.keeps(c)).filter(|c| {
        q.is_empty()
            || c.name.to_lowercase().contains(&q)
            || c.image.to_lowercase().contains(&q)
            || c.project
                .as_ref()
                .is_some_and(|p| p.name.to_lowercase().contains(&q))
    }) {
        let key = c.project.as_ref().map(|p| p.name.as_str());
        match groups
            .iter_mut()
            .find(|(p, _)| p.map(|p| p.name.as_str()) == key)
        {
            Some((_, cs)) => cs.push(c),
            None => groups.push((c.project.as_ref(), vec![c])),
        }
    }
    groups.sort_by_key(|(p, _)| match p {
        Some(p) => (0, p.name.to_lowercase()),
        None => (1, String::new()),
    });
    groups
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerAction {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
    Remove,
}

impl ContainerAction {
    pub const ALL: [ContainerAction; 6] = [
        ContainerAction::Start,
        ContainerAction::Stop,
        ContainerAction::Restart,
        ContainerAction::Pause,
        ContainerAction::Unpause,
        ContainerAction::Remove,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ContainerAction::Start => "Start",
            ContainerAction::Stop => "Stop",
            ContainerAction::Restart => "Restart",
            ContainerAction::Pause => "Pause",
            ContainerAction::Unpause => "Unpause",
            ContainerAction::Remove => "Remove",
        }
    }

    fn args(self) -> &'static str {
        match self {
            ContainerAction::Start => "start",
            ContainerAction::Stop => "stop",
            ContainerAction::Restart => "restart",
            ContainerAction::Pause => "pause",
            ContainerAction::Unpause => "unpause",
            // Stopped first when running: Remove asks.
            ContainerAction::Remove => "rm -f",
        }
    }

    /// It makes sense for `c` now.
    pub fn fits(self, c: &Container) -> bool {
        let paused = c.state == ContainerState::Paused;
        match self {
            ContainerAction::Start => !c.state.up(),
            ContainerAction::Stop | ContainerAction::Restart => c.state.up(),
            ContainerAction::Pause => c.state.up() && !paused,
            ContainerAction::Unpause => paused,
            ContainerAction::Remove => true,
        }
    }

    /// Asked first: Remove.
    pub fn confirm(self, c: &Container) -> Option<(String, String)> {
        (self == ContainerAction::Remove).then(|| {
            (
                format!("Remove the container {}?", c.name),
                if c.state.up() {
                    "It is stopped and deleted, with whatever it kept outside its volumes."
                } else {
                    "It is deleted, with whatever it kept outside its volumes."
                }
                .to_string(),
            )
        })
    }

    pub fn done_text(self, c: &Container) -> String {
        let n = &c.name;
        match self {
            ContainerAction::Start => format!("Started {n}."),
            ContainerAction::Stop => format!("Stopped {n}."),
            ContainerAction::Restart => format!("Restarted {n}."),
            ContainerAction::Pause => format!("Paused {n}."),
            ContainerAction::Unpause => format!("Unpaused {n}."),
            ContainerAction::Remove => format!("Removed {n}."),
        }
    }
}

pub fn action_command(action: ContainerAction, id: &str, access: &Access) -> Option<String> {
    valid_name(id).then(|| {
        run(&format!(
            "{} 2>&1",
            access.docker(&format!("{} {}", action.args(), shell_quote(id)))
        ))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectAction {
    Up,
    Down,
    Restart,
    Pull,
}

impl ProjectAction {
    pub const ALL: [ProjectAction; 4] = [
        ProjectAction::Up,
        ProjectAction::Down,
        ProjectAction::Restart,
        ProjectAction::Pull,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProjectAction::Up => "Up",
            ProjectAction::Down => "Down",
            ProjectAction::Restart => "Restart",
            ProjectAction::Pull => "Pull",
        }
    }

    fn args(self) -> &'static str {
        match self {
            ProjectAction::Up => "up -d",
            ProjectAction::Down => "down",
            ProjectAction::Restart => "restart",
            ProjectAction::Pull => "pull",
        }
    }

    /// Asked first: Down (it removes the project's containers).
    pub fn confirm(self, p: &Project) -> Option<(String, String)> {
        (self == ProjectAction::Down).then(|| {
            (
                format!("Take the project {} down?", p.name),
                "Its containers are stopped and removed (its volumes are kept).".to_string(),
            )
        })
    }

    pub fn done_text(self, p: &Project) -> String {
        let n = &p.name;
        match self {
            ProjectAction::Up => format!("{n} is up."),
            ProjectAction::Down => format!("{n} is down."),
            ProjectAction::Restart => format!("Restarted {n}."),
            ProjectAction::Pull => format!("Pulled the images of {n}."),
        }
    }
}

/// `docker compose` for project `p`, in its folder with its files (Up and
/// Pull need them; Down and Restart work by name alone).
pub fn project_command(action: ProjectAction, p: &Project, access: &Access) -> Option<String> {
    if p.name.is_empty()
        || !p
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return None;
    }
    let mut args = format!("compose -p {}", shell_quote(&p.name));
    for f in &p.files {
        args.push_str(&format!(" -f {}", shell_quote(f)));
    }
    args.push_str(&format!(" {}", action.args()));
    let docker = format!("{} 2>&1", access.docker(&args));
    Some(run(&match &p.dir {
        Some(d) => format!("cd {} && {docker}", shell_quote(d)),
        None => docker,
    }))
}

// ----- logs -----

/// One log line: Docker's timestamp (RFC 3339, UTC, nanoseconds; it sorts
/// as text) and the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub time: String,
    pub text: String,
}

impl LogLine {
    pub fn shown(&self, timestamps: bool) -> String {
        if timestamps && !self.time.is_empty() {
            format!("{} {}", self.time, self.text)
        } else {
            self.text.clone()
        }
    }
}

/// The last `lines` lines of container `id` (both streams), or those since
/// `since` (a [`LogLine::time`], when following), always with timestamps.
pub fn logs_command(id: &str, lines: u32, since: Option<&str>, access: &Access) -> Option<String> {
    if !valid_name(id) {
        return None;
    }
    let from = match since {
        Some(t)
            if t.chars()
                .all(|c| c.is_ascii_alphanumeric() || ":.-+".contains(c)) =>
        {
            format!("--since {}", shell_quote(t))
        }
        Some(_) => return None,
        None => format!("--tail {}", lines.clamp(1, MAX_LOG_LINES)),
    };
    Some(run(&format!(
        "{} 2>&1",
        access.docker(&format!("logs --timestamps {from} {}", shell_quote(id)))
    )))
}

pub fn parse_logs(out: &str) -> Vec<LogLine> {
    out.lines()
        .map(|l| match l.split_once(' ') {
            Some((t, rest)) if t.len() >= 20 && t.as_bytes()[4] == b'-' && t.contains('T') => {
                LogLine {
                    time: t.to_string(),
                    text: rest.to_string(),
                }
            }
            _ => LogLine {
                time: String::new(),
                text: l.to_string(),
            },
        })
        .collect()
}

/// Following: the lines of `new` after `last` (`--since` repeats the lines
/// of its own second), added to `kept`, keeping at most `max`.
pub fn add_logs(kept: &mut Vec<LogLine>, new: Vec<LogLine>, max: usize) {
    let last = kept
        .iter()
        .rev()
        .find(|l| !l.time.is_empty())
        .map(|l| l.time.clone());
    kept.extend(new.into_iter().filter(|l| match &last {
        Some(t) => !l.time.is_empty() && l.time > *t,
        None => true,
    }));
    let extra = kept.len().saturating_sub(max);
    kept.drain(..extra);
}

/// The time to follow from: the last line's.
pub fn last_time(lines: &[LogLine]) -> Option<&str> {
    lines
        .iter()
        .rev()
        .find(|l| !l.time.is_empty())
        .map(|l| l.time.as_str())
}

/// The lines to show: those containing `search` (any case).
pub fn shown_logs(lines: &[LogLine], search: &str, timestamps: bool) -> Vec<String> {
    let q = search.trim().to_lowercase();
    lines
        .iter()
        .filter(|l| q.is_empty() || l.text.to_lowercase().contains(&q))
        .map(|l| l.shown(timestamps))
        .collect()
}

/// A file name for downloaded logs: `web-logs.txt`.
pub fn logs_file_name(container: &str) -> String {
    let safe: String = container
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_.-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{safe}-logs.txt")
}

// ----- stats -----

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub cpu: String,
    pub memory: String,
    pub memory_percent: String,
    pub network: String,
    pub block: String,
    pub pids: String,
}

impl Stats {
    /// Label and value rows.
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        vec![
            ("CPU", self.cpu.clone()),
            (
                "Memory",
                if self.memory_percent.is_empty() {
                    self.memory.clone()
                } else {
                    format!("{} ({})", self.memory, self.memory_percent)
                },
            ),
            ("Network in / out", self.network.clone()),
            ("Block in / out", self.block.clone()),
            ("Processes", self.pids.clone()),
        ]
    }
}

pub fn stats_command(id: &str, access: &Access) -> Option<String> {
    valid_name(id).then(|| {
        run(&format!(
            "{} 2>&1",
            access.docker(&format!(
                "stats --no-stream --format '{{{{json .}}}}' {}",
                shell_quote(id)
            ))
        ))
    })
}

pub fn parse_stats(out: &str) -> Option<Stats> {
    let v = objects(out).next()?;
    Some(Stats {
        cpu: text(&v, "CPUPerc"),
        memory: text(&v, "MemUsage"),
        memory_percent: text(&v, "MemPerc"),
        network: text(&v, "NetIO"),
        block: text(&v, "BlockIO"),
        pids: text(&v, "PIDs"),
    })
}

// ----- inspect -----

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inspect {
    pub image: String,
    pub command: String,
    pub created: String,
    pub started: String,
    pub restart_policy: String,
    pub restarts: u64,
    /// Name and value (values hidden until asked for).
    pub env: Vec<(String, String)>,
    /// `volume db-data → /var/lib/postgresql/data (rw)`.
    pub mounts: Vec<String>,
    /// `frontend 172.18.0.3`.
    pub networks: Vec<String>,
    pub labels: Vec<(String, String)>,
}

pub fn inspect_command(id: &str, access: &Access) -> Option<String> {
    valid_name(id).then(|| {
        run(&format!(
            "{} 2>&1",
            access.docker(&format!("inspect {}", shell_quote(id)))
        ))
    })
}

pub fn parse_inspect(out: &str) -> Option<Inspect> {
    let start = out.find('[')?;
    let v: Value = serde_json::from_str(out[start..].trim()).ok()?;
    let c = v.as_array()?.first()?;
    let config = &c["Config"];
    let env = config["Env"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|e| match e.split_once('=') {
                    Some((k, v)) => (k.to_string(), v.to_string()),
                    None => (e.to_string(), String::new()),
                })
                .collect()
        })
        .unwrap_or_default();
    let mounts = c["Mounts"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| {
                    let kind = text(m, "Type");
                    let from = match text(m, "Name") {
                        n if !n.is_empty() => n,
                        _ => text(m, "Source"),
                    };
                    let rw = if m["RW"].as_bool() == Some(false) {
                        "ro"
                    } else {
                        "rw"
                    };
                    format!("{kind} {from} \u{2192} {} ({rw})", text(m, "Destination"))
                })
                .collect()
        })
        .unwrap_or_default();
    let networks = c["NetworkSettings"]["Networks"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(name, n)| match text(n, "IPAddress") {
                    ip if ip.is_empty() => name.clone(),
                    ip => format!("{name} {ip}"),
                })
                .collect()
        })
        .unwrap_or_default();
    let mut labels: Vec<(String, String)> = config["Labels"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default();
    labels.sort();
    let words = |v: &Value| {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    };
    let policy = &c["HostConfig"]["RestartPolicy"];
    let restart_policy = match (text(policy, "Name"), policy["MaximumRetryCount"].as_u64()) {
        (n, _) if n.is_empty() || n == "no" => "no".to_string(),
        (n, Some(max)) if n == "on-failure" && max > 0 => format!("on-failure (at most {max})"),
        (n, _) => n,
    };
    Some(Inspect {
        image: text(config, "Image"),
        command: format!("{} {}", words(&config["Entrypoint"]), words(&config["Cmd"]))
            .trim()
            .to_string(),
        created: text(c, "Created"),
        started: text(&c["State"], "StartedAt"),
        restart_policy,
        restarts: c["RestartCount"].as_u64().unwrap_or(0),
        env,
        mounts,
        networks,
        labels,
    })
}

// ----- shell -----

/// What a terminal runs for Shell: bash in the container when it has it,
/// else sh; through `sudo` (asked in the terminal) when `sudo`.
pub fn shell_command(id: &str, sudo: bool) -> Option<String> {
    valid_name(id).then(|| {
        format!(
            "{}docker exec -it {} sh -c {}",
            if sudo { "sudo " } else { "" },
            shell_quote(id),
            shell_quote("command -v bash >/dev/null 2>&1 && exec bash || exec sh")
        )
    })
}

// ----- images, volumes and networks -----

/// An image, volume or network, with its size (when Docker gives one) and
/// the containers that use it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resource {
    pub name: String,
    pub id: String,
    pub size: String,
    /// Driver, created… (one short line).
    pub detail: String,
    pub used_by: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resources {
    pub images: Vec<Resource>,
    pub volumes: Vec<Resource>,
    pub networks: Vec<Resource>,
}

pub fn resources_command(access: &Access) -> String {
    run(&format!(
        "{} 2>&1; echo {MARK}; {} 2>&1; echo {MARK}; {} 2>/dev/null; echo {MARK}; {} 2>&1",
        access.docker("image ls --format '{{json .}}'"),
        access.docker("volume ls --format '{{json .}}'"),
        access.docker("system df -v --format '{{json .}}'"),
        access.docker("network ls --format '{{json .}}'"),
    ))
}

/// Reads [`resources_command`]'s output; `containers` (from
/// [`parse_containers`]) says what uses what.
pub fn parse_resources(out: &str, containers: &[Container]) -> Resources {
    let mut parts = out.split(MARK);
    let (images, volumes, df, networks) = (
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
    );
    let users = |keep: &dyn Fn(&Container) -> bool| {
        containers
            .iter()
            .filter(|c| keep(c))
            .map(|c| c.name.clone())
            .collect::<Vec<_>>()
    };
    let images = objects(images)
        .map(|v| {
            let (repo, tag, id) = (text(&v, "Repository"), text(&v, "Tag"), text(&v, "ID"));
            let name = if repo == "<none>" || repo.is_empty() {
                format!("<none> ({})", short_id(&id))
            } else if tag.is_empty() || tag == "<none>" {
                repo.clone()
            } else {
                format!("{repo}:{tag}")
            };
            let bare = id.trim_start_matches("sha256:").to_string();
            Resource {
                used_by: users(&|c: &Container| {
                    c.image == name
                        || (tag == "latest" && c.image == repo)
                        || (!bare.is_empty()
                            && c.image.trim_start_matches("sha256:").starts_with(&bare))
                }),
                size: text(&v, "Size"),
                detail: text(&v, "CreatedSince"),
                id,
                name,
            }
        })
        .collect();
    let sizes: Vec<(String, String)> = objects(df)
        .next()
        .and_then(|v| v.get("Volumes").and_then(Value::as_array).cloned())
        .map(|a| {
            a.iter()
                .map(|v| (text(v, "Name"), text(v, "Size")))
                .collect()
        })
        .unwrap_or_default();
    let volumes = objects(volumes)
        .map(|v| {
            let name = text(&v, "Name");
            Resource {
                used_by: users(&|c: &Container| c.mounts.contains(&name)),
                size: sizes
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, s)| s.clone())
                    .filter(|s| s != "N/A")
                    .unwrap_or_default(),
                detail: text(&v, "Driver"),
                id: name.clone(),
                name,
            }
        })
        .collect();
    let networks = objects(networks)
        .map(|v| {
            let name = text(&v, "Name");
            Resource {
                used_by: users(&|c: &Container| c.networks.contains(&name)),
                size: String::new(),
                detail: text(&v, "Driver"),
                id: text(&v, "ID"),
                name,
            }
        })
        .collect();
    Resources {
        images,
        volumes,
        networks,
    }
}

fn short_id(id: &str) -> &str {
    let id = id.trim_start_matches("sha256:");
    &id[..id.len().min(12)]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Images,
    Volumes,
    Networks,
}

impl ResourceKind {
    pub const ALL: [ResourceKind; 3] = [
        ResourceKind::Images,
        ResourceKind::Volumes,
        ResourceKind::Networks,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ResourceKind::Images => "Images",
            ResourceKind::Volumes => "Volumes",
            ResourceKind::Networks => "Networks",
        }
    }

    pub fn of(self, r: &Resources) -> &[Resource] {
        match self {
            ResourceKind::Images => &r.images,
            ResourceKind::Volumes => &r.volumes,
            ResourceKind::Networks => &r.networks,
        }
    }

    /// Prune asks first: the question and what happens.
    pub fn prune_question(self) -> (String, String) {
        match self {
            ResourceKind::Images => (
                "Remove unused images?".into(),
                "Every image no container uses is deleted; pulling it again takes time.".into(),
            ),
            ResourceKind::Volumes => (
                "Remove unused volumes?".into(),
                "Every volume no container uses is deleted, with the data in it.".into(),
            ),
            ResourceKind::Networks => (
                "Remove unused networks?".into(),
                "Every network no container uses is deleted (not bridge, host or none).".into(),
            ),
        }
    }
}

pub fn prune_command(kind: ResourceKind, access: &Access) -> String {
    run(&match kind {
        ResourceKind::Images => format!("{} 2>&1", access.docker("image prune -a -f")),
        // `-a` (named volumes too) is Docker 23 and later.
        ResourceKind::Volumes => format!(
            "{} 2>&1 || {} 2>&1",
            access.docker("volume prune -a -f"),
            access.docker("volume prune -f")
        ),
        ResourceKind::Networks => format!("{} 2>&1", access.docker("network prune -f")),
    })
}

/// What prune says it freed: its `Total reclaimed space` line.
pub fn prune_done(kind: ResourceKind, out: &str) -> String {
    let freed = out
        .lines()
        .find_map(|l| l.trim().strip_prefix("Total reclaimed space:"))
        .map(|s| format!(": {} freed", s.trim()))
        .unwrap_or_default();
    format!("Removed unused {}{freed}.", kind.label().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states() {
        assert_eq!(
            ContainerState::read("running", "Up 3 hours (healthy)"),
            ContainerState::Healthy
        );
        assert_eq!(
            ContainerState::read("exited", "Exited (137) 2 days ago"),
            ContainerState::Exited(137)
        );
        assert!(ContainerState::Exited(1).problem() && !ContainerState::Exited(0).problem());
        assert!(ContainerState::Paused.up());
    }

    #[test]
    fn names_and_sudo() {
        assert!(valid_name("web-1") && valid_name("3f2a9c"));
        assert!(!valid_name("-x") && !valid_name("a b") && !valid_name("a;b"));
        let c = action_command(ContainerAction::Stop, "web", &Access::sudo("pw")).unwrap();
        assert!(c.contains("sudo -S -p") && c.contains("docker stop"), "{c}");
        assert!(logs_command("web", 10, Some("x; rm"), &Access::user()).is_none());
    }
}
