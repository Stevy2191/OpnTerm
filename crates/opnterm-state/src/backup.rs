// SPDX-License-Identifier: GPL-3.0-or-later
//! Server backups in Settings → Workspaces (admins): what the status says,
//! and the backup settings form. The server's schedule is in UTC; the texts
//! also show the time on this computer.

use chrono::{TimeZone, Timelike};
use opnterm_proto::{
    BackupRun, BackupSchedule, BackupSettings, BackupStatus, BackupTarget, SftpTarget,
};

use crate::StatusTone;

pub const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The hour `utc_hour` UTC is on this computer today ("14:00").
fn local_hour(utc_hour: u8, now: i64) -> String {
    let day = now - now.rem_euclid(86_400);
    let t = day + i64::from(utc_hour) * 3600;
    chrono::Local
        .timestamp_opt(t, 0)
        .single()
        .map(|d| format!("{:02}:{:02}", d.hour(), d.minute()))
        .unwrap_or_default()
}

/// "Daily at 02:00 UTC (03:00 here)".
pub fn schedule_text(s: &BackupSchedule, now: i64) -> String {
    match *s {
        BackupSchedule::Off => "Off: only when you press Back up now".into(),
        BackupSchedule::Daily { hour } => {
            format!("Daily at {hour:02}:00 UTC ({} here)", local_hour(hour, now))
        }
        BackupSchedule::Weekly { weekday, hour } => format!(
            "Weekly on {} at {hour:02}:00 UTC ({} here)",
            WEEKDAYS.get(usize::from(weekday)).unwrap_or(&"?"),
            local_hour(hour, now)
        ),
    }
}

/// "The server's backup folder" or "SFTP: backup@nas.lan:22 /volume1/opnterm".
pub fn target_text(t: &BackupTarget) -> String {
    match t {
        BackupTarget::Local => "The server\u{2019}s backup folder (OPNTERM_BACKUP_DIR)".into(),
        BackupTarget::Sftp(s) => format!(
            "SFTP: {}@{}:{} {}",
            opnterm_sync::server_text(&s.username),
            opnterm_sync::server_text(&s.host),
            s.port,
            opnterm_sync::server_text(&s.directory)
        ),
    }
}

fn when_text(unix: i64) -> String {
    chrono::Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|d| d.format("%-d %b %Y %H:%M").to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// The headline of the backups group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupSummary {
    pub text: String,
    pub detail: Option<String>,
    pub tone: StatusTone,
}

