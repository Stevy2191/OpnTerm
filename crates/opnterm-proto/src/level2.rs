// SPDX-License-Identifier: GPL-3.0-or-later
//! Level 2 of server sessions ("credential kept on the server"): the
//! sealed credentials the server keeps, the tunnels it runs with them, and
//! the snippets it runs on a schedule. (What it monitors is in
//! `opnterm_metrics::api`.)
//!
//! A kept credential is the [`SealedBundle`] the app sent, stored as it
//! is: only the server's sessions key opens it, so the database and its
//! backups hold nothing readable. Turning level 2 off, or taking server
//! sessions away from an account, deletes all of it.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::server_sessions::{Protocol, SealedBundle};

/// The Monitoring settings of a host beyond Collect metrics and the ignore
/// list, as resolved on the device. Every field is optional and left out
/// when `None`, so an older app (which sends none of them) changes nothing
/// the server has kept, and an older server ignores them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonitorExtras {
    /// Container alerts. Left out: what the server has stays (on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub containers: Option<bool>,
    /// Scheduled job alerts: the server also checks the host for failed
    /// cron jobs and timers. Left out: what the server has stays (off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_alerts: Option<bool>,
    /// The mount the Dashboard's DISK ring shows; an empty string is "the
    /// fullest". Alerts do not use it: it travels so every device shows
    /// the same ring for the server's samples.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_mount: Option<String>,
    /// Extra paths whose usage the probe reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_paths: Option<Vec<String>>,
    /// Seconds between the server's status checks of the host (30 to
    /// 3600); `0` is off: it only checks that the host answers, and never
    /// signs in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_check_secs: Option<u32>,
}

/// `PUT /v1/server-sessions/stored/{host}`: keep (or replace) the host's
/// credential, sealed at level 2.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreRequest {
    pub bundle: SealedBundle,
    /// Collect the host's status and metrics on the server.
    #[serde(default)]
    pub metrics: bool,
    /// Mounts and filesystem types the host's disk alerts skip (the
    /// resolved "ignore mounts" setting). `None` from an older app: what
    /// the server has kept stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_mounts: Option<Vec<String>>,
    #[serde(flatten)]
    pub monitor: MonitorExtras,
}

/// `PUT /v1/server-sessions/stored/{host}/scope`: changes only what the
/// server alerts on for a host whose credential it already keeps, so a
/// device without the credential at hand (or any device, without re-sealing
/// it) can say "metrics off" or a new ignore list. A field left out stays.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScopeRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_mounts: Option<Vec<String>>,
    #[serde(flatten)]
    pub monitor: MonitorExtras,
}

/// One kept credential, without anything secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub host: Uuid,
    pub protocol: Protocol,
    /// Where it connects (behind jump hosts: the host itself).
    pub address: String,
    pub port: u16,
    pub metrics: bool,
    /// Unix seconds.
    pub created: i64,
    pub updated: i64,
}

/// `GET /v1/server-sessions/stored`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredList {
    pub credentials: Vec<Stored>,
}

// ----- Tunnels -----

/// One forward of a tunnel the server runs: connections to its port reach
/// `to_host:to_port` as the host sees it (like `ssh -L`). The server picks
/// the port.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TunnelForward {
    pub to_host: String,
    pub to_port: u16,
}

impl TunnelForward {
    /// `host:port` (`[v6]:port` for an IPv6 address), as typed.
    pub fn parse(text: &str) -> Result<TunnelForward, String> {
        let t = text.trim();
        let bad = || format!("\u{201c}{t}\u{201d}: type host:port, e.g. db.lan:5432");
        let (host, port) = match t.strip_prefix('[') {
            Some(rest) => {
                let (h, p) = rest.split_once("]:").ok_or_else(bad)?;
                (h, p)
            }
            None => t.rsplit_once(':').ok_or_else(bad)?,
        };
        let port: u16 = port.trim().parse().map_err(|_| bad())?;
        let host = host.trim();
        let ok = !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._:%".contains(&b));
        if !ok || port == 0 {
            return Err(bad());
        }
        Ok(TunnelForward {
            to_host: host.to_string(),
            to_port: port,
        })
    }

    /// As [`TunnelForward::parse`] reads it.
    pub fn text(&self) -> String {
        if self.to_host.contains(':') {
            format!("[{}]:{}", self.to_host, self.to_port)
        } else {
            format!("{}:{}", self.to_host, self.to_port)
        }
    }
}

