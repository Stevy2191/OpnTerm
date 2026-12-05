// SPDX-License-Identifier: AGPL-3.0-or-later
//! When scheduled backups are due, and backup file names. All times UTC.

use opnterm_proto::BackupSchedule;

const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;
/// 1970-01-01 was a Thursday; with Monday = 0 that is weekday 3.
const EPOCH_WEEKDAY: i64 = 3;

pub fn valid(s: &BackupSchedule) -> bool {
    match *s {
        BackupSchedule::Off => true,
        BackupSchedule::Daily { hour } => hour < 24,
        BackupSchedule::Weekly { weekday, hour } => weekday < 7 && hour < 24,
    }
}

/// The latest scheduled time at or before `now`, if any.
pub fn last_slot(s: &BackupSchedule, now: i64) -> Option<i64> {
    match *s {
        BackupSchedule::Off => None,
        BackupSchedule::Daily { hour } => {
            let t = now.div_euclid(DAY) * DAY + i64::from(hour) * 3600;
            Some(if t <= now { t } else { t - DAY })
        }
        BackupSchedule::Weekly { weekday, hour } => {
            // Start of this week (Monday 00:00).
            let day = now.div_euclid(DAY);
            let monday = (day - (day + EPOCH_WEEKDAY).rem_euclid(7)) * DAY;
            let t = monday + i64::from(weekday) * DAY + i64::from(hour) * 3600;
            Some(if t <= now { t } else { t - WEEK })
        }
    }
}

/// The next scheduled time after `now`.
pub fn next_slot(s: &BackupSchedule, now: i64) -> Option<i64> {
    let period = match s {
        BackupSchedule::Off => return None,
        BackupSchedule::Daily { .. } => DAY,
        BackupSchedule::Weekly { .. } => WEEK,
    };
    last_slot(s, now).map(|t| t + period)
}

/// Days since 1970-01-01 to (year, month, day) (Howard Hinnant's algorithm).
pub(crate) fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// (year, month, day) to days since 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

const PREFIX: &str = "opnterm-backup-";
const SUFFIX: &str = ".obak";

/// `opnterm-backup-20261201T030000Z.obak`.
pub fn file_name(at: i64) -> String {
    let (y, m, d) = civil(at.div_euclid(DAY));
    let s = at.rem_euclid(DAY);
    format!(
        "{PREFIX}{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z{SUFFIX}",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

/// The time in a name `file_name` made; None for any other name, so
/// pruning never touches files this server didn't write.
pub fn parse_file_name(name: &str) -> Option<i64> {
    let t = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let b = t.as_bytes();
    if b.len() != 16 || b[8] != b'T' || b[15] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let s = &t[r];
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (y, mo, d) = (num(0..4)?, num(4..6)?, num(6..8)?);
    let (h, mi, s) = (num(9..11)?, num(11..13)?, num(13..15)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 59 {
        return None;
    }
    let at = days_from_civil(i64::from(y), mo, d) * DAY
        + i64::from(h) * 3600
        + i64::from(mi) * 60
        + i64::from(s);
    (file_name(at) == name).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-01 (a Tuesday) 10:30:00 UTC.
    const NOW: i64 = 1_796_121_000;

    #[test]
    fn names() {
        assert_eq!(file_name(NOW), "opnterm-backup-20261201T103000Z.obak");
        assert_eq!(file_name(0), "opnterm-backup-19700101T000000Z.obak");
        assert_eq!(
            file_name(951_782_400),
            "opnterm-backup-20000229T000000Z.obak"
        );
        for t in [0, NOW, 951_782_400, 4_102_444_799] {
            assert_eq!(parse_file_name(&file_name(t)), Some(t));
        }
        for bad in [
            "opnterm-backup-20261301T103000Z.obak",
            "opnterm-backup-20261201T103000Z.obak.partial",
            "opnterm-backup-2026120xT103000Z.obak",
            "opnterm-backup-20260231T103000Z.obak",
            "something-else.obak",
            "opnterm-backup-+2026120T103000Z.obak",
        ] {
            assert_eq!(parse_file_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn daily() {
        let s = BackupSchedule::Daily { hour: 3 };
        let today_3 = NOW - 7 * 3600 - 1800;
        assert_eq!(file_name(today_3), "opnterm-backup-20261201T030000Z.obak");
        assert_eq!(last_slot(&s, NOW), Some(today_3));
        assert_eq!(next_slot(&s, NOW), Some(today_3 + DAY));
        assert_eq!(last_slot(&s, today_3), Some(today_3));
        assert_eq!(last_slot(&s, today_3 - 1), Some(today_3 - DAY));
        let late = BackupSchedule::Daily { hour: 23 };
        assert_eq!(
            file_name(last_slot(&late, NOW).unwrap()),
            "opnterm-backup-20261130T230000Z.obak"
        );
    }

    #[test]
    fn weekly() {
        // Sunday 02:00 -> last was 2026-11-29.
        let s = BackupSchedule::Weekly {
            weekday: 6,
            hour: 2,
        };
        assert_eq!(
            file_name(last_slot(&s, NOW).unwrap()),
            "opnterm-backup-20261129T020000Z.obak"
        );
        assert_eq!(
            file_name(next_slot(&s, NOW).unwrap()),
            "opnterm-backup-20261206T020000Z.obak"
        );
        // Tuesday (today) 10:00 has passed, 11:00 not yet.
        let s = BackupSchedule::Weekly {
            weekday: 1,
            hour: 10,
        };
        assert_eq!(
            file_name(last_slot(&s, NOW).unwrap()),
            "opnterm-backup-20261201T100000Z.obak"
        );
        let s = BackupSchedule::Weekly {
            weekday: 1,
            hour: 11,
        };
        assert_eq!(
            file_name(last_slot(&s, NOW).unwrap()),
            "opnterm-backup-20261124T110000Z.obak"
        );
        assert_eq!(last_slot(&BackupSchedule::Off, NOW), None);
        assert!(!valid(&BackupSchedule::Weekly {
            weekday: 7,
            hour: 0
        }));
        assert!(!valid(&BackupSchedule::Daily { hour: 24 }));
    }
}
