// SPDX-License-Identifier: GPL-3.0-or-later
//! The Scheduled jobs tool (page 6): a host's cron jobs (user and root
//! crontabs, `/etc/crontab`, `/etc/cron.d`) and systemd timers, read,
//! shown in plain words, and changed, over the host's SSH connection with
//! no agent on it. The commands and the parsers of their output, shared by
//! the apps, the web page and the phone; they run each command with the
//! one-shot exec Services and Docker use.
//!
//! - Every command runs under `sh` and prints its errors on its output.
//! - **Reading never fails.** What the user may not read is a note
//!   ([`JobList::needs_sudo`]); a host without a journal or syslog shows
//!   its jobs with last run "unknown"; no crontab, no `crontab`, BusyBox
//!   cron and no systemd are all just fewer jobs.
//! - **A write keeps the rest of the file byte for byte.** It reads the
//!   crontab, changes the one line it was told to, and writes it back with
//!   `crontab -`. Lines OpnTerm adds end in ` # opnterm:<id> <name>`; a
//!   paused line is commented out with `#opnterm-paused ` in front, so
//!   Resume restores it exactly. Only crontab jobs are added, edited and
//!   deleted; `/etc/cron.d` files and timers get Run now, Pause and Resume
//!   (their Edit opens the file in Files).
//! - **Cron failures are recorded by the line itself.** Cron rarely logs a
//!   job's exit status, so a line OpnTerm writes (add, and every save of an
//!   edit) wraps the command: `( <command> ); s=$?; [ $s -eq 0 ] || { command
//!   -v logger >/dev/null 2>&1 && logger -t opnterm-job "<id> exit $s"; };
//!   exit $s` ([`tail`]). It runs in cron's `/bin/sh`, leaves the command's
//!   output and exit status alone, logs only a failure, and does nothing
//!   without `logger`. Reading shows the command without it (only a line with
//!   OpnTerm's marker and exactly this tail is unwrapped) and reads the
//!   `opnterm-job` lines of the journal, syslog or `/var/log/messages` as the
//!   last run's failure and exit code, and for the alerts. A hand-written
//!   line gets the tail when it is saved through OpnTerm, never on read;
//!   Pause and Resume keep the line byte for byte. A command with a `#`
//!   comment or a bare `%` cannot be wrapped (the comment would swallow the
//!   `)`, the `%` would cut it), so it is written as typed.
//! - **Alerts per job.** The id in a line's marker ends in `!` when the job's
//!   "Alert me if it fails" is off (`# opnterm:<id>! <name>`); a line without
//!   it alerts (the host's Scheduled job alerts is the master switch).
//! - **Root goes through the host's sudo password**, like Services
//!   ([`Access`]): given to `sudo -S` on its input by the shell's own
//!   `printf`, never in a process's arguments and never stored.
//! - **Nothing a user types reaches the shell unquoted.** The job's text
//!   travels in environment variables of `awk`, single-quoted; a command
//!   with a newline is refused and every `%` is escaped for cron.

use crate::services::{as_root, sh};
use crate::tmux::shell_quote;

/// The marker after a line OpnTerm added: ` # opnterm:<id> <name>`.
pub const MARKER: &str = "# opnterm:";
/// What a paused line starts with.
pub const PAUSED: &str = "#opnterm-paused ";
/// The longest command and name, in bytes.
pub const MAX_COMMAND: usize = 4096;
pub const MAX_NAME: usize = 100;

/// How a command may run as root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access<'a> {
    /// As the signed-in user: its own crontab, the world-readable files.
    User,
    /// As root: directly when signed in as root, else through `sudo` with
    /// the host's sudo password (`sudo -n` when none is saved).
    Sudo { password: Option<&'a str> },
}

impl Access<'_> {
    fn password(&self) -> Option<&str> {
        match self {
            Access::User => None,
            Access::Sudo { password } => *password,
        }
    }

    fn sudo(&self) -> bool {
        matches!(self, Access::Sudo { .. })
    }
}

/// Why a job was refused before anything ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    EmptyCommand,
    /// A newline, carriage return or other control character.
    Control(&'static str),
    /// A command ending in a backslash would swallow the marker.
    TrailingBackslash,
    TooLong(&'static str),
    /// Text holding the marker's own `# opnterm:`.
    Marker(&'static str),
    BadSchedule(String),
    /// Weekly with no day chosen.
    NoDays,
    BadUser,
    /// Only crontab jobs are changed here.
    NotCrontab,
    /// The job has no line to change.
    NoLine,
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobError::EmptyCommand => write!(f, "Give the job a command."),
            JobError::Control(what) => write!(f, "The {what} cannot hold a line break."),
            JobError::TrailingBackslash => {
                write!(f, "The command cannot end in a backslash.")
            }
            JobError::TooLong(what) => write!(f, "The {what} is too long."),
            JobError::Marker(what) => write!(f, "The {what} cannot contain \"{MARKER}\"."),
            JobError::BadSchedule(s) => write!(f, "{s}"),
            JobError::NoDays => write!(f, "Pick at least one day."),
            JobError::BadUser => write!(f, "That user name is not one OpnTerm runs commands as."),
            JobError::NotCrontab => write!(
                f,
                "Only crontab jobs are changed here. Open the file in Files to edit it."
            ),
            JobError::NoLine => write!(f, "That job has no line to change."),
        }
    }
}

impl std::error::Error for JobError {}

// ===== the schedule =====

/// When a job runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Schedule {
    /// Five cron fields (or an `@` shortcut other than `@reboot`).
    Cron(Cron),
    /// `@reboot`.
    Reboot,
    /// A systemd timer: its plain words, and the expression they came from.
    Timer { words: String, expr: String },
    /// Not understood: shown as written.
    Raw(String),
}

/// A parsed 5-field cron expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    /// What was written, for editing and display.
    pub expr: String,
    minutes: u64,
    hours: u32,
    /// Bits 1..=31.
    doms: u32,
    /// Bits 1..=12.
    months: u16,
    /// Bits 0..=6, 0 is Sunday.
    dows: u8,
    dom_star: bool,
    dow_star: bool,
}

fn field(s: &str, lo: u32, hi: u32, names: &[&str], names_from: u32) -> Option<u64> {
    let mut bits = 0u64;
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => (r, st.parse::<u32>().ok().filter(|n| *n > 0)?),
            None => (part, 1),
        };
        let value = |v: &str| -> Option<u32> {
            if let Ok(n) = v.parse::<u32>() {
                return Some(n);
            }
            let lower = v.to_ascii_lowercase();
            names
                .iter()
                .position(|n| *n == lower)
                .map(|i| i as u32 + names_from)
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((x, y)) = range.split_once('-') {
            (value(x)?, value(y)?)
        } else {
            let v = value(range)?;
            // "5/10" means from 5 to the top, as in Vixie cron.
            (v, if part.contains('/') { hi } else { v })
        };
        if a < lo || b > hi.max(7) || a > b {
            return None;
        }
        let mut v = a;
        while v <= b {
            if v > 63 {
                return None;
            }
            bits |= 1 << v;
            v += step;
        }
    }
    (bits != 0).then_some(bits)
}

const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const DAY_NAMES: [&str; 7] = [
    "Sundays",
    "Mondays",
    "Tuesdays",
    "Wednesdays",
    "Thursdays",
    "Fridays",
    "Saturdays",
];
const DAY_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl Schedule {
    /// Reads a cron schedule: five fields, or `@hourly`, `@daily`
    /// (`@midnight`), `@weekly`, `@monthly`, `@yearly` (`@annually`) or
    /// `@reboot`. Lists (`1,15`), ranges (`1-5`), steps (`*/15`, `0-30/10`)
    /// and the three-letter day and month names are understood.
    pub fn parse(s: &str) -> Result<Schedule, JobError> {
        let s = s.trim();
        let bad = || {
            JobError::BadSchedule(format!(
                "\"{s}\" is not a cron schedule (minute hour day month weekday)."
            ))
        };
        if let Some(word) = s.strip_prefix('@') {
            return match word.to_ascii_lowercase().as_str() {
                "reboot" => Ok(Schedule::Reboot),
                "hourly" => Schedule::parse_fields("0 * * * *", s),
                "daily" | "midnight" => Schedule::parse_fields("0 0 * * *", s),
                "weekly" => Schedule::parse_fields("0 0 * * 0", s),
                "monthly" => Schedule::parse_fields("0 0 1 * *", s),
                "yearly" | "annually" => Schedule::parse_fields("0 0 1 1 *", s),
                _ => Err(bad()),
            };
        }
        Schedule::parse_fields(s, s)
    }

    fn parse_fields(fields: &str, shown: &str) -> Result<Schedule, JobError> {
        let bad = || {
            JobError::BadSchedule(format!(
                "\"{shown}\" is not a cron schedule (minute hour day month weekday)."
            ))
        };
        let f: Vec<&str> = fields.split_whitespace().collect();
        if f.len() != 5 {
            return Err(bad());
        }
        let minutes = field(f[0], 0, 59, &[], 0).ok_or_else(bad)?;
        let hours = field(f[1], 0, 23, &[], 0).ok_or_else(bad)? as u32;
        let doms = field(f[2], 1, 31, &[], 0).ok_or_else(bad)? as u32;
        let months = field(f[3], 1, 12, &MONTHS, 1).ok_or_else(bad)? as u16;
        let mut dows = field(f[4], 0, 7, &DAYS, 0).ok_or_else(bad)?;
        // 7 is Sunday too.
        if dows & (1 << 7) != 0 {
            dows = (dows & !(1 << 7)) | 1;
        }
        Ok(Schedule::Cron(Cron {
            expr: shown.to_string(),
            minutes,
            hours,
            doms,
            months,
            dows: dows as u8,
            dom_star: f[2].starts_with('*'),
            dow_star: f[4].starts_with('*'),
        }))
    }

    /// The schedule as cron text, for editing.
    pub fn expr(&self) -> String {
        match self {
            Schedule::Cron(c) => c.expr.clone(),
            Schedule::Reboot => "@reboot".into(),
            Schedule::Timer { expr, .. } => expr.clone(),
            Schedule::Raw(s) => s.clone(),
        }
    }

    /// The schedule in plain words: "every day at 2:00", "Sundays at
    /// 3:00", "every 15 minutes", "twice a day".
    pub fn words(&self) -> String {
        match self {
            Schedule::Cron(c) => c.words(),
            Schedule::Reboot => "at startup".into(),
            Schedule::Timer { words, .. } => words.clone(),
            Schedule::Raw(s) => s.clone(),
        }
    }

    /// The first run after `t`, both in the host's wall-clock seconds (see
    /// [`days_from_civil`]); `None` for `@reboot`, timers (systemd says
    /// when) and text that is not a schedule.
    pub fn next_after(&self, t: i64) -> Option<i64> {
        match self {
            Schedule::Cron(c) => c.next_after(t),
            _ => None,
        }
    }
}

