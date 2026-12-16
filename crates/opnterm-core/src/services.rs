// SPDX-License-Identifier: GPL-3.0-or-later
//! The Services tool (#107): a host's systemd services, listed, started,
//! stopped and read, over its SSH connection with `systemctl` and
//! `journalctl` (no agent on the host). The commands and the parsers of
//! their output, shared by the apps, the web page and the phone.
//!
//! - Every command runs under `sh` and prints its errors on its output
//!   (`2>&1`), so a client that only reads the output still sees why.
//! - A host without `systemctl` exits [`NO_SYSTEMD_STATUS`].
//! - Actions that change a service run as root: directly when signed in as
//!   root, else through `sudo`. With the host's sudo password (#103) it is
//!   given to `sudo -S` on its input by the shell's own `printf` (never in
//!   a process's arguments); without one `sudo -n` is tried, and
//!   [`needs_password`] tells when it wanted one.
//! - Unit names are checked ([`valid_unit`]) and quoted besides.

use crate::tmux::shell_quote;

/// Exit status when the host has no `systemctl`.
pub const NO_SYSTEMD_STATUS: u32 = 127;
/// Shown for a host without systemd.
pub const NO_SYSTEMD_TEXT: &str =
    "This host does not use systemd (no systemctl), so it has no services to show here.";
/// Shown when an action needs root and no sudo password is saved.
pub const NEEDS_SUDO_TEXT: &str = "This needs root. Save the host's sudo password in its editor \
     (About > Sudo password), or sign in as a user that may use sudo without one.";
/// Log lines asked for, at most.
pub const MAX_LOG_LINES: u32 = 2000;
/// The default number of log lines.
pub const DEFAULT_LOG_LINES: u32 = 200;
/// The longest unit file shown, in bytes.
pub const MAX_UNIT_FILE: usize = 256 * 1024;
/// Services pinned per host, at most.
pub const MAX_PINNED: usize = 100;

/// Between the two listings of [`list_command`]'s output.
const FILES_MARK: &str = "@@opnterm-unit-files@@";

/// Runs `script` under `sh`, whatever the user's shell is.
pub(crate) fn sh(script: &str) -> String {
    format!("sh -c {}", shell_quote(script))
}

/// Whether `unit` is a service name that is safe to pass on: systemd's own
/// characters, ending in `.service`, at most 256 bytes.
pub fn valid_unit(unit: &str) -> bool {
    unit.len() <= 256
        && unit.len() > ".service".len()
        && unit.ends_with(".service")
        && !unit.starts_with('-')
        && unit
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '@' | '-' | '\\'))
}

// ----- the list -----

/// How a service is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Running,
    /// Ran and finished (a one-shot that stays "active (exited)").
    Exited,
    Failed,
    Inactive,
    /// Starting, stopping, reloading...: systemd's own word.
    Other(String),
}

impl ServiceState {
    fn of(active: &str, sub: &str) -> ServiceState {
        match (active, sub) {
            ("failed", _) => ServiceState::Failed,
            ("active", "running") => ServiceState::Running,
            ("active", "exited") => ServiceState::Exited,
            ("inactive", _) | ("", _) => ServiceState::Inactive,
            ("active", s) => ServiceState::Other(s.to_string()),
            (a, _) => ServiceState::Other(a.to_string()),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            ServiceState::Running => "running",
            ServiceState::Exited => "exited",
            ServiceState::Failed => "failed",
            ServiceState::Inactive => "inactive",
            ServiceState::Other(s) => s,
        }
    }
}

/// One service of the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    /// `nginx.service`.
    pub unit: String,
    pub description: String,
    pub state: ServiceState,
    /// `enabled`, `disabled`, `static`, `masked`...; `None` when unknown.
    pub boot: Option<String>,
}

impl Service {
    /// The name without `.service`.
    pub fn name(&self) -> &str {
        self.unit.strip_suffix(".service").unwrap_or(&self.unit)
    }

    /// Starts at boot.
    pub fn enabled(&self) -> bool {
        matches!(self.boot.as_deref(), Some("enabled" | "enabled-runtime"))
    }
}

/// Lists the services: those systemd has loaded (with their state), then
/// every service unit file (with whether it starts at boot).
pub fn list_command() -> String {
    sh(&format!(
        "command -v systemctl >/dev/null 2>&1 || exit {NO_SYSTEMD_STATUS}; \
         systemctl list-units --type=service --all --no-pager --no-legend --plain 2>&1; \
         echo {FILES_MARK}; \
         systemctl list-unit-files --type=service --no-pager --no-legend 2>&1"
    ))
}