/// `PUT /v1/server-sessions/tunnels/{host}`: the host's forwards (an
/// empty list stops and removes them).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelRequest {
    pub forwards: Vec<TunnelForward>,
    /// An approved request (#110), when an approval rule holds the host's
    /// tunnels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<uuid::Uuid>,
}

/// Forwards a host may have on the server.
/// The most Ignore mounts entries a host keeps, and the longest one (bytes).
pub const MAX_IGNORE_ENTRIES: usize = 64;
pub const MAX_IGNORE_LEN: usize = 4096;

pub const MAX_TUNNEL_FORWARDS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelState {
    Starting,
    Listening,
    /// Not running; `error` says why. Tried again after a while.
    Failed,
}

/// A forward the server runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    pub id: Uuid,
    pub host: Uuid,
    pub to_host: String,
    pub to_port: u16,
    /// The server's port. Unless published, only containers on the
    /// server's Docker network reach it.
    pub port: u16,
    /// An admin published it: it is reachable on the server's host too.
    pub published: bool,
    pub state: TunnelState,
    pub connections: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The account's email (in the admin's list only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// `GET /v1/server-sessions/tunnels` (the account's) and
/// `GET /v1/admin/tunnels` (everyone's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelList {
    pub tunnels: Vec<Tunnel>,
    /// The ports an admin can publish tunnels on (none: publishing is off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_ports: Option<(u16, u16)>,
}

/// `PUT /v1/admin/tunnels/{id}/publish`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishRequest {
    pub published: bool,
}

// ----- Scheduled snippets -----

/// When a scheduled snippet runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "every", rename_all = "snake_case")]
pub enum Schedule {
    /// Every `minutes` (at least [`MIN_INTERVAL_MINUTES`]).
    Interval { minutes: u32 },
    /// Once a day at `hour:minute`, in the time zone `utc_offset_minutes`
    /// east of UTC (the app's, when it was set).
    Daily {
        hour: u8,
        minute: u8,
        utc_offset_minutes: i16,
    },
}

pub const MIN_INTERVAL_MINUTES: u32 = 5;
pub const MAX_INTERVAL_MINUTES: u32 = 7 * 24 * 60;
/// Schedules an account may have.
pub const MAX_SCHEDULES: usize = 20;
/// Longest snippet, in bytes.
pub const MAX_SNIPPET_BODY: usize = 16 * 1024;
pub const MAX_SNIPPET_NAME: usize = 200;
/// Output kept per run (the end of it).
pub const MAX_RUN_OUTPUT: usize = 64 * 1024;
/// Runs kept per schedule, and for how long.
pub const RUNS_KEPT: usize = 20;
pub const RUNS_KEPT_SECS: i64 = 7 * 24 * 60 * 60;
/// How long a run may take before it is stopped.
pub const RUN_TIMEOUT_SECS: u64 = 5 * 60;

impl Schedule {
    /// Why it can't be used, if it can't.
    pub fn check(&self) -> Result<(), &'static str> {
        match *self {
            Schedule::Interval { minutes } => {
                if !(MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(&minutes) {
                    return Err("runs at most every 5 minutes and at least once a week");
                }
            }
            Schedule::Daily {
                hour,
                minute,
                utc_offset_minutes,
            } => {
                if hour > 23 || minute > 59 || !(-14 * 60..=14 * 60).contains(&utc_offset_minutes) {
                    return Err("not a time of day");
                }
            }
        }
        Ok(())
    }

    /// Reads "every 30m", "every 2h", "every 1d" (also "30 min", "2 hours")
    /// or "daily 03:30" (a time of day in the zone `utc_offset_minutes`
    /// east of UTC: this device's).
    pub fn parse(text: &str, utc_offset_minutes: i16) -> Result<Schedule, String> {
        let t = text.trim().to_ascii_lowercase();
        let bad = || {
            "type \u{201c}every 30m\u{201d}, \u{201c}every 2h\u{201d} or \u{201c}daily 03:30\u{201d}"
                .to_string()
        };
        let s = if let Some(rest) = t.strip_prefix("daily") {
            let rest = rest.trim().trim_start_matches("at").trim();
            let (h, m) = rest.split_once(':').ok_or_else(bad)?;
            Schedule::Daily {
                hour: h.trim().parse().map_err(|_| bad())?,
                minute: m.trim().parse().map_err(|_| bad())?,
                utc_offset_minutes,
            }
        } else {
            let rest = t.strip_prefix("every").unwrap_or(&t).trim();
            let split = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            let (n, unit) = rest.split_at(split);
            let n: u32 = n.parse().map_err(|_| bad())?;
            let per = match unit.trim() {
                "m" | "min" | "mins" | "minute" | "minutes" => 1,
                "h" | "hr" | "hour" | "hours" => 60,
                "d" | "day" | "days" => 24 * 60,
                _ => return Err(bad()),
            };
            Schedule::Interval {
                minutes: n.saturating_mul(per),
            }
        };
        s.check().map_err(|e| e.to_string())?;
        Ok(s)
    }