impl Cron {
    fn has(bits: u64, v: u32) -> bool {
        bits & (1u64 << v) != 0
    }

    fn day_matches(&self, month: u32, dom: u32, dow: u32) -> bool {
        if !Self::has(self.months as u64, month) {
            return false;
        }
        let d = Self::has(self.doms as u64, dom);
        let w = Self::has(self.dows as u64, dow);
        // Both restricted: either; else both (a star matches anything).
        if !self.dom_star && !self.dow_star {
            d || w
        } else {
            d && w
        }
    }

    fn next_after(&self, t: i64) -> Option<i64> {
        let start = t.div_euclid(60) * 60 + 60;
        let day0 = start.div_euclid(86_400);
        let first_min = (start.rem_euclid(86_400) / 60) as u32;
        // Ten years covers every valid date (29 February, 31st...).
        for d in 0..(366 * 10) {
            let day = day0 + d;
            let (_, m, dom) = civil_from_days(day);
            let dow = (day + 4).rem_euclid(7) as u32;
            if !self.day_matches(m, dom, dow) {
                continue;
            }
            let from = if d == 0 { first_min } else { 0 };
            for h in 0..24u32 {
                if !Self::has(self.hours as u64, h) {
                    continue;
                }
                for mi in 0..60u32 {
                    if h * 60 + mi >= from && Self::has(self.minutes, mi) {
                        return Some(day * 86_400 + i64::from(h * 3600 + mi * 60));
                    }
                }
            }
        }
        None
    }

    fn list(bits: u64, lo: u32, hi: u32) -> Vec<u32> {
        (lo..=hi).filter(|v| Self::has(bits, *v)).collect()
    }

    fn words(&self) -> String {
        let mins = Self::list(self.minutes, 0, 59);
        let hours = Self::list(self.hours as u64, 0, 23);
        let doms = Self::list(self.doms as u64, 1, 31);
        let months = Self::list(self.months as u64, 1, 12);
        let dows = Self::list(self.dows as u64, 0, 6);
        let raw = || format!("cron {}", self.expr);
        let every_dom = self.doms == 0xFFFF_FFFE;
        let every_month = self.months == 0x1FFE;
        let every_dow = self.dows == 0x7F;
        let one_minute = mins.len() == 1;
        if every_month && every_dom && every_dow {
            if hours.len() == 24 {
                if mins.len() == 60 {
                    return "every minute".into();
                }
                if one_minute {
                    return if mins[0] == 0 {
                        "every hour".into()
                    } else {
                        format!("every hour at :{:02}", mins[0])
                    };
                }
                let step = mins.get(1).map_or(0, |m| m - mins[0]);
                if mins[0] == 0
                    && step > 0
                    && 60 % step == 0
                    && mins.windows(2).all(|w| w[1] - w[0] == step)
                {
                    return format!("every {step} minutes");
                }
                return raw();
            }
            return match (one_minute, hours.as_slice()) {
                (true, [h]) => format!("every day at {h}:{:02}", mins[0]),
                (true, [_, _]) => "twice a day".into(),
                _ => raw(),
            };
        }
        if !(one_minute && hours.len() == 1) {
            return raw();
        }
        let time = format!("{}:{:02}", hours[0], mins[0]);
        if every_month && every_dom {
            return match dows.as_slice() {
                [d] => format!("{} at {time}", DAY_NAMES[*d as usize]),
                [1, 2, 3, 4, 5] => format!("weekdays at {time}"),
                [0, 6] => format!("weekends at {time}"),
                list => {
                    let names: Vec<&str> = list.iter().map(|d| DAY_SHORT[*d as usize]).collect();
                    format!("{} at {time}", names.join(", "))
                }
            };
        }
        if every_month && every_dow {
            return match doms.as_slice() {
                [1] => format!("on the 1st of every month at {time}"),
                [d] => format!("on day {d} of every month at {time}"),
                _ => raw(),
            };
        }
        if every_dow && doms.len() == 1 && months.len() == 1 {
            return format!(
                "on {} {} at {time}",
                doms[0],
                MONTH_SHORT[months[0] as usize - 1]
            );
        }
        raw()
    }
}

// ----- dates -----

/// Days since 1970-01-01 of a civil date.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date (year, month 1-12, day 1-31) of a day count.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Wall-clock seconds ("as if UTC") of a civil date and time. Every time
/// in this module is the host's own wall clock in these seconds.
pub fn wall(y: i64, m: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
    days_from_civil(y, m, d) * 86_400 + i64::from(h * 3600 + mi * 60 + s)
}

/// "Today 2:00", "Tomorrow 2:00", "Sun 3:00" (within the next days),
/// "Yesterday 9:00", "Dec 20 3:00".
pub fn when_text(at: i64, now: i64) -> String {
    let day = at.div_euclid(86_400);
    let today = now.div_euclid(86_400);
    let secs = at.rem_euclid(86_400);
    let time = format!("{}:{:02}", secs / 3600, secs % 3600 / 60);
    let name = match day - today {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        -1 => "Yesterday".to_string(),
        d if (2..7).contains(&d) || (-6..=-2).contains(&d) => {
            DAY_SHORT[(day + 4).rem_euclid(7) as usize].to_string()
        }
        _ => {
            let (_, m, d) = civil_from_days(day);
            format!("{} {d}", MONTH_SHORT[m as usize - 1])
        }
    };
    format!("{name} {time}")
}

// ===== the draft the New / Edit panel builds =====

/// What the Runs chips choose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DraftKind {
    Hourly,
    #[default]
    Daily,
    Weekly,
    Monthly,
    Custom,
}

impl DraftKind {
    pub const ALL: [DraftKind; 5] = [
        DraftKind::Hourly,
        DraftKind::Daily,
        DraftKind::Weekly,
        DraftKind::Monthly,
        DraftKind::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DraftKind::Hourly => "Hourly",
            DraftKind::Daily => "Daily",
            DraftKind::Weekly => "Weekly",
            DraftKind::Monthly => "Monthly",
            DraftKind::Custom => "Custom",
        }
    }
}

/// The day chips, Monday first, as cron weekday numbers.
pub const DAY_CHIPS: [(&str, u8); 7] = [
    ("Mo", 1),
    ("Tu", 2),
    ("We", 3),
    ("Th", 4),
    ("Fr", 5),
    ("Sa", 6),
    ("Su", 0),
];

/// The Runs part of the New / Edit panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleDraft {
    pub kind: DraftKind,
    /// Weekly: the days, as cron weekday numbers (0 is Sunday).
    pub days: Vec<u8>,
    /// "at": hour and minute (Hourly uses the minute only).
    pub hour: u8,
    pub minute: u8,
    /// Monthly: the day of the month.
    pub day_of_month: u8,
    /// Custom: the cron text.
    pub custom: String,
}

impl Default for ScheduleDraft {
    fn default() -> Self {
        ScheduleDraft {
            kind: DraftKind::Daily,
            days: vec![0],
            hour: 4,
            minute: 0,
            day_of_month: 1,
            custom: String::new(),
        }
    }
}

impl ScheduleDraft {
    /// The cron line's schedule ("cron: 0 4 * * 0" in the panel).
    pub fn cron(&self) -> Result<String, JobError> {
        // Only what the kind uses is checked: Custom hides all of them,
        // Hourly its hour, and only Monthly has a day of the month.
        let uses_hour = !matches!(self.kind, DraftKind::Custom | DraftKind::Hourly);
        let uses_minute = self.kind != DraftKind::Custom;
        if (uses_hour && self.hour > 23)
            || (uses_minute && self.minute > 59)
            || (self.kind == DraftKind::Monthly && !(1..=31).contains(&self.day_of_month))
        {
            return Err(JobError::BadSchedule(
                "That time is not a clock time.".into(),
            ));
        }
        let (h, m) = (self.hour, self.minute);
        let text = match self.kind {
            DraftKind::Hourly => format!("{m} * * * *"),
            DraftKind::Daily => format!("{m} {h} * * *"),
            DraftKind::Weekly => {
                let mut days: Vec<u8> = self.days.iter().copied().filter(|d| *d <= 6).collect();
                if days.is_empty() {
                    return Err(JobError::NoDays);
                }
                // Monday first, as the chips are.
                days.sort_by_key(|d| (*d + 6) % 7);
                days.dedup();
                let list: Vec<String> = days.iter().map(u8::to_string).collect();
                format!("{m} {h} * * {}", list.join(","))
            }
            DraftKind::Monthly => format!("{m} {h} {} * *", self.day_of_month),
            DraftKind::Custom => self.custom.split_whitespace().collect::<Vec<_>>().join(" "),
        };
        Schedule::parse(&text)?;
        Ok(text)
    }

    /// The draft for an existing schedule, for the Edit panel: the preset
    /// it fits, else Custom.
    pub fn from_schedule(s: &Schedule) -> ScheduleDraft {
        let custom = ScheduleDraft {
            kind: DraftKind::Custom,
            custom: s.expr(),
            ..ScheduleDraft::default()
        };
        let Schedule::Cron(c) = s else { return custom };
        let f: Vec<&str> = c.expr.split_whitespace().collect();
        if f.len() != 5 {
            return custom;
        }
        let num = |t: &str, max: u32| t.parse::<u32>().ok().filter(|n| *n <= max);
        let Some(minute) = num(f[0], 59) else {
            return custom;
        };
        let base = ScheduleDraft {
            minute: minute as u8,
            ..ScheduleDraft::default()
        };
        if f[1] == "*" && f[2] == "*" && f[3] == "*" && f[4] == "*" {
            return ScheduleDraft {
                kind: DraftKind::Hourly,
                ..base
            };
        }
        let Some(hour) = num(f[1], 23) else {
            return custom;
        };
        let base = ScheduleDraft {
            hour: hour as u8,
            ..base
        };
        if f[3] != "*" {
            return custom;
        }
        if f[2] == "*" && f[4] == "*" {
            return ScheduleDraft {
                kind: DraftKind::Daily,
                ..base
            };
        }
        if f[2] == "*" {
            let days: Option<Vec<u8>> = f[4]
                .split(',')
                .map(|d| d.parse::<u8>().ok().filter(|d| *d <= 6))
                .collect();
            if let Some(days) = days {
                return ScheduleDraft {
                    kind: DraftKind::Weekly,
                    days,
                    ..base
                };
            }
            return custom;
        }
        if f[4] == "*"
            && let Some(d) = num(f[2], 31).filter(|d| *d >= 1)
        {
            return ScheduleDraft {
                kind: DraftKind::Monthly,
                day_of_month: d as u8,
                ..base
            };
        }
        custom
    }
}