/// [`list_command`]'s output as services, by name. Unit files that are not
/// loaded are listed as inactive; templates (`getty@.service`) are left
/// out, as they only run as instances.
pub fn parse_services(out: &str) -> Vec<Service> {
    let (units, files) = out.split_once(FILES_MARK).unwrap_or((out, ""));
    let mut list: Vec<Service> = Vec::new();
    for line in units.lines() {
        // Some versions mark failed units with a bullet even with --plain.
        let line = line.trim_start_matches(['\u{25cf}', '*', ' ']);
        let mut cols = line.split_whitespace();
        let (Some(unit), Some(_load), Some(active), Some(sub)) =
            (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        if !valid_unit(unit) || list.iter().any(|s| s.unit == unit) {
            continue;
        }
        list.push(Service {
            unit: unit.to_string(),
            description: cols.collect::<Vec<_>>().join(" "),
            state: ServiceState::of(active, sub),
            boot: None,
        });
    }
    for line in files.lines() {
        let mut cols = line.split_whitespace();
        let (Some(unit), Some(state)) = (cols.next(), cols.next()) else {
            continue;
        };
        if !valid_unit(unit) || unit.ends_with("@.service") {
            continue;
        }
        match list.iter_mut().find(|s| s.unit == unit) {
            Some(s) => s.boot = Some(state.to_string()),
            None => list.push(Service {
                unit: unit.to_string(),
                description: String::new(),
                state: ServiceState::Inactive,
                boot: Some(state.to_string()),
            }),
        }
    }
    list.sort_by(|a, b| a.unit.cmp(&b.unit));
    list
}

/// The list's filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServiceFilter {
    #[default]
    All,
    Running,
    Failed,
    Enabled,
}

impl ServiceFilter {
    pub const ALL: [ServiceFilter; 4] = [
        ServiceFilter::All,
        ServiceFilter::Running,
        ServiceFilter::Failed,
        ServiceFilter::Enabled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ServiceFilter::All => "All",
            ServiceFilter::Running => "Running",
            ServiceFilter::Failed => "Failed",
            ServiceFilter::Enabled => "Enabled",
        }
    }

    fn keeps(self, s: &Service) -> bool {
        match self {
            ServiceFilter::All => true,
            ServiceFilter::Running => s.state == ServiceState::Running,
            ServiceFilter::Failed => s.state == ServiceState::Failed,
            ServiceFilter::Enabled => s.enabled(),
        }
    }
}

/// The services shown: those the filter and the search (name or
/// description, any case) keep, pinned ones first, then failed ones, then
/// by name.
pub fn shown_services<'a>(
    list: &'a [Service],
    filter: ServiceFilter,
    search: &str,
    pinned: &[String],
) -> Vec<&'a Service> {
    let q = search.trim().to_lowercase();
    let mut out: Vec<&Service> = list
        .iter()
        .filter(|s| filter.keeps(s))
        .filter(|s| {
            q.is_empty()
                || s.unit.to_lowercase().contains(&q)
                || s.description.to_lowercase().contains(&q)
        })
        .collect();
    out.sort_by_key(|s| {
        (
            !pinned.contains(&s.unit),
            s.state != ServiceState::Failed,
            s.unit.clone(),
        )
    });
    out
}

/// `list` with `unit` pinned or not, capped at [`MAX_PINNED`].
pub fn toggle_pin(list: &[String], unit: &str) -> Vec<String> {
    let mut out: Vec<String> = list.iter().filter(|p| *p != unit).cloned().collect();
    if out.len() == list.len() && valid_unit(unit) && out.len() < MAX_PINNED {
        out.push(unit.to_string());
    }
    out
}

// ----- actions -----

/// What can be done to a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Reload,
    Enable,
    Disable,
}

impl ServiceAction {
    pub const ALL: [ServiceAction; 6] = [
        ServiceAction::Start,
        ServiceAction::Stop,
        ServiceAction::Restart,
        ServiceAction::Reload,
        ServiceAction::Enable,
        ServiceAction::Disable,
    ];