pub fn backup_summary(s: &BackupStatus) -> BackupSummary {
    if s.running {
        return BackupSummary {
            text: "Backing up\u{2026}".into(),
            detail: None,
            tone: StatusTone::Busy,
        };
    }
    if s.settings.is_none() || s.key_id.is_none() {
        return BackupSummary {
            text: "Not set up".into(),
            detail: Some(
                "Choose where backups go and create a backup key. Until then this server \
                 has no backup."
                    .into(),
            ),
            tone: StatusTone::Bad,
        };
    }
    let next = s.next_run_at.map(|t| format!("Next: {}.", when_text(t)));
    match &s.last_run {
        None => BackupSummary {
            text: "No backup yet".into(),
            detail: next,
            tone: StatusTone::Neutral,
        },
        Some(BackupRun {
            ok: true,
            finished_at,
            message,
            ..
        }) => BackupSummary {
            text: format!("Last backup {}", when_text(*finished_at)),
            detail: Some(
                [Some(opnterm_sync::server_text(message)), next]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            tone: StatusTone::Good,
        },
        Some(BackupRun {
            ok: false,
            finished_at,
            message,
            ..
        }) => BackupSummary {
            text: format!("The backup on {} failed", when_text(*finished_at)),
            detail: Some(opnterm_sync::server_text(message)),
            tone: StatusTone::Bad,
        },
    }
}

/// One line of the backup list: ("1 Dec 2026 03:00", "12.4 MB").
pub fn backup_rows(s: &BackupStatus) -> Vec<(String, String)> {
    s.backups
        .iter()
        .map(|b| (when_text(b.created_at), crate::bytes_text(b.size)))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TargetKind {
    #[default]
    Local,
    Sftp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Every {
    Off,
    #[default]
    Daily,
    Weekly,
}

/// The backup settings dialog's fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupForm {
    pub target: TargetKind,
    pub host: String,
    pub port: String,
    pub username: String,
    pub directory: String,
    /// The host key the admin confirmed, and for which host:port.
    pub host_key: Option<(String, String)>,
    pub every: Every,
    pub hour: u8,
    pub weekday: u8,
    pub keep: String,
}

impl Default for BackupForm {
    fn default() -> Self {
        BackupForm {
            target: TargetKind::Local,
            host: String::new(),
            port: "22".into(),
            username: String::new(),
            directory: String::new(),
            host_key: None,
            every: Every::Daily,
            hour: 3,
            weekday: 6,
            keep: "14".into(),
        }
    }
}

impl BackupForm {
    pub fn from_settings(s: Option<&BackupSettings>) -> BackupForm {
        let mut f = BackupForm::default();
        let Some(s) = s else { return f };
        f.keep = s.keep.to_string();
        match s.schedule {
            BackupSchedule::Off => f.every = Every::Off,
            BackupSchedule::Daily { hour } => {
                f.every = Every::Daily;
                f.hour = hour;
            }
            BackupSchedule::Weekly { weekday, hour } => {
                f.every = Every::Weekly;
                f.weekday = weekday;
                f.hour = hour;
            }
        }
        if let BackupTarget::Sftp(t) = &s.target {
            f.target = TargetKind::Sftp;
            f.host = t.host.clone();
            f.port = t.port.to_string();
            f.username = t.username.clone();
            f.directory = t.directory.clone();
            f.host_key = Some((format!("{}:{}", t.host, t.port), t.host_key.clone()));
        }
        f
    }

    /// The host and port to check, or why not.
    pub fn probe_target(&self) -> Result<(String, u16), String> {
        let host = self.host.trim();
        if host.is_empty() || host.contains(char::is_whitespace) {
            return Err("Enter the SFTP server\u{2019}s host name.".into());
        }
        let port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("The port is a number from 1 to 65535.")?;
        Ok((host.to_string(), port))
    }

    /// The confirmed host key, if it is for the host and port entered now.
    pub fn pinned_key(&self) -> Option<&str> {
        let (host, port) = self.probe_target().ok()?;
        self.host_key
            .as_ref()
            .filter(|(at, _)| *at == format!("{host}:{port}"))
            .map(|(_, k)| k.as_str())
    }

    pub fn settings(&self) -> Result<BackupSettings, String> {
        let keep = self
            .keep
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|k| (1..=365).contains(k))
            .ok_or("Keep 1 to 365 backups.")?;
        let schedule = match self.every {
            Every::Off => BackupSchedule::Off,
            Every::Daily => BackupSchedule::Daily {
                hour: self.hour % 24,
            },
            Every::Weekly => BackupSchedule::Weekly {
                weekday: self.weekday % 7,
                hour: self.hour % 24,
            },
        };
        let target = match self.target {
            TargetKind::Local => BackupTarget::Local,
            TargetKind::Sftp => {
                let (host, port) = self.probe_target()?;
                let username = self.username.trim();
                if username.is_empty() {
                    return Err("Enter the SFTP user name.".into());
                }
                let directory = self.directory.trim();
                if directory.is_empty() {
                    return Err("Enter the folder on the SFTP server.".into());
                }
                let host_key = self
                    .pinned_key()
                    .ok_or("Check the SFTP server\u{2019}s host key first.")?
                    .to_string();
                BackupTarget::Sftp(SftpTarget {
                    host,
                    port,
                    username: username.into(),
                    directory: directory.into(),
                    host_key,
                })
            }
        };
        Ok(BackupSettings {
            schedule,
            keep,
            target,
        })
    }
}

/// What to write in the backup key file the admin saves.
pub fn backup_key_file_text(host: &str, key: &str, key_id: &str) -> String {
    format!(
        "OpnTerm server backup key for {host}\n\n{key}\n\nKey id: {key_id}\n\n\
         Backups made with this key can only be restored with it:\n\
         opnterm-server restore <backup file>  (or install.sh --restore <backup file>)\n\
         Keep it somewhere safe and separate from the backups.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::BackupFile;

    fn status() -> BackupStatus {
        BackupStatus {
            settings: Some(BackupSettings {
                schedule: BackupSchedule::Daily { hour: 3 },
                keep: 14,
                target: BackupTarget::Local,
            }),
            key_id: Some("0123456789abcdef".into()),
            key_created_at: Some(1),
            sftp_public_key: "ssh-ed25519 AAAA".into(),
            local_available: true,
            running: false,
            last_run: None,
            next_run_at: Some(1_796_180_400),
            backups: vec![BackupFile {
                name: "x".into(),
                size: 12_400_000,
                created_at: 1_796_094_000,
            }],
        }
    }

    #[test]
    fn summaries() {
        let mut s = status();
        assert_eq!(backup_summary(&s).text, "No backup yet");
        s.last_run = Some(BackupRun {
            started_at: 1,
            finished_at: 2,
            ok: false,
            message: "SFTP: refused".into(),
            file: None,
            size: None,
        });
        let b = backup_summary(&s);
        assert!(b.text.contains("failed"));
        assert_eq!(b.tone, StatusTone::Bad);
        assert_eq!(b.detail.as_deref(), Some("SFTP: refused"));
        s.last_run = Some(BackupRun {
            ok: true,
            message: "Backed up 1.2 MB.".into(),
            ..s.last_run.clone().unwrap()
        });
        let b = backup_summary(&s);
        assert_eq!(b.tone, StatusTone::Good);
        assert!(b.detail.unwrap().starts_with("Backed up 1.2 MB. Next: "));
        s.running = true;
        assert_eq!(backup_summary(&s).tone, StatusTone::Busy);
        s.running = false;
        s.key_id = None;
        assert_eq!(backup_summary(&s).text, "Not set up");
        assert_eq!(backup_rows(&status())[0].1, crate::bytes_text(12_400_000));
    }

    #[test]
    fn texts() {
        let t = schedule_text(
            &BackupSchedule::Weekly {
                weekday: 6,
                hour: 2,
            },
            0,
        );
        assert!(t.starts_with("Weekly on Sunday at 02:00 UTC ("), "{t}");
        assert!(schedule_text(&BackupSchedule::Off, 0).starts_with("Off"));
        let t = target_text(&BackupTarget::Sftp(SftpTarget {
            host: "nas.lan".into(),
            port: 22,
            username: "backup".into(),
            directory: "/volume1/opnterm".into(),
            host_key: "SHA256:x".into(),
        }));
        assert_eq!(t, "SFTP: backup@nas.lan:22 /volume1/opnterm");
        let f = backup_key_file_text("nas.lan", "ABCD-EFGH", "0123");
        assert!(f.contains("ABCD-EFGH") && f.contains("restore"));
    }

    #[test]
    fn form_round_trip_and_validation() {
        let mut f = BackupForm::default();
        assert_eq!(
            f.settings().unwrap(),
            BackupSettings {
                schedule: BackupSchedule::Daily { hour: 3 },
                keep: 14,
                target: BackupTarget::Local
            }
        );
        f.keep = "0".into();
        assert!(f.settings().is_err());
        f.keep = "7".into();
        f.target = TargetKind::Sftp;
        assert!(f.settings().unwrap_err().contains("host name"));
        f.host = "nas.lan".into();
        f.username = "backup".into();
        f.directory = "/b".into();
        assert!(f.settings().unwrap_err().contains("host key"));
        f.host_key = Some(("nas.lan:22".into(), "SHA256:k".into()));
        f.every = Every::Weekly;
        let s = f.settings().unwrap();
        assert_eq!(BackupForm::from_settings(Some(&s)), f);
        // The confirmed key is for another port now: check again.
        f.port = "2222".into();
        assert!(f.pinned_key().is_none());
        assert!(f.settings().is_err());
        f.port = "0".into();
        assert!(f.probe_target().is_err());
    }
}