    /// As [`Schedule::parse`] reads it (the time of day in its own zone).
    pub fn text(&self) -> String {
        match *self {
            Schedule::Interval { minutes } if minutes % (24 * 60) == 0 => {
                format!("every {}d", minutes / (24 * 60))
            }
            Schedule::Interval { minutes } if minutes % 60 == 0 => {
                format!("every {}h", minutes / 60)
            }
            Schedule::Interval { minutes } => format!("every {minutes}m"),
            Schedule::Daily { hour, minute, .. } => format!("daily {hour:02}:{minute:02}"),
        }
    }

    /// For people: "every 30 min", "daily at 03:30", with the zone when it
    /// is not `local_offset_minutes` ("daily at 03:30 UTC+02:00").
    pub fn describe(&self, local_offset_minutes: i16) -> String {
        match *self {
            Schedule::Interval { minutes } if minutes % (24 * 60) == 0 => match minutes / 1440 {
                1 => "every day".into(),
                n => format!("every {n} days"),
            },
            Schedule::Interval { minutes } if minutes % 60 == 0 => match minutes / 60 {
                1 => "every hour".into(),
                n => format!("every {n} h"),
            },
            Schedule::Interval { minutes } => format!("every {minutes} min"),
            Schedule::Daily {
                hour,
                minute,
                utc_offset_minutes: o,
            } => {
                let zone = if o == local_offset_minutes {
                    String::new()
                } else {
                    let sign = if o < 0 { '-' } else { '+' };
                    format!(" UTC{sign}{:02}:{:02}", o.abs() / 60, o.abs() % 60)
                };
                format!("daily at {hour:02}:{minute:02}{zone}")
            }
        }
    }

    /// The first run after `after` (Unix seconds).
    pub fn next_after(&self, after: i64) -> i64 {
        match *self {
            Schedule::Interval { minutes } => after + i64::from(minutes.max(1)) * 60,
            Schedule::Daily {
                hour,
                minute,
                utc_offset_minutes,
            } => {
                const DAY: i64 = 86_400;
                let at = i64::from(hour) * 3600 + i64::from(minute) * 60;
                let local = after + i64::from(utc_offset_minutes) * 60;
                let day_start = local.div_euclid(DAY) * DAY;
                let mut next = day_start + at;
                if next <= local {
                    next += DAY;
                }
                next - i64::from(utc_offset_minutes) * 60
            }
        }
    }
}

/// `POST /v1/server-sessions/schedules` and `PUT .../schedules/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRequest {
    /// An SSH host of a workspace the server was handed.
    pub host: Uuid,
    /// One of the account's snippets. Each run reads its commands then, and
    /// runs them as one `exec` (no terminal).
    pub snippet: Uuid,
    pub schedule: Schedule,
    pub enabled: bool,
}

/// How one run went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: Uuid,
    /// Unix seconds.
    pub at: i64,
    pub duration_ms: u64,
    /// The exit status, when it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<u32>,
    /// Why it did not run or finish (could not connect, timed out).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A run with its output (the last [`MAX_RUN_OUTPUT`] bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    #[serde(flatten)]
    pub summary: RunSummary,
    pub output: String,
    /// The start of the output was dropped.
    pub truncated: bool,
}

/// A scheduled snippet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheduled {
    pub id: Uuid,
    pub host: Uuid,
    /// None: a schedule from before the server had the workspaces, whose
    /// snippet was not found there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<Uuid>,
    /// The snippet's name and commands as they are now.
    pub name: String,
    pub body: String,
    pub schedule: Schedule,
    pub enabled: bool,
    /// Unix seconds (none while off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<RunSummary>,
    /// Why the server turned it off, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_reason: Option<String>,
}