    /// The `systemctl` verb.
    pub fn verb(self) -> &'static str {
        match self {
            ServiceAction::Start => "start",
            ServiceAction::Stop => "stop",
            ServiceAction::Restart => "restart",
            ServiceAction::Reload => "reload",
            ServiceAction::Enable => "enable",
            ServiceAction::Disable => "disable",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ServiceAction::Start => "Start",
            ServiceAction::Stop => "Stop",
            ServiceAction::Restart => "Restart",
            ServiceAction::Reload => "Reload",
            ServiceAction::Enable => "Enable at boot",
            ServiceAction::Disable => "Disable at boot",
        }
    }

    /// Asked before doing it: "Stop nginx?" and its detail.
    pub fn confirm(self, s: &Service) -> Option<(String, String)> {
        match self {
            ServiceAction::Stop => Some((
                format!("Stop {}?", s.name()),
                "Whatever it serves stops until it is started again.".into(),
            )),
            ServiceAction::Disable => Some((
                format!("Disable {} at boot?", s.name()),
                "It will not start by itself after the host restarts.".into(),
            )),
            _ => None,
        }
    }

    /// Whether it makes sense for `s` now (Start for a running service
    /// does nothing, Enable for an enabled one neither).
    pub fn fits(self, s: &Service) -> bool {
        let running = matches!(s.state, ServiceState::Running | ServiceState::Other(_));
        let can_boot = !matches!(
            s.boot.as_deref(),
            Some("static" | "masked" | "generated" | "transient" | "alias" | "indirect")
        );
        match self {
            ServiceAction::Start => !running,
            ServiceAction::Stop | ServiceAction::Reload => running,
            ServiceAction::Restart => s.state != ServiceState::Inactive || running,
            ServiceAction::Enable => can_boot && !s.enabled(),
            ServiceAction::Disable => can_boot && s.enabled(),
        }
    }

    /// "Started nginx."
    pub fn done_text(self, s: &Service) -> String {
        let n = s.name();
        match self {
            ServiceAction::Start => format!("Started {n}."),
            ServiceAction::Stop => format!("Stopped {n}."),
            ServiceAction::Restart => format!("Restarted {n}."),
            ServiceAction::Reload => format!("Reloaded {n}."),
            ServiceAction::Enable => format!("{n} now starts at boot."),
            ServiceAction::Disable => format!("{n} no longer starts at boot."),
        }
    }
}

/// `command` (one shell command line) run as root: directly as root, with
/// `password` given to `sudo -S`, or with `sudo -n` (which fails rather
/// than asking).
pub(crate) fn as_root(command: &str, password: Option<&str>) -> String {
    let sudo = match password {
        Some(p) => format!(
            "printf '%s\\n' {} | sudo -S -p '' {command}",
            shell_quote(p)
        ),
        None => format!("sudo -n {command}"),
    };
    format!("if [ \"$(id -u)\" = 0 ]; then {command}; else {sudo}; fi")
}

/// Does `action` to `unit` (check [`valid_unit`] first: `None` when it is
/// not one). `password`: the host's sudo password.
pub fn action_command(action: ServiceAction, unit: &str, password: Option<&str>) -> Option<String> {
    if !valid_unit(unit) {
        return None;
    }
    let cmd = format!("systemctl {} {} 2>&1", action.verb(), shell_quote(unit));
    Some(sh(&format!(
        "command -v systemctl >/dev/null 2>&1 || exit {NO_SYSTEMD_STATUS}; {}",
        as_root(&cmd, password)
    )))
}

/// Whether a failed command's output says sudo wanted a password (none
/// saved, or the saved one is wrong).
pub fn needs_password(out: &str) -> bool {
    let o = out.to_lowercase();
    o.contains("a password is required")
        || o.contains("a terminal is required")
        || o.contains("incorrect password")
        || o.contains("sorry, try again")
        || o.contains("no tty present")
}

/// What a failed action printed, as one line for the user.
pub fn action_error(out: &str, status: Option<u32>) -> String {
    if status == Some(NO_SYSTEMD_STATUS) {
        return NO_SYSTEMD_TEXT.into();
    }
    if needs_password(out) {
        return NEEDS_SUDO_TEXT.into();
    }
    let last = out
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("it failed with no message");
    last.chars().take(300).collect()
}

// ----- detail -----

/// A service's status, for its detail.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServiceDetail {
    pub description: String,
    pub active: String,
    pub sub: String,
    pub boot: Option<String>,
    /// "2026-12-08 10:40:38 CST", as systemd prints it.
    pub since: Option<String>,
    pub main_pid: Option<u32>,
    pub memory_bytes: Option<u64>,
    pub cpu_ns: Option<u64>,
    pub restarts: Option<u32>,
    /// `/lib/systemd/system/nginx.service`.
    pub path: Option<String>,
}

/// The properties [`parse_detail`] reads.
const DETAIL_PROPS: &str = "Description,ActiveState,SubState,UnitFileState,ActiveEnterTimestamp,\
                            MainPID,MemoryCurrent,CPUUsageNSec,NRestarts,FragmentPath";