/// Who a new job runs as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunAs {
    /// The signed-in user's own crontab.
    #[default]
    User,
    /// Root's crontab (through the host's sudo password).
    Root,
}

/// What the New / Edit panel collects. ("Alert me if it fails" is the
/// host's Scheduled job alerts setting, not part of the line.)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobDraft {
    pub name: String,
    pub command: String,
    pub schedule: ScheduleDraft,
    pub run_as: RunAs,
    /// "Alert me if it fails" (the host's Scheduled job alerts must be on
    /// too). Written to the marker as a trailing `!` on the id when off.
    pub alert: bool,
}

/// A short id for a new line's marker.
pub fn new_job_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 36
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn clean_text(s: &str, what: &'static str, max: usize) -> Result<String, JobError> {
    if s.chars().any(char::is_control) && s.chars().any(|c| c != '\t' && c.is_control()) {
        return Err(JobError::Control(what));
    }
    if s.len() > max {
        return Err(JobError::TooLong(what));
    }
    Ok(s.trim().to_string())
}

/// `%` is cron's line break: escaped, so what is typed is what runs.
fn escape_percent(s: &str) -> String {
    s.replace('%', "\\%")
}

fn unescape_percent(s: &str) -> String {
    s.replace("\\%", "%")
}

/// The log tag a failed job is recorded under.
pub const LOG_TAG: &str = "opnterm-job";

/// What follows the command inside OpnTerm's wrapper, for a marker id
/// `id` (with its `!` when the job's alert is off): the closing of the
/// subshell, then the failure record. The line is `( <command><tail>`.
pub fn tail(id: &str) -> String {
    format!(
        " ); s=$?; [ $s -eq 0 ] || {{ command -v logger >/dev/null 2>&1 && logger -t {LOG_TAG} \"{id} exit $s\"; }}; exit $s"
    )
}

/// A `#` that starts a word: a comment for `sh`, which would swallow the
/// wrapper's `)`. (Over-careful: one in quotes counts too.)
fn has_comment(command: &str) -> bool {
    let mut prev: Option<char> = None;
    for c in command.chars() {
        if c == '#' && prev.is_none_or(|p| p.is_whitespace() || ";&|(){}".contains(p)) {
            return true;
        }
        prev = Some(c);
    }
    false
}

/// `command` (cron text) wrapped with the failure record for `id`.
fn wrapped(command: &str, id: &str) -> String {
    // A bare `%` (a line OpnTerm did not write) would cut the wrapper.
    let bare_percent = command
        .char_indices()
        .any(|(i, c)| c == '%' && !command[..i].ends_with('\\'));
    if has_comment(command) || bare_percent {
        command.to_string()
    } else {
        format!("( {command}{}", tail(id))
    }
}

/// The command inside the wrapper, when `text` is exactly `( <command>` +
/// [`tail`]`(id)`.
fn unwrapped<'a>(text: &'a str, id: &str) -> Option<&'a str> {
    let inner = text.strip_prefix("( ")?.strip_suffix(tail(id).as_str())?;
    (!inner.is_empty()).then_some(inner)
}

/// The crontab line for a draft (without a paused prefix).
pub fn job_line(draft: &JobDraft, id: &str) -> Result<String, JobError> {
    job_line_keeping(draft, id, None)
}

/// [`job_line`]; `keep` is the command's original cron text when the draft
/// leaves the command as it was, so its bytes stay (a bare `%` in a line
/// OpnTerm did not write is not turned into `\%`).
fn job_line_keeping(draft: &JobDraft, id: &str, keep: Option<&str>) -> Result<String, JobError> {
    let command = clean_text(&draft.command, "command", MAX_COMMAND)?;
    if command.is_empty() {
        return Err(JobError::EmptyCommand);
    }
    if command.ends_with('\\') {
        return Err(JobError::TrailingBackslash);
    }
    if command.contains(MARKER) {
        return Err(JobError::Marker("command"));
    }
    let name = clean_text(&draft.name, "name", MAX_NAME)?;
    if name.contains(MARKER) {
        return Err(JobError::Marker("name"));
    }
    if !valid_id(id) {
        return Err(JobError::BadSchedule("That job id is not valid.".into()));
    }
    let cron = draft.schedule.cron()?;
    let bang = if draft.alert { "" } else { "!" };
    let command = keep.map_or_else(|| escape_percent(&command), str::to_string);
    let command = wrapped(&command, &format!("{id}{bang}"));
    let mut line = format!("{cron} {command} {MARKER}{id}{bang}");
    if !name.is_empty() {
        line.push(' ');
        line.push_str(&escape_percent(&name));
    }
    Ok(line)
}

/// What an approver is shown for a write to `job`'s line: the cron line as
/// it stands (never the shell command that changes it: that can hold the
/// sudo password).
pub fn job_approval_text(job: &Job) -> String {
    job.raw.clone().unwrap_or_else(|| job.command.clone())
}

/// What an approver is shown for adding or saving `draft`: its cron line.
pub fn draft_approval_text(draft: &JobDraft, id: &str) -> String {
    job_line(draft, id).unwrap_or_default()
}

// ===== the jobs =====

/// Where a job is defined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A user's crontab.
    Crontab { user: String },
    /// `/etc/crontab` or a file of `/etc/cron.d`.
    CronD { file: String },
    /// A systemd timer (`certbot.timer`).
    Timer { unit: String },
}

impl Source {
    /// "root · crontab", "/etc/cron.d", "systemd timer".
    pub fn label(&self) -> String {
        match self {
            Source::Crontab { user } => format!("{user} · crontab"),
            Source::CronD { file } => {
                if file == "/etc/crontab" {
                    "/etc/crontab".into()
                } else {
                    "/etc/cron.d".into()
                }
            }
            Source::Timer { .. } => "systemd timer".into(),
        }
    }
}

/// How the last run went, as far as the host's logs say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastRun {
    /// When it started, in host wall-clock seconds.
    pub at: i64,
    /// `None`: the log says it ran, not how it ended (cron logs its
    /// starts, rarely its failures).
    pub ok: Option<bool>,
    pub exit: Option<i32>,
    /// How long it took, in seconds.
    pub took: Option<u32>,
}

/// One scheduled job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// `opnterm:<id>` for a line OpnTerm added, else where it is found
    /// (`crontab:root:2`, `cron.d:/etc/cron.d/x:0`, `timer:certbot.timer`).
    pub id: String,
    pub name: String,
    /// The command (cron text with `\%` shown as `%`), or the timer's unit.
    pub command: String,
    pub schedule: Schedule,
    pub source: Source,
    /// Who runs it (a cron.d line names one; a crontab is its owner's).
    pub run_as: String,
    pub paused: bool,
    /// Its failures alert (crontab lines: no `!` on the marker's id; every
    /// other source follows the host setting alone).
    pub alert: bool,
    pub last: Option<LastRun>,
    /// The next run, in host wall-clock seconds.
    pub next: Option<i64>,
    /// The line as written in the file (crontab and cron.d jobs); what
    /// the write commands look for.
    pub raw: Option<String>,
    /// Which of the identical lines of the file it is (1 is the first).
    pub occurrence: u32,
}

impl Job {
    pub fn failed(&self) -> bool {
        self.last.as_ref().is_some_and(|l| l.ok == Some(false))
    }

    /// Only crontab jobs are edited and deleted here.
    pub fn editable(&self) -> bool {
        matches!(self.source, Source::Crontab { .. }) && self.raw.is_some()
    }

    /// "Today 2:00 · ok 3m 12s", "Today 12:00 · failed (exit 1)",
    /// "Today 0:00" (ran, outcome not logged), "unknown".
    pub fn last_text(&self, now: i64) -> String {
        let Some(l) = &self.last else {
            return "unknown".into();
        };
        let mut s = when_text(l.at, now);
        match (l.ok, l.exit) {
            (Some(true), _) => {
                s.push_str(" · ok");
                if let Some(t) = l.took {
                    s.push(' ');
                    s.push_str(&took_text(t));
                }
            }
            (Some(false), Some(code)) => s.push_str(&format!(" · failed (exit {code})")),
            (Some(false), None) => s.push_str(" · failed"),
            (None, _) => {}
        }
        s
    }

    /// "Tomorrow 2:00", or a dash for a paused or unknown one.
    pub fn next_text(&self, now: i64) -> String {
        match (self.paused, self.next) {
            (false, Some(at)) => when_text(at, now),
            _ => "\u{2014}".into(),
        }
    }
}

/// "3m 12s", "45s", "1h 2m".
pub fn took_text(secs: u32) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

/// What reading the host gave: the jobs it could read, and what it could
/// not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobList {
    pub jobs: Vec<Job>,
    /// The host's clock, in wall-clock seconds (for "Today", "Tomorrow").
    pub now: i64,
    /// Crontabs of other users could not be read: asking again as root
    /// (the host's sudo password) shows them.
    pub needs_sudo: bool,
    /// A journal or syslog was read, so last runs are known.
    pub last_known: bool,
    /// The host has systemd timers.
    pub has_timers: bool,
}

/// The list's filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JobFilter {
    #[default]
    All,
    Failed,
    Paused,
}

impl JobFilter {
    pub const ALL: [JobFilter; 3] = [JobFilter::All, JobFilter::Failed, JobFilter::Paused];

    pub fn label(self) -> &'static str {
        match self {
            JobFilter::All => "All",
            JobFilter::Failed => "Failed",
            JobFilter::Paused => "Paused",
        }
    }

    pub fn keeps(self, j: &Job) -> bool {
        match self {
            JobFilter::All => true,
            JobFilter::Failed => j.failed(),
            JobFilter::Paused => j.paused,
        }
    }
}

/// The jobs the filter and the search (name, command or schedule in
/// words, any case) keep, in the host's order.
pub fn shown_jobs<'a>(list: &'a [Job], filter: JobFilter, search: &str) -> Vec<&'a Job> {
    let q = search.trim().to_lowercase();
    list.iter()
        .filter(|j| filter.keeps(j))
        .filter(|j| {
            q.is_empty()
                || j.name.to_lowercase().contains(&q)
                || j.command.to_lowercase().contains(&q)
                || j.schedule.words().to_lowercase().contains(&q)
        })
        .collect()
}