impl Scheduled {
    /// "every 30 minutes", "off", "off \u{b7} Its host was deleted."
    pub fn when_text(&self, utc_offset_minutes: i16) -> String {
        match (&self.off_reason, self.enabled) {
            (_, true) => self.schedule.describe(utc_offset_minutes),
            (Some(why), false) => format!("off \u{b7} {why}"),
            (None, false) => "off".into(),
        }
    }
}

/// `GET /v1/server-sessions/schedules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleList {
    pub schedules: Vec<Scheduled>,
}

/// `GET /v1/server-sessions/schedules/{id}/runs`, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunList {
    pub runs: Vec<Run>,
}

/// One run of a scheduled snippet, in the list across schedules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledRun {
    pub schedule: Uuid,
    /// The schedule's name (the snippet's).
    pub name: String,
    /// The host it ran on.
    pub host: Uuid,
    #[serde(flatten)]
    pub summary: RunSummary,
}

/// `GET /v1/server-sessions/runs`: newest first, without output (the
/// schedule's own runs list has it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledRunList {
    pub runs: Vec<ScheduledRun>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules() {
        let every = Schedule::Interval { minutes: 15 };
        assert!(every.check().is_ok());
        assert_eq!(every.next_after(1000), 1000 + 900);
        assert!(Schedule::Interval { minutes: 1 }.check().is_err());

        // 02:30 at UTC+2 is 00:30 UTC.
        let daily = Schedule::Daily {
            hour: 2,
            minute: 30,
            utc_offset_minutes: 120,
        };
        assert!(daily.check().is_ok());
        let day = 86_400 * 20_000;
        assert_eq!(daily.next_after(day), day + 30 * 60);
        // Just after it: the next day.
        assert_eq!(daily.next_after(day + 30 * 60), day + 86_400 + 30 * 60);
        // West of UTC: 23:00 at UTC-5 is 04:00 UTC the next day.
        let west = Schedule::Daily {
            hour: 23,
            minute: 0,
            utc_offset_minutes: -300,
        };
        assert_eq!(west.next_after(day), day + 4 * 3600);
        assert!(
            Schedule::Daily {
                hour: 24,
                minute: 0,
                utc_offset_minutes: 0
            }
            .check()
            .is_err()
        );
        let json = serde_json::to_string(&every).unwrap();
        assert_eq!(json, r#"{"every":"interval","minutes":15}"#);
    }

    #[test]
    fn schedules_as_text() {
        let p = |t| Schedule::parse(t, 60);
        assert_eq!(p("every 30m"), Ok(Schedule::Interval { minutes: 30 }));
        assert_eq!(p("Every 2 hours"), Ok(Schedule::Interval { minutes: 120 }));
        assert_eq!(p("45 min"), Ok(Schedule::Interval { minutes: 45 }));
        assert_eq!(p("every 1d"), Ok(Schedule::Interval { minutes: 1440 }));
        assert_eq!(
            p("daily at 3:30"),
            Ok(Schedule::Daily {
                hour: 3,
                minute: 30,
                utc_offset_minutes: 60
            })
        );
        assert!(p("every 1m").is_err());
        assert!(p("every 8d").is_err());
        assert!(p("daily 25:00").is_err());
        assert!(p("sometimes").is_err());
        for t in ["every 30m", "every 2h", "every 1d", "daily 03:30"] {
            assert_eq!(p(t).unwrap().text(), t);
        }
        let d = p("daily 03:30").unwrap();
        assert_eq!(d.describe(60), "daily at 03:30");
        assert_eq!(d.describe(0), "daily at 03:30 UTC+01:00");
        assert_eq!(Schedule::Interval { minutes: 60 }.describe(0), "every hour");
    }

    #[test]
    fn forwards_as_text() {
        let f = TunnelForward::parse(" db.lan:5432 ").unwrap();
        assert_eq!((f.to_host.as_str(), f.to_port), ("db.lan", 5432));
        let v6 = TunnelForward::parse("[fd00::5]:80").unwrap();
        assert_eq!(v6.to_host, "fd00::5");
        assert_eq!(v6.text(), "[fd00::5]:80");
        assert_eq!(f.text(), "db.lan:5432");
        for bad in ["db.lan", "db.lan:0", ":80", "a b:80", "db:http"] {
            assert!(TunnelForward::parse(bad).is_err(), "{bad}");
        }
    }
}