/// A service's status (`systemctl show`).
pub fn detail_command(unit: &str) -> Option<String> {
    valid_unit(unit).then(|| {
        sh(&format!(
            "command -v systemctl >/dev/null 2>&1 || exit {NO_SYSTEMD_STATUS}; \
             systemctl show {} --no-pager -p {DETAIL_PROPS} 2>&1",
            shell_quote(unit)
        ))
    })
}

/// systemd's "no value": empty, `[not set]`, `infinity` or the largest
/// number.
fn value(v: &str) -> Option<&str> {
    let v = v.trim();
    (!v.is_empty() && v != "[not set]" && v != "infinity" && v != "18446744073709551615")
        .then_some(v)
}

pub fn parse_detail(out: &str) -> ServiceDetail {
    let mut d = ServiceDetail::default();
    for line in out.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = value(v);
        match k {
            "Description" => d.description = v.unwrap_or_default().to_string(),
            "ActiveState" => d.active = v.unwrap_or_default().to_string(),
            "SubState" => d.sub = v.unwrap_or_default().to_string(),
            "UnitFileState" => d.boot = v.map(str::to_string),
            "ActiveEnterTimestamp" => d.since = v.map(str::to_string),
            "MainPID" => d.main_pid = v.and_then(|v| v.parse().ok()).filter(|p| *p != 0),
            "MemoryCurrent" => d.memory_bytes = v.and_then(|v| v.parse().ok()),
            "CPUUsageNSec" => d.cpu_ns = v.and_then(|v| v.parse().ok()),
            "NRestarts" => d.restarts = v.and_then(|v| v.parse().ok()),
            "FragmentPath" => d.path = v.map(str::to_string),
            _ => {}
        }
    }
    d
}

/// "12.3 MB".
pub fn bytes_text(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// CPU time used: "850 ms", "12 s", "3 min 4 s", "2 h 5 min".
pub fn cpu_text(ns: u64) -> String {
    let ms = ns / 1_000_000;
    let s = ms / 1000;
    match s {
        0 => format!("{ms} ms"),
        1..=9 => format!("{}.{} s", s, (ms % 1000) / 100),
        10..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

/// A service's status as label and value rows, for every client: State,
/// At boot, Active since, Main PID, Memory, CPU time, Restarts and Unit
/// file (a dash for what is not known).
pub fn detail_rows(d: &ServiceDetail) -> Vec<(&'static str, String)> {
    let dash = || "\u{2013}".to_string();
    vec![
        (
            "State",
            if d.sub.is_empty() {
                d.active.clone()
            } else {
                format!("{} ({})", d.active, d.sub)
            },
        ),
        ("At boot", d.boot.clone().unwrap_or_else(dash)),
        ("Active since", d.since.clone().unwrap_or_else(dash)),
        (
            "Main PID",
            d.main_pid.map(|p| p.to_string()).unwrap_or_else(dash),
        ),
        (
            "Memory",
            d.memory_bytes.map(bytes_text).unwrap_or_else(dash),
        ),
        ("CPU time", d.cpu_ns.map(cpu_text).unwrap_or_else(dash)),
        (
            "Restarts",
            d.restarts.map(|r| r.to_string()).unwrap_or_else(dash),
        ),
        ("Unit file", d.path.clone().unwrap_or_else(dash)),
    ]
}

// ----- logs -----

/// Which log lines to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogQuery {
    /// The last this many lines (capped at [`MAX_LOG_LINES`]).
    pub lines: u32,
    /// journalctl's `--since` and `--until`: `2026-12-08 10:00`, `today`,
    /// `-1h` ([`valid_time`]).
    pub since: Option<String>,
    pub until: Option<String>,
    /// Only lines after this cursor (following live).
    pub after: Option<String>,
    /// Through sudo, with this password (to see every line when the user
    /// may not read the system journal).
    pub password: Option<String>,
}

impl Default for LogQuery {
    fn default() -> Self {
        LogQuery {
            lines: DEFAULT_LOG_LINES,
            since: None,
            until: None,
            after: None,
            password: None,
        }
    }
}

/// Whether `t` is a time journalctl understands and that is safe to pass:
/// digits, `-`, `:`, `.`, spaces, `+`, and the words it knows.
pub fn valid_time(t: &str) -> bool {
    let t = t.trim();
    if matches!(t, "now" | "today" | "yesterday" | "tomorrow") {
        return true;
    }
    !t.is_empty()
        && t.len() <= 40
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().all(|c| {
            c.is_ascii_digit()
                || matches!(c, '-' | ':' | '.' | ' ' | '+' | 'T')
                || matches!(c, 'h' | 'm' | 's' | 'd' | 'w' | 'i' | 'n')
        })
}

/// The service's journal (`journalctl -u`), oldest first, with the cursor
/// to follow on from. `None` when the unit or a time is not valid.
pub fn logs_command(unit: &str, q: &LogQuery) -> Option<String> {
    if !valid_unit(unit) {
        return None;
    }
    journal_lines(Some(unit), q)
}

/// The whole system journal (every unit), in the same form as
/// [`logs_command`]: the Journal tab of Services.
pub fn journal_command(q: &LogQuery) -> Option<String> {
    journal_lines(None, q)
}

fn journal_lines(unit: Option<&str>, q: &LogQuery) -> Option<String> {
    let mut cmd = match unit {
        Some(u) => format!(
            "journalctl -u {} --no-pager -o short-iso --show-cursor",
            shell_quote(u)
        ),
        None => "journalctl --no-pager -o short-iso --show-cursor".to_string(),
    };
    match &q.after {
        Some(c) => cmd.push_str(&format!(" --after-cursor {}", shell_quote(c))),
        None => cmd.push_str(&format!(" -n {}", q.lines.clamp(1, MAX_LOG_LINES))),
    }
    for (flag, t) in [("--since", &q.since), ("--until", &q.until)] {
        if let Some(t) = t.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            if !valid_time(t) {
                return None;
            }
            cmd.push_str(&format!(" {flag} {}", shell_quote(t)));
        }
    }
    cmd.push_str(" 2>&1");
    let run = match q.password.as_deref() {
        Some(p) => as_root(&cmd, Some(p)),
        None => cmd,
    };
    Some(sh(&format!(
        "command -v journalctl >/dev/null 2>&1 || exit {NO_SYSTEMD_STATUS}; {run}"
    )))
}

/// What [`logs_command`] printed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Logs {
    pub lines: Vec<String>,
    /// To follow on from (`None`: nothing was printed).
    pub cursor: Option<String>,
    /// journalctl said this user does not see every line.
    pub partial: bool,
}