/// "1 failed · 1 paused", or "" when neither.
pub fn counts_text(list: &[Job]) -> String {
    let failed = list.iter().filter(|j| j.failed()).count();
    let paused = list.iter().filter(|j| j.paused).count();
    let mut parts = Vec::new();
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if paused > 0 {
        parts.push(format!("{paused} paused"));
    }
    parts.join(" \u{b7} ")
}

// ===== reading =====

const M_NOW: &str = "@@opnterm-now";
const M_CRONTAB: &str = "@@opnterm-crontab";
const M_RC: &str = "@@opnterm-rc";
const M_CROND: &str = "@@opnterm-crond";
const M_TIMERS: &str = "@@opnterm-timers";
const M_TIMER: &str = "@@opnterm-timer";
const M_SERVICE: &str = "@@opnterm-service";
const M_LOG: &str = "@@opnterm-log";
const M_DENIED: &str = "@@opnterm-denied";
/// Printed when the root read was asked for, outside sudo...
const M_ASKED: &str = "@@opnterm-asked-root";
/// ...and printed inside the root part: when it is missing, sudo did not
/// run it (no password, a wrong or stale one, no sudo).
const M_ROOTED: &str = "@@opnterm-rooted";

/// The jobs of the host in one command: the crontab (the user's, or with
/// [`Access::Sudo`] every user's), `/etc/crontab` and `/etc/cron.d`, the
/// systemd timers with their last results, and the cron log (the journal,
/// else syslog, else `/var/log/cron`). Prints a section per source for
/// [`parse_list`]; exits 0 whatever is missing.
pub fn read_command(access: Access) -> String {
    let spool = "for d in /var/spool/cron/crontabs /var/spool/cron /etc/crontabs; do \
         [ -d \"$d\" ] || continue; \
         for f in \"$d\"/*; do \
         [ -f \"$f\" ] || continue; b=${f##*/}; [ \"$b\" = cron.update ] && continue; \
         echo \"@@opnterm-crontab $b\"; cat \"$f\" 2>&1; echo \"@@opnterm-rc 0\"; done; done";
    // The user's own crontab: always read first, as the user, so a refused
    // sudo never hides it.
    let own = "echo \"@@opnterm-crontab $U\"; \
         if command -v crontab >/dev/null 2>&1; then crontab -l 2>/dev/null; echo \"@@opnterm-rc $?\"; \
         else echo \"@@opnterm-rc 127\"; fi";
    let denied = "if [ \"$(id -u)\" != 0 ]; then \
         for d in /var/spool/cron/crontabs /var/spool/cron /etc/crontabs; do \
         [ -d \"$d\" ] || continue; \
         if ! ls \"$d\" >/dev/null 2>&1; then echo @@opnterm-denied; continue; fi; \
         for f in \"$d\"/*; do [ -f \"$f\" ] && [ ! -r \"$f\" ] && echo @@opnterm-denied; done; \
         done; fi";
    // The cron log (the journal, else syslog, else `/var/log/cron`), then
    // the `opnterm-job` failure lines OpnTerm's wrapper logs (the journal by
    // tag; else syslog and `/var/log/messages`, where `logger` writes).
    let tags = "grep -hE 'opnterm-job(\\[[0-9]+\\])?: ' /var/log/syslog /var/log/messages 2>/dev/null | tail -n 500";
    let logs = format!(
        "if command -v journalctl >/dev/null 2>&1 && [ -d /run/systemd/system ] \
         && journalctl -n 1 --no-pager >/dev/null 2>&1 \
         && [ -n \"$(journalctl -n 1 --no-pager -q 2>/dev/null)\" ]; then \
         echo '@@opnterm-log journal'; \
         journalctl -u cron -u crond -u cronie -u atd --since '-7 days' --no-pager -o short-iso -q 2>/dev/null | tail -n 3000; \
         journalctl -t {LOG_TAG} --since '-7 days' --no-pager -o short-iso -q 2>/dev/null | tail -n 500; \
         elif [ -r /var/log/syslog ]; then echo '@@opnterm-log syslog'; \
         grep -E 'CRON|crond|CROND' /var/log/syslog 2>/dev/null | tail -n 3000; {tags}; \
         elif [ -r /var/log/cron ]; then echo '@@opnterm-log syslog'; \
         grep -E 'CRON|crond|CROND' /var/log/cron 2>/dev/null | tail -n 3000; {tags}; \
         elif [ -r /var/log/messages ]; then echo '@@opnterm-log syslog'; {tags}; \
         else echo '@@opnterm-log none'; fi"
    );
    let logs = logs.as_str();
    let timers = "if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then \
         echo '@@opnterm-timers'; \
         L=$(systemctl list-timers --all --no-pager --no-legend 2>/dev/null); echo \"$L\"; \
         for t in $(echo \"$L\" | grep -o '[^ ]*\\.timer' | sort -u | head -n 100); do \
         echo \"@@opnterm-timer $t\"; \
         systemctl show \"$t\" --no-pager -p Description -p Unit -p ActiveState -p TimersCalendar -p TimersMonotonic 2>/dev/null; \
         s=$(systemctl show \"$t\" -p Unit 2>/dev/null | sed 's/^Unit=//'); \
         echo \"@@opnterm-service $s\"; \
         [ -n \"$s\" ] && systemctl show \"$s\" --no-pager -p Result -p ExecMainStatus -p ExecMainStartTimestamp -p ExecMainExitTimestamp 2>/dev/null; \
         done; fi";
    let rooted = |script: &str| as_root(&sh(script), access.password());
    let (crontabs, logs) = if access.sudo() {
        // One sudo attempt for the crontabs; the logs go through it only
        // when it worked (else the user's own read), so a wrong password is
        // tried once per read, not twice. Its failure text is noise: the
        // missing `@@opnterm-rooted` says it.
        (
            format!(
                "{own}; echo {M_ASKED}; \
                 O=$({{ {}; }} 2>/dev/null); printf '%s\\n' \"$O\"; \
                 case \"$O\" in *{M_ROOTED}*) K=1;; *) K=;; esac",
                rooted(&format!("echo {M_ROOTED}; {spool}"))
            ),
            format!(
                "if [ -n \"$K\" ]; then {{ {}; }} 2>/dev/null; else {logs}; fi",
                rooted(logs)
            ),
        )
    } else {
        (format!("{own}; {denied}"), logs.to_string())
    };
    sh(&format!(
        "LC_ALL=C; export LC_ALL; U=$(id -un 2>/dev/null); \
         echo '{M_NOW}'; date '+%s %z' 2>/dev/null; \
         {crontabs}; \
         for f in /etc/crontab /etc/cron.d/*; do \
         [ -f \"$f\" ] || continue; case \"${{f##*/}}\" in .*|*~|*.dpkg-*|*.rpm*) continue;; esac; \
         echo \"@@opnterm-crond $f\"; cat \"$f\" 2>/dev/null; done; \
         {timers}; \
         {logs}; \
         exit 0"
    ))
}

#[derive(Debug, Default)]
struct Section<'a> {
    name: &'a str,
    arg: &'a str,
    lines: Vec<&'a str>,
}

fn sections(out: &str) -> Vec<Section<'_>> {
    const NAMES: [&str; 11] = [
        M_NOW, M_CRONTAB, M_RC, M_CROND, M_TIMERS, M_TIMER, M_SERVICE, M_LOG, M_DENIED, M_ASKED,
        M_ROOTED,
    ];
    let mut list: Vec<Section> = Vec::new();
    for line in out.lines() {
        let line = line.trim_end_matches('\r');
        let head = line.split_whitespace().next().unwrap_or("");
        if NAMES.contains(&head) && line.starts_with("@@") {
            let arg = line[head.len()..].trim();
            list.push(Section {
                name: head,
                arg,
                lines: Vec::new(),
            });
            continue;
        }
        if let Some(s) = list.last_mut() {
            s.lines.push(line);
        }
    }
    list
}

fn is_env_line(l: &str) -> bool {
    let name_end = l
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(l.len());
    name_end > 0
        && !l.starts_with(|c: char| c.is_ascii_digit())
        && l[name_end..].trim_start().starts_with('=')
}