pub fn parse_logs(out: &str) -> Logs {
    let mut logs = Logs::default();
    for line in out.lines() {
        if let Some(c) = line.strip_prefix("-- cursor: ") {
            logs.cursor = Some(c.trim().to_string());
        } else if line.starts_with("-- No entries --") {
        } else if line.starts_with("Hint: You are currently not seeing messages")
            || line.contains("insufficient permissions")
        {
            logs.partial = true;
        } else if line.starts_with("Hint: ")
            || line.starts_with("      Users in groups")
            || line.starts_with("      Pass -q to")
        {
        } else {
            logs.lines.push(line.to_string());
        }
    }
    logs
}

/// The lines containing `search` (any case); all of them when it is empty.
pub fn search_logs<'a>(lines: &'a [String], search: &str) -> Vec<&'a String> {
    let q = search.trim().to_lowercase();
    lines
        .iter()
        .filter(|l| q.is_empty() || l.to_lowercase().contains(&q))
        .collect()
}

// ----- the unit file -----

/// The unit file and its drop-ins (`systemctl cat`).
pub fn unit_file_command(unit: &str) -> Option<String> {
    valid_unit(unit).then(|| {
        sh(&format!(
            "command -v systemctl >/dev/null 2>&1 || exit {NO_SYSTEMD_STATUS}; \
             systemctl cat {} --no-pager 2>&1 | head -c {MAX_UNIT_FILE}",
            shell_quote(unit)
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names() {
        assert!(valid_unit("nginx.service"));
        assert!(valid_unit("getty@tty1.service"));
        assert!(valid_unit(r"systemd-fsck@dev-disk-by\x2duuid-1.service"));
        assert!(!valid_unit("nginx"));
        assert!(!valid_unit(".service"));
        assert!(!valid_unit("x; rm -rf /.service"));
        assert!(!valid_unit("--force.service"));
        assert!(!valid_unit("$(id).service"));
    }

    #[test]
    fn times() {
        assert!(valid_time("2026-12-08 10:00"));
        assert!(valid_time("-1h"));
        assert!(valid_time("today"));
        assert!(!valid_time("$(id)"));
        assert!(!valid_time("1; reboot"));
        assert!(!valid_time(""));
    }

    #[test]
    fn sizes_and_times_read_well() {
        assert_eq!(bytes_text(512), "512 B");
        assert_eq!(bytes_text(12_345_678), "12.3 MB");
        assert_eq!(cpu_text(850_000_000), "850 ms");
        assert_eq!(cpu_text(1_500_000_000), "1.5 s");
        assert_eq!(cpu_text(42_900_000_000), "42 s");
        assert_eq!(cpu_text(184_000_000_000), "3 min 4 s");
        assert_eq!(cpu_text(7_500_000_000_000), "2 h 5 min");
    }
}