/// Splits `n` leading whitespace-separated fields off `s`; the rest keeps
/// its spacing.
fn take_fields(s: &str, n: usize) -> Option<(Vec<&str>, &str)> {
    let mut rest = s.trim_start();
    let mut out = Vec::new();
    for _ in 0..n {
        let end = rest.find(char::is_whitespace)?;
        out.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Some((out, rest))
}

/// A name for a job nobody named: the program it runs (skipping `cd` and
/// `test` prefixes), "run-parts cron.hourly" for run-parts.
fn base_name(command: &str) -> String {
    let words = |seg: &str| -> Vec<String> {
        seg.split_whitespace()
            .map(|w| {
                w.trim_matches(|c| c == '(' || c == ')' || c == '{' || c == '}')
                    .to_string()
            })
            .filter(|w| !w.is_empty())
            .collect()
    };
    let mut pick: Option<Vec<String>> = None;
    for seg in command.split(['&', '|', ';']) {
        let w = words(seg);
        let Some(first) = w.first() else { continue };
        if matches!(
            first.as_str(),
            "cd" | "test" | "[" | "export" | "exec" | "nice" | "ionice"
        ) {
            continue;
        }
        // VAR=value prefixes.
        let Some(at) = w.iter().position(|x| !x.contains('=')) else {
            continue;
        };
        pick = Some(w[at..].to_vec());
        break;
    }
    let w = pick.unwrap_or_else(|| words(command));
    let name = |x: &str| x.rsplit('/').next().unwrap_or(x).to_string();
    match w.as_slice() {
        [] => command.chars().take(40).collect(),
        [first, rest @ ..] if name(first) == "run-parts" => {
            match rest.iter().rev().find(|a| !a.starts_with('-')) {
                Some(dir) => format!("run-parts {}", name(dir)),
                None => name(first),
            }
        }
        [first, ..] => name(first),
    }
}

/// One job line of a crontab (`system`: with the user field of
/// `/etc/crontab` and `/etc/cron.d`). `None` for comments, blanks and
/// environment lines. Returns the schedule, the user (system files), the
/// command with the marker taken off, the marker's id and name.
struct Line {
    schedule: Schedule,
    user: Option<String>,
    command: String,
    /// The command as written (`\%` not yet shown as `%`).
    escaped: String,
    id: Option<String>,
    name: Option<String>,
    paused: bool,
    alert: bool,
}

fn parse_line(raw: &str, system: bool) -> Option<Line> {
    let mut text = raw.trim_start();
    let mut paused = false;
    if let Some(rest) = text.strip_prefix(PAUSED) {
        text = rest.trim_start();
        paused = true;
    } else if text.starts_with('#') || text.is_empty() {
        return None;
    }
    if is_env_line(text) {
        return None;
    }
    let (schedule, rest) = if text.starts_with('@') {
        let (f, rest) = take_fields(text, 1)?;
        (Schedule::parse(f[0]).ok()?, rest)
    } else {
        let (f, rest) = take_fields(text, 5)?;
        (Schedule::parse(&f.join(" ")).ok()?, rest)
    };
    let (user, rest) = if system {
        let (u, rest) = take_fields(rest, 1)?;
        (Some(u[0].to_string()), rest)
    } else {
        (None, rest)
    };
    let mut alert = true;
    let (command, id, name) = match rest.rfind(&format!(" {MARKER}")) {
        Some(at) => {
            let tail = &rest[at + 1 + MARKER.len()..];
            let (id, name) = tail.split_once(' ').unwrap_or((tail, ""));
            let (id, muted) = match id.strip_suffix('!') {
                Some(i) => (i, true),
                None => (id, false),
            };
            alert = !muted;
            if valid_id(id) {
                let text = rest[..at].trim_end();
                let tail_id = format!("{id}{}", if muted { "!" } else { "" });
                (
                    unwrapped(text, &tail_id).unwrap_or(text).to_string(),
                    Some(id.to_string()),
                    Some(unescape_percent(name.trim())).filter(|n| !n.is_empty()),
                )
            } else {
                (rest.trim_end().to_string(), None, None)
            }
        }
        None => (rest.trim_end().to_string(), None, None),
    };
    if command.is_empty() {
        return None;
    }
    Some(Line {
        schedule,
        user,
        escaped: command.clone(),
        command: unescape_percent(&command),
        id,
        name,
        paused,
        alert,
    })
}

fn crontab_jobs(text: &str, source: &Source, system: bool, out: &mut Vec<Job>) {
    let mut seen: Vec<(&str, u32)> = Vec::new();
    let mut ordinal = 0;
    for raw in text.lines() {
        let raw = raw.trim_end_matches('\r');
        let n = match seen.iter_mut().find(|(l, _)| *l == raw) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                seen.push((raw, 1));
                1
            }
        };
        let Some(l) = parse_line(raw, system) else {
            continue;
        };
        let key = match source {
            Source::Crontab { user } => format!("crontab:{user}:{ordinal}"),
            Source::CronD { file } => format!("cron.d:{file}:{ordinal}"),
            Source::Timer { unit } => format!("timer:{unit}"),
        };
        ordinal += 1;
        out.push(Job {
            id: l.id.map_or(key, |i| format!("opnterm:{i}")),
            name: l.name.unwrap_or_else(|| match source {
                Source::CronD { file } if file != "/etc/crontab" => {
                    file.rsplit('/').next().unwrap_or(file).to_string()
                }
                _ => base_name(&l.command),
            }),
            command: l.command,
            schedule: l.schedule,
            run_as: l.user.unwrap_or_else(|| match source {
                Source::Crontab { user } => user.clone(),
                _ => "root".into(),
            }),
            source: source.clone(),
            paused: l.paused,
            alert: l.alert,
            last: None,
            next: None,
            raw: Some(raw.to_string()),
            occurrence: n,
        });
    }
}

fn month_of(name: &str) -> Option<u32> {
    MONTH_SHORT
        .iter()
        .position(|m| m.eq_ignore_ascii_case(name))
        .map(|i| i as u32 + 1)
}

/// "2026-12-16 12:00:00" at the start of `s` (after an optional weekday),
/// as wall-clock seconds.
fn iso_wall(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    let num = |from: usize, len: usize| -> Option<u32> {
        std::str::from_utf8(b.get(from..from + len)?)
            .ok()?
            .parse()
            .ok()
    };
    if b.len() < 16 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b' ') {
        return None;
    }
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi) = (num(11, 2)?, num(14, 2)?);
    let s = if b.get(16) == Some(&b':') {
        num(17, 2)?
    } else {
        0
    };
    Some(wall(i64::from(y), mo, d, h, mi, s))
}

/// systemd's "Wed 2026-12-16 12:00:00 UTC".
fn systemd_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let s = match s.split_once(' ') {
        Some((day, rest)) if !day.starts_with(|c: char| c.is_ascii_digit()) => rest,
        _ => s,
    };
    iso_wall(s)
}

/// A classic syslog stamp "Dec 16 02:00:01", with `year` (the host's now).
fn syslog_wall(s: &str, year: i64, now: i64) -> Option<(i64, usize)> {
    let mut it = s.split_whitespace();
    let (mon, day, time) = (it.next()?, it.next()?, it.next()?);
    let m = month_of(mon)?;
    let d: u32 = day.parse().ok()?;
    let mut t = time.split(':');
    let (h, mi, sec): (u32, u32, u32) = (
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
    );
    let mut at = wall(year, m, d, h, mi, sec);
    if at > now + 86_400 {
        at = wall(year - 1, m, d, h, mi, sec);
    }
    // Where the host name starts.
    let consumed = s.find(time)? + time.len();
    Some((at, consumed))
}

/// One cron log line: when, who, the command, and how it ended if the
/// line says.
struct LogEntry {
    at: i64,
    pid: Option<u32>,
    user: String,
    command: Option<String>,
    exit: Option<i32>,
    /// A failure OpnTerm's own wrapper recorded: the marker id (with its
    /// `!` when the job's alert is off).
    job: Option<String>,
}

/// The message of an `opnterm-job` line: "<id> exit <n>" (n not 0).
fn tail_message(msg: &str) -> Option<(&str, i32)> {
    let (id, rest) = msg.trim().split_once(" exit ")?;
    let code: i32 = rest.trim().parse().ok().filter(|c| *c != 0)?;
    valid_id(id.strip_suffix('!').unwrap_or(id)).then_some((id, code))
}

fn parse_log_line(line: &str, year: i64, now: i64) -> Option<LogEntry> {
    let (at, rest) = if line.starts_with(|c: char| c.is_ascii_digit()) {
        let at = iso_wall(line)?;
        (at, line.split_once(' ')?.1)
    } else {
        let (at, used) = syslog_wall(line, year, now)?;
        (at, &line[used..])
    };
    // "host CRON[123]: (root) CMD (cmd)" | "host crond[9]: USER root pid 5 cmd c".
    let rest = rest.trim_start();
    let (_host, rest) = rest.split_once(' ')?;
    let (tag, msg) = rest.split_once(": ").or_else(|| rest.split_once(':'))?;
    // BusyBox puts "user.notice" before the tag.
    let word = tag.split_whitespace().next_back().unwrap_or(tag);
    if word == LOG_TAG || word.starts_with(&format!("{LOG_TAG}[")) {
        let (id, code) = tail_message(msg)?;
        return Some(LogEntry {
            at,
            pid: None,
            user: String::new(),
            command: None,
            exit: Some(code),
            job: Some(id.to_string()),
        });
    }
    let lower = tag.to_ascii_lowercase();
    if !(lower.contains("cron") || lower.contains("crond")) {
        return None;
    }
    let pid = tag
        .split_once('[')
        .and_then(|(_, p)| p.trim_end_matches(']').parse().ok());
    let msg = msg.trim();
    if let Some(rest) = msg.strip_prefix("USER ") {
        // BusyBox: "USER root pid 123 cmd /usr/local/bin/backup.sh".
        let (user, rest) = rest.split_once(' ')?;
        let (_, rest) = rest.split_once(" cmd ")?;
        return Some(LogEntry {
            at,
            pid,
            user: user.to_string(),
            command: Some(rest.trim().to_string()),
            exit: None,
            job: None,
        });
    }
    if let Some(rest) = msg.strip_prefix('(') {
        let (user, rest) = rest.split_once(") ")?;
        if let Some(cmd) = rest.strip_prefix("CMD (").and_then(|c| c.strip_suffix(')')) {
            return Some(LogEntry {
                at,
                pid,
                user: user.to_string(),
                command: Some(cmd.to_string()),
                exit: None,
                job: None,
            });
        }
        if rest.starts_with("CMDEND") || rest.starts_with("CMDOUT") {
            return None;
        }
    }
    // A failure line: "... exit status 1", "exited with status 2".
    let lm = msg.to_ascii_lowercase();
    for key in ["exit status ", "exited with status ", "status "] {
        if let Some(i) = lm.find(key) {
            let code: Option<i32> = lm[i + key.len()..]
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse().ok());
            if let Some(code) = code
                && (key != "status " || lm.contains("exit"))
            {
                return Some(LogEntry {
                    at,
                    pid,
                    user: String::new(),
                    command: None,
                    exit: Some(code),
                    job: None,
                });
            }
        }
    }
    None
}

/// The part of a cron command cron itself runs (up to the first `%`), as
/// logged.
fn logged_command(command: &str) -> String {
    let cut = command.find('%').unwrap_or(command.len());
    command[..cut].trim().to_string()
}

fn last_run_of(entries: &[LogEntry], j: &Job) -> Option<LastRun> {
    let want = logged_command(&j.command);
    // What cron logs of a line OpnTerm wrapped: the wrapper too, unless a
    // `%` cuts the command first.
    let id = j.id.strip_prefix("opnterm:");
    let wanted_wrapped = id.filter(|_| !j.command.contains('%')).map(|id| {
        let id = format!("{id}{}", if j.alert { "" } else { "!" });
        wrapped(&j.command, &id)
    });
    let same = |c: &str| {
        let c = c.trim();
        // The marker stays in what cron logs.
        [Some(&want), wanted_wrapped.as_ref()]
            .into_iter()
            .flatten()
            .any(|w| {
                c == w
                    || c.starts_with(&format!("{w} {MARKER}"))
                    || c.starts_with(&format!("{w} #"))
            })
    };
    let run = entries
        .iter()
        .rposition(|e| {
            e.command.as_ref().is_some_and(|c| same(c)) && (e.user == j.run_as || e.user.is_empty())
        })
        .map(|idx| {
            let e = &entries[idx];
            // A later line of the same process that says how it ended.
            let exit = e.pid.and_then(|p| {
                entries[idx + 1..]
                    .iter()
                    .find(|x| x.pid == Some(p) && x.command.is_none() && x.job.is_none())
                    .and_then(|x| x.exit)
            });
            LastRun {
                at: e.at,
                ok: exit.map(|c| c == 0),
                exit,
                took: None,
            }
        });
    // A failure the line's own wrapper recorded, from the run itself or
    // after it (an earlier one belongs to an earlier run).
    let failed = id.and_then(|id| {
        entries.iter().rev().find(|e| {
            e.job
                .as_deref()
                .is_some_and(|x| x.trim_end_matches('!') == id)
                && run.as_ref().is_none_or(|r| e.at >= r.at)
        })
    });
    match (run, failed) {
        (Some(r), Some(f)) if r.ok != Some(false) => Some(LastRun {
            ok: Some(false),
            exit: f.exit,
            ..r
        }),
        (None, Some(f)) => Some(LastRun {
            at: f.at,
            ok: Some(false),
            exit: f.exit,
            took: None,
        }),
        (run, _) => run,
    }
}

fn kv<'a>(lines: &[&'a str], key: &str) -> Option<&'a str> {
    lines.iter().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k == key).then_some(v.trim())
    })
}

/// A systemd `OnCalendar` expression in plain words (the expression itself
/// when it is not a simple one).
pub fn calendar_words(expr: &str) -> String {
    let e = expr.trim();
    match e.to_ascii_lowercase().as_str() {
        "minutely" => return "every minute".into(),
        "hourly" => return "every hour".into(),
        "daily" => return "every day at 0:00".into(),
        "weekly" => return "Mondays at 0:00".into(),
        "monthly" => return "on the 1st of every month at 0:00".into(),
        "yearly" | "annually" => return "every year on 1 January at 0:00".into(),
        _ => {}
    }
    let mut parts: Vec<&str> = e.split_whitespace().collect();
    let Some(time) = parts.pop() else {
        return e.to_string();
    };
    let date = parts.pop();
    let dow = parts.pop();
    if !parts.is_empty() || date.is_some_and(|d| d != "*-*-*") {
        return e.to_string();
    }
    let Some((h, rest)) = time.split_once(':') else {
        return e.to_string();
    };
    let m = rest.split(':').next().unwrap_or("0");
    if h == "*" {
        if let Some(step) = m
            .split_once('/')
            .filter(|(a, _)| a.trim_start_matches('0').is_empty())
            .and_then(|(_, s)| s.parse::<u32>().ok())
        {
            return format!("every {step} minutes");
        }
        return e.to_string();
    }
    let hours: Vec<&str> = h.split(',').collect();
    let Ok(min) = m.parse::<u32>() else {
        return e.to_string();
    };
    let hs: Option<Vec<u32>> = hours.iter().map(|x| x.parse().ok()).collect();
    let Some(hs) = hs else { return e.to_string() };
    let when = match hs.as_slice() {
        [h] => format!("{h}:{min:02}"),
        [_, _] if dow.is_none() => return "twice a day".into(),
        _ => return e.to_string(),
    };
    match dow {
        None => format!("every day at {when}"),
        Some(d) => match DAYS
            .iter()
            .position(|n| d.to_ascii_lowercase().starts_with(n))
        {
            Some(i) if !d.contains(',') && !d.contains("..") => {
                format!("{} at {when}", DAY_NAMES[i])
            }
            _ if d.eq_ignore_ascii_case("mon..fri") => format!("weekdays at {when}"),
            _ => e.to_string(),
        },
    }
}

fn monotonic_words(v: &str) -> String {
    // "{ OnUnitActiveUSec=1h ; next_elapse=... }" (several joined by ";").
    let mut it = v
        .trim_matches(|c| c == '{' || c == '}' || c == ' ')
        .split(';')
        .next()
        .unwrap_or("")
        .split('=');
    let (Some(kind), Some(val)) = (it.next(), it.next()) else {
        return v.to_string();
    };
    let val = val.trim();
    let every = |s: &str| match s {
        "1min" => "every minute".to_string(),
        "1h" => "every hour".to_string(),
        "1d" => "every day".to_string(),
        "1w" => "every week".to_string(),
        s => {
            if let Some(n) = s.strip_suffix("min") {
                format!("every {n} minutes")
            } else if let Some(n) = s.strip_suffix('h') {
                format!("every {n} hours")
            } else if let Some(n) = s.strip_suffix('d') {
                format!("every {n} days")
            } else {
                format!("every {s}")
            }
        }
    };
    if kind.trim().starts_with("OnBoot") || kind.trim().starts_with("OnStartup") {
        format!("{val} after startup")
    } else {
        every(val)
    }
}

fn timer_job(sec: &Section, service: Option<&Section>, table: &[&str], out: &mut Vec<Job>) {
    let unit = sec.arg.to_string();
    let l = &sec.lines;
    let name = kv(l, "Description")
        .filter(|d| !d.is_empty() && *d != unit)
        .map(str::to_string)
        .unwrap_or_else(|| unit.trim_end_matches(".timer").to_string());
    let calendar = kv(l, "TimersCalendar")
        .and_then(|v| v.split("OnCalendar=").nth(1))
        .map(|v| v.split(';').next().unwrap_or("").trim().to_string())
        .filter(|v| !v.is_empty());
    let monotonic = kv(l, "TimersMonotonic").filter(|v| v.contains('='));
    let (words, expr) = match (&calendar, monotonic) {
        (Some(c), _) => (calendar_words(c), c.clone()),
        (None, Some(m)) => (monotonic_words(m), m.to_string()),
        _ => ("on a timer".into(), String::new()),
    };
    let paused = kv(l, "ActiveState").is_some_and(|a| a != "active");
    let next = table
        .iter()
        .find(|t| t.split_whitespace().any(|w| w == unit))
        .and_then(|t| {
            let t = t.trim_start();
            if t.starts_with("n/a") {
                None
            } else {
                systemd_time(t)
            }
        });
    let last = service.and_then(|s| {
        let start = kv(&s.lines, "ExecMainStartTimestamp").and_then(systemd_time)?;
        let end = kv(&s.lines, "ExecMainExitTimestamp").and_then(systemd_time);
        let result = kv(&s.lines, "Result");
        let status: Option<i32> = kv(&s.lines, "ExecMainStatus").and_then(|v| v.parse().ok());
        // Result is "success" or why it failed (exit-code, timeout...).
        let ok = result.map(|r| r == "success");
        Some(LastRun {
            at: start,
            ok,
            exit: if ok == Some(false) { status } else { None },
            took: end
                .filter(|e| *e >= start)
                .map(|e| (e - start).min(i64::from(u32::MAX)) as u32),
        })
    });
    out.push(Job {
        id: format!("timer:{unit}"),
        name,
        command: unit.clone(),
        schedule: Schedule::Timer { words, expr },
        source: Source::Timer { unit },
        run_as: "root".into(),
        paused,
        alert: true,
        last,
        next,
        raw: None,
        occurrence: 1,
    });
}

/// [`read_command`]'s output as a [`JobList`]. Never fails: what is
/// missing or unreadable is left out and noted.
pub fn parse_list(out: &str) -> JobList {
    let secs = sections(out);
    let mut list = JobList::default();
    let mut zone_secs = 0i64;
    let mut jobs: Vec<Job> = Vec::new();
    let mut entries: Vec<LogEntry> = Vec::new();
    let mut seen_users: Vec<&str> = Vec::new();
    let (mut asked_root, mut got_root) = (false, false);
    // The host's clock first: the log parser needs the year.
    for s in &secs {
        if s.name == M_NOW {
            let mut it = s.lines.iter().flat_map(|l| l.split_whitespace());
            if let Some(epoch) = it.next().and_then(|e| e.parse::<i64>().ok()) {
                if let Some(z) = it.next()
                    && z.len() == 5
                    && let (Ok(h), Ok(m)) = (z[1..3].parse::<i64>(), z[3..5].parse::<i64>())
                {
                    let sign = if z.starts_with('-') { -1 } else { 1 };
                    zone_secs = sign * (h * 3600 + m * 60);
                }
                list.now = epoch + zone_secs;
            }
        }
    }
    let year = civil_from_days(list.now.div_euclid(86_400)).0;
    let table: Vec<&str> = secs
        .iter()
        .find(|s| s.name == M_TIMERS)
        .map(|s| s.lines.clone())
        .unwrap_or_default();
    let mut i = 0;
    while i < secs.len() {
        let s = &secs[i];
        match s.name {
            M_CRONTAB if !s.arg.is_empty() => {
                // The crontab, then its exit status (non-zero: none).
                let rc = secs
                    .get(i + 1)
                    .filter(|n| n.name == M_RC)
                    .and_then(|n| n.arg.parse::<i32>().ok());
                let body = s.lines.join("\n");
                let sudo_failed = crate::services::needs_password(&body);
                // Some hosts list one spool twice (Alpine links them).
                let again = jobs
                    .iter()
                    .any(|j| matches!(&j.source, Source::Crontab { user } if *user == s.arg))
                    || seen_users.contains(&s.arg);
                if sudo_failed {
                    list.needs_sudo = true;
                } else if (rc == Some(0) || rc.is_none()) && !again {
                    seen_users.push(s.arg);
                    crontab_jobs(
                        &body,
                        &Source::Crontab {
                            user: s.arg.to_string(),
                        },
                        false,
                        &mut jobs,
                    );
                }
            }
            M_DENIED => list.needs_sudo = true,
            M_ASKED => asked_root = true,
            M_ROOTED => got_root = true,
            M_CROND => crontab_jobs(
                &s.lines.join("\n"),
                &Source::CronD {
                    file: s.arg.to_string(),
                },
                true,
                &mut jobs,
            ),
            M_TIMER if !s.arg.is_empty() => {
                list.has_timers = true;
                let svc = secs.get(i + 1).filter(|n| n.name == M_SERVICE);
                timer_job(s, svc, &table, &mut jobs);
            }
            M_LOG => {
                list.last_known = s.arg == "journal" || s.arg == "syslog";
                if list.last_known {
                    entries = s
                        .lines
                        .iter()
                        .filter_map(|l| parse_log_line(l, year, list.now))
                        .collect();
                }
            }
            _ => {}
        }
        i += 1;
    }
    // Asked for root and its part never ran: sudo said no (the saved
    // password is missing, wrong or stale). The user's own jobs stay.
    if asked_root && !got_root {
        list.needs_sudo = true;
    }
    for j in &mut jobs {
        if matches!(j.source, Source::Timer { .. }) {
            continue;
        }
        if !j.paused {
            j.next = j.schedule.next_after(list.now);
            j.last = last_run_of(&entries, j);
        }
    }
    list.jobs = jobs;
    list
}

/// [`parse_list`]'s jobs.
pub fn parse_jobs(out: &str, _now: i64) -> Vec<Job> {
    parse_list(out).jobs
}

// ===== writing =====

/// The `awk` that changes one line of a file: `old` (the line, its
/// `n`th identical one) is replaced by `new` (`replace`), dropped
/// (`delete`), or `new` is appended (`append`). Fails (status 3) when the
/// line is not there any more. Everything else is printed as it was. The
/// text comes in the environment, never in the program.
const EDIT_AWK: &str = r#"BEGIN{o=ENVIRON["OPN_OLD"];w=ENVIRON["OPN_NEW"];n=ENVIRON["OPN_N"]+0;m=ENVIRON["OPN_MODE"]}
{if(!d&&m!="append"&&$0==o&&++s==n){d=1;if(m=="replace")print w;next}print}
END{if(m=="append"){print w;d=1}if(!d)exit 3}"#;

/// How the edit applies to the line.
enum Edit<'a> {
    Append(&'a str),
    Replace { old: &'a str, n: u32, new: &'a str },
    Delete { old: &'a str, n: u32 },
}

impl Edit<'_> {
    /// The environment assignments for `awk` (each value single-quoted).
    fn env(&self) -> String {
        let (mode, old, n, new) = match self {
            Edit::Append(new) => ("append", "", 1, *new),
            Edit::Replace { old, n, new } => ("replace", *old, *n, *new),
            Edit::Delete { old, n } => ("delete", *old, *n, ""),
        };
        format!(
            "OPN_MODE={} OPN_OLD={} OPN_N={} OPN_NEW={}",
            shell_quote(mode),
            shell_quote(old),
            n,
            shell_quote(new)
        )
    }
}

/// Text in the crontab's own line: no newline, so a value cannot add a
/// second line.
fn one_line(s: &str) -> Result<&str, JobError> {
    if s.contains(['\n', '\r', '\0']) {
        Err(JobError::Control("line"))
    } else {
        Ok(s)
    }
}

fn valid_user(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 64
        && !u.starts_with('-')
        && u.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '$'))
}

/// A crontab edit as one command: reads the crontab (only "no crontab for
/// you" counts as an empty one; any other failure stops with its message,
/// installing nothing), changes a line with `awk`, installs it with
/// `crontab -`. `user` is whose crontab: `None`
/// the signed-in user's own; another user's goes through root.
fn crontab_edit_command(
    user: Option<&str>,
    edit: &Edit,
    access: Access,
) -> Result<String, JobError> {
    if let Some(u) = user
        && !valid_user(u)
    {
        return Err(JobError::BadUser);
    }
    let script = |ct: &str| {
        format!(
            "T=$(mktemp) || exit 1; trap 'rm -f \"$T\" \"$T.new\" \"$T.err\"' EXIT; \
             {ct} -l > \"$T\" 2> \"$T.err\" || {{ \
             grep -qiE 'no crontab for|no such file' \"$T.err\" \
             || {{ cat \"$T.err\"; echo \"The crontab could not be read, so nothing was changed.\"; exit 4; }}; \
             : > \"$T\"; }}; \
             {env} awk {prog} \"$T\" > \"$T.new\" || {{ echo \"That line changed on the host: reload the list.\"; exit 3; }}; \
             {ct} - < \"$T.new\" 2>&1",
            env = edit.env(),
            prog = shell_quote(EDIT_AWK)
        )
    };
    let own = sh(&script("crontab"));
    let Some(u) = user else { return Ok(own) };
    let other = as_root(
        &sh(&script(&format!("crontab -u {}", shell_quote(u)))),
        access.password(),
    );
    Ok(format!(
        "if [ \"$(id -un)\" = {} ]; then {own}; else {other}; fi",
        shell_quote(u)
    ))
}

/// An edit of a root-owned file in place (a cron.d file): through
/// root, the file's own mode and owner kept (`cat >`, not `mv`).
fn file_edit_command(file: &str, edit: &Edit, access: Access) -> Result<String, JobError> {
    if !file.starts_with('/') || file.contains(['\n', '\r', '\0']) {
        return Err(JobError::NoLine);
    }
    let script = format!(
        "T=$(mktemp) || exit 1; trap 'rm -f \"$T\"' EXIT; \
         {env} awk {prog} {file} > \"$T\" || {{ echo \"That line changed on the host: reload the list.\"; exit 3; }}; \
         cat \"$T\" > {file} 2>&1",
        env = edit.env(),
        prog = shell_quote(EDIT_AWK),
        file = shell_quote(file)
    );
    Ok(as_root(&sh(&script), access.password()))
}

fn crontab_user(job: &Job) -> Result<&str, JobError> {
    match &job.source {
        Source::Crontab { user } => Ok(user),
        _ => Err(JobError::NotCrontab),
    }
}

/// Adds the draft's line to the end of the crontab it runs as (the
/// signed-in user's, or root's through sudo).
pub fn add_command(draft: &JobDraft, id: &str, access: Access) -> Result<String, JobError> {
    let line = job_line(draft, id)?;
    one_line(&line)?;
    let user = match draft.run_as {
        RunAs::User => None,
        RunAs::Root => Some("root"),
    };
    crontab_edit_command(user, &Edit::Append(&line), access)
}

/// Replaces `job`'s line by the draft's (a paused job stays paused, the
/// marker's id stays). Only crontab jobs.
pub fn edit_command(job: &Job, draft: &JobDraft, access: Access) -> Result<String, JobError> {
    let user = crontab_user(job)?;
    let old = job.raw.as_deref().ok_or(JobError::NoLine)?;
    let id = job.id.strip_prefix("opnterm:").map(str::to_string);
    let id = id.unwrap_or_else(new_job_id);
    let keep = parse_line(old, false)
        .filter(|l| l.command == draft.command.trim())
        .map(|l| l.escaped);
    let mut new = job_line_keeping(draft, &id, keep.as_deref())?;
    if job.paused {
        new.insert_str(0, PAUSED);
    }
    one_line(old)?;
    crontab_edit_command(
        Some(user),
        &Edit::Replace {
            old,
            n: job.occurrence.max(1),
            new: &new,
        },
        access,
    )
}

/// Comments `job`'s line out with `#opnterm-paused ` (cron.d files too;
/// a timer is stopped and disabled).
pub fn pause_command(job: &Job, access: Access) -> Result<String, JobError> {
    match &job.source {
        Source::Timer { unit } => timer_command(
            unit,
            "stop",
            &format!("disable {}", shell_quote(unit)),
            access,
        ),
        _ => change_line(job, access, |raw| format!("{PAUSED}{raw}")),
    }
}

/// Puts a paused line back exactly as it was (a timer is enabled and
/// started).
pub fn resume_command(job: &Job, access: Access) -> Result<String, JobError> {
    match &job.source {
        Source::Timer { unit } => timer_command(unit, "enable", "", access),
        _ => {
            if !job.paused {
                return Err(JobError::NoLine);
            }
            change_line(job, access, |raw| {
                raw.strip_prefix(PAUSED).unwrap_or(raw).to_string()
            })
        }
    }
}

fn change_line(job: &Job, access: Access, f: impl Fn(&str) -> String) -> Result<String, JobError> {
    let old = job.raw.as_deref().ok_or(JobError::NoLine)?;
    one_line(old)?;
    let new = f(old);
    let edit = Edit::Replace {
        old,
        n: job.occurrence.max(1),
        new: &new,
    };
    match &job.source {
        Source::Crontab { user } => crontab_edit_command(Some(user), &edit, access),
        Source::CronD { file } => file_edit_command(file, &edit, access),
        Source::Timer { .. } => Err(JobError::NoLine),
    }
}

fn valid_timer(unit: &str) -> bool {
    unit.len() <= 256
        && unit.ends_with(".timer")
        && !unit.starts_with('-')
        && unit
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '@' | '-' | '\\'))
}

fn timer_command(unit: &str, verb: &str, then: &str, access: Access) -> Result<String, JobError> {
    if !valid_timer(unit) {
        return Err(JobError::NoLine);
    }
    let u = shell_quote(unit);
    let script = match verb {
        "enable" => format!("systemctl enable --now {u} 2>&1"),
        _ => format!("systemctl stop {u} 2>&1; systemctl {then} 2>&1"),
    };
    Ok(as_root(
        &sh(&format!(
            "command -v systemctl >/dev/null 2>&1 || exit {}; {script}",
            crate::services::NO_SYSTEMD_STATUS
        )),
        access.password(),
    ))
}

/// Deletes `job`'s line from its crontab (the rest stays). Only crontab
/// jobs; the panel asks first ([`delete_confirm`]).
pub fn delete_command(job: &Job, access: Access) -> Result<String, JobError> {
    let user = crontab_user(job)?;
    let old = job.raw.as_deref().ok_or(JobError::NoLine)?;
    one_line(old)?;
    crontab_edit_command(
        Some(user),
        &Edit::Delete {
            old,
            n: job.occurrence.max(1),
        },
        access,
    )
}

/// "Delete Nightly backup?" and what happens.
pub fn delete_confirm(job: &Job) -> (String, String) {
    (
        format!("Delete {}?", job.name),
        "Its line is removed from the crontab. Nothing else in the crontab changes.".into(),
    )
}

/// Runs the job once now, in the background (its output is dropped, as
/// cron's would be mailed): the command as the job's user, or the timer's
/// service.
pub fn run_now_command(job: &Job, access: Access) -> Result<String, JobError> {
    match &job.source {
        Source::Timer { unit } => {
            if !valid_timer(unit) {
                return Err(JobError::NoLine);
            }
            let u = shell_quote(unit);
            let script = format!(
                "s=$(systemctl show -p Unit {u} 2>/dev/null | sed 's/^Unit=//'); \
                 [ -n \"$s\" ] || exit 1; systemctl start --no-block \"$s\" 2>&1"
            );
            Ok(as_root(
                &sh(&format!(
                    "command -v systemctl >/dev/null 2>&1 || exit {}; {script}",
                    crate::services::NO_SYSTEMD_STATUS
                )),
                access.password(),
            ))
        }
        _ => {
            if job.paused {
                return Err(JobError::NoLine);
            }
            let cmd = job.command.clone();
            one_line(&cmd)?;
            let user = &job.run_as;
            if !valid_user(user) {
                return Err(JobError::BadUser);
            }
            let inner = format!(
                "nohup sh -c {} </dev/null >/dev/null 2>&1 & echo started",
                shell_quote(&cmd)
            );
            let pw = access.password();
            let sudo = match pw {
                Some(p) => format!(
                    "printf '%s\\n' {} | sudo -S -p '' -u {} sh -c {}",
                    shell_quote(p),
                    shell_quote(user),
                    shell_quote(&inner)
                ),
                None => format!(
                    "sudo -n -u {} sh -c {}",
                    shell_quote(user),
                    shell_quote(&inner)
                ),
            };
            Ok(sh(&format!(
                "if [ \"$(id -un)\" = {u} ]; then {inner}; \
                 elif [ \"$(id -u)\" = 0 ]; then su -s /bin/sh {u} -c {q}; \
                 else {sudo}; fi",
                u = shell_quote(user),
                q = shell_quote(&inner),
            )))
        }
    }
}

// ===== failures, for alerts =====

/// One failed scheduled job.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FailedJob {
    pub name: String,
    pub exit: Option<i32>,
}

/// What a cron daemon's own "a job failed" line is called when it does not
/// say which job (Debian's `(CRON) error (grandchild #1234 failed with exit
/// status 1)` names no command): one failure for the host, so repeated runs
/// are one alert, not one each.
pub const UNNAMED_CRON_JOB: &str = "cron job";

/// (Cron lines OpnTerm's wrapper logged, `<id> exit <n>`, are printed as
/// `@@opnterm-tail` lines, with the signed-in user's own marker lines as
/// `@@opnterm-mark` to name them, only when there are any.)
///
/// The failed-jobs check run beside the status check (only where the
/// host's Scheduled job alerts is on): systemd timers whose service last
/// failed (two `systemctl show` calls for all of them), and cron lines of
/// the last hour that report a failure. Read-only and quick; prints nothing
/// when all is well.
pub fn failed_jobs_probe() -> String {
    sh("LC_ALL=C; export LC_ALL; \
         if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then \
         set -f; \
         T=$(systemctl list-timers --all --no-pager --no-legend 2>/dev/null | grep -o '[^ ]*\\.timer' | sort -u | head -n 100); \
         if [ -n \"$T\" ]; then \
         U=$(systemctl show --no-pager -p Id -p Unit $T 2>/dev/null); \
         echo '@@opnterm-units'; echo \"$U\"; \
         S=$(echo \"$U\" | sed -n 's/^Unit=//p' | sort -u); \
         if [ -n \"$S\" ]; then echo '@@opnterm-results'; \
         systemctl show --no-pager -p Id -p Result -p ExecMainStatus $S 2>/dev/null; fi; \
         fi; set +f; fi; \
         TP='^[A-Za-z0-9_-]+!? exit [0-9]+$'; \
         if command -v journalctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then \
         journalctl -u cron -u crond -u cronie --since '-1 hour' --no-pager -o cat -q 2>/dev/null | grep -iE 'exit status|exited with|died with signal' | tail -n 20 | sed 's/^/@@opnterm-cron /'; \
         TL=$(journalctl -t opnterm-job --since '-1 hour' --no-pager -o cat -q 2>/dev/null | grep -E \"$TP\" | tail -n 20); \
         else \
         if [ -r /var/log/syslog ]; then grep -E 'CRON|crond' /var/log/syslog 2>/dev/null | grep -iE 'exit status|exited with|died with signal' | tail -n 20 | sed 's/^/@@opnterm-cron /'; fi; \
         TL=$(grep -hE 'opnterm-job(\\[[0-9]+\\])?: ' /var/log/syslog /var/log/messages 2>/dev/null | sed 's/.*opnterm-job[^:]*: //' | grep -E \"$TP\" | tail -n 20); \
         fi; \
         if [ -n \"$TL\" ]; then echo \"$TL\" | sed 's/^/@@opnterm-tail /'; \
         crontab -l 2>/dev/null | grep -F ' # opnterm:' | sed 's/^/@@opnterm-mark /'; fi; \
         exit 0")
}

/// The number after `key` in `text` (any case), if there is one.
fn number_after(text: &str, key: &str) -> Option<i32> {
    let l = text.to_ascii_lowercase();
    let i = l.find(key)?;
    l[i + key.len()..]
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse::<i32>()
        .ok()
}

/// [`failed_jobs_probe`]'s output: one entry per failed job. Never fails.
pub fn parse_failed(out: &str) -> Vec<FailedJob> {
    let mut list: Vec<FailedJob> = Vec::new();
    // The timers (timer, service) and the services' results.
    let mut units: Vec<(String, String)> = Vec::new();
    let mut results: Vec<(String, String, Option<i32>)> = Vec::new();
    #[derive(PartialEq)]
    enum Part {
        None,
        Units,
        Results,
    }
    let mut part = Part::None;
    // Failures OpnTerm's wrapper logged (marker id, exit), and the
    // user's marker lines to name them by.
    let mut tails: Vec<(String, i32)> = Vec::new();
    let mut marks: Vec<(String, String)> = Vec::new();
    let mut lines = out.lines().map(|l| l.trim_end_matches('\r')).peekable();
    while let Some(line) = lines.next() {
        match line.trim() {
            "@@opnterm-units" => {
                part = Part::Units;
                continue;
            }
            "@@opnterm-results" => {
                part = Part::Results;
                continue;
            }
            _ => {}
        }
        if line.starts_with("@@") {
            part = Part::None;
        }
        if part == Part::Units {
            if let Some(id) = line.strip_prefix("Id=") {
                units.push((id.trim().to_string(), String::new()));
            } else if let Some(u) = line.strip_prefix("Unit=")
                && let Some(last) = units.last_mut()
            {
                last.1 = u.trim().to_string();
            }
            continue;
        }
        if part == Part::Results {
            if let Some(id) = line.strip_prefix("Id=") {
                results.push((id.trim().to_string(), String::new(), None));
            } else if let Some(last) = results.last_mut() {
                if let Some(r) = line.strip_prefix("Result=") {
                    last.1 = r.trim().to_string();
                } else if let Some(v) = line.strip_prefix("ExecMainStatus=") {
                    last.2 = v.trim().parse::<i32>().ok().filter(|c| *c != 0);
                }
            }
            continue;
        }
        if let Some(msg) = line.strip_prefix("@@opnterm-tail ") {
            if let Some((id, code)) = tail_message(msg) {
                tails.push((id.to_string(), code));
            }
        } else if let Some(text) = line.strip_prefix("@@opnterm-mark ") {
            if let Some(at) = text.rfind(&format!(" {MARKER}")) {
                let rest = &text[at + 1 + MARKER.len()..];
                let (id, name) = rest.split_once(' ').unwrap_or((rest, ""));
                marks.push((
                    id.trim_end_matches('!').to_string(),
                    unescape_percent(name.trim()),
                ));
            }
        } else if let Some(unit) = line.strip_prefix("@@opnterm-failed ") {
            let mut exit = None;
            while let Some(next) = lines.peek() {
                if next.starts_with("@@") {
                    break;
                }
                if let Some(v) = next.strip_prefix("ExecMainStatus=") {
                    exit = v.trim().parse::<i32>().ok().filter(|c| *c != 0);
                }
                lines.next();
            }
            let name = unit.trim().trim_end_matches(".timer").to_string();
            if !name.is_empty() && !list.iter().any(|f| f.name == name) {
                list.push(FailedJob { name, exit });
            }
        } else if let Some(msg) = line.strip_prefix("@@opnterm-cron ") {
            // A line of a job whose marker says no alert (`# opnterm:<id>!`).
            if msg.split(MARKER).skip(1).any(|t| {
                t.split_whitespace()
                    .next()
                    .is_some_and(|id| id.ends_with('!') && valid_id(&id[..id.len() - 1]))
            }) {
                continue;
            }
            // Debian's cron says a job failed but not which one.
            if msg.to_ascii_lowercase().contains("grandchild #") {
                let exit = number_after(msg, "failed with exit status ");
                if exit == Some(0) {
                    continue;
                }
                if !list.iter().any(|f| f.name == UNNAMED_CRON_JOB) {
                    list.push(FailedJob {
                        name: UNNAMED_CRON_JOB.into(),
                        exit,
                    });
                }
                continue;
            }
            let exit = ["exit status ", "exited with status "]
                .iter()
                .find_map(|k| number_after(msg, k));
            if exit == Some(0) {
                continue;
            }
            // "host CRON[4411]: (user) /path/cmd exited with status 23".
            let text = msg.split_once("]: ").map_or(msg, |(_, t)| t);
            let text = match text.strip_prefix('(').and_then(|t| t.split_once(") ")) {
                Some((_, t)) => t,
                None => text,
            };
            let lower = text.to_ascii_lowercase();
            let cut = [" exited with", " exit status", " exited"]
                .iter()
                .filter_map(|k| lower.find(k))
                .min()
                .unwrap_or(text.len());
            let name: String = text[..cut].trim().chars().take(80).collect();
            if name.is_empty() {
                continue;
            }
            if !list.iter().any(|f| f.name == name) {
                list.push(FailedJob { name, exit });
            }
        }
    }
    // The wrapper's records: a job whose alert is off ends in `!`. The
    // daemon's own unnamed line for the same failure is the same failure.
    for (id, code) in tails.iter().rev() {
        if id.ends_with('!') {
            continue;
        }
        let name = marks
            .iter()
            .find(|(m, _)| m == id)
            .map(|(_, n)| n.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("{UNNAMED_CRON_JOB} {id}"));
        let name: String = name.chars().take(80).collect();
        list.retain(|f| !(f.name == UNNAMED_CRON_JOB && f.exit == Some(*code)));
        if !list.iter().any(|f| f.name == name) {
            list.insert(
                0,
                FailedJob {
                    name,
                    exit: Some(*code),
                },
            );
        }
    }
    // The timers whose service did not succeed, before the cron lines.
    let mut timers: Vec<FailedJob> = Vec::new();
    for (timer, service) in &units {
        let Some((_, result, exit)) = results.iter().find(|(id, ..)| id == service) else {
            continue;
        };
        if result.is_empty() || result == "success" {
            continue;
        }
        let name = timer.trim_end_matches(".timer").to_string();
        if !name.is_empty()
            && !timers.iter().any(|f| f.name == name)
            && !list.iter().any(|f| f.name == name)
        {
            timers.push(FailedJob { name, exit: *exit });
        }
    }
    timers.extend(list);
    timers
}
