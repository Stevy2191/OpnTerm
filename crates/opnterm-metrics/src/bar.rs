// SPDX-License-Identifier: GPL-3.0-or-later
//! The host figures a terminal tab's status bar shows: CPU, memory and the
//! root filesystem (`/`), from a light command run every few seconds on
//! the tab's own SSH connection.
//!
//! The command reads `/proc/stat` once (no `sleep`): the CPU share is
//! worked out between two runs ([`BarStats::new`]). Like the probe's
//! parser, [`parse_bar`] never fails; a host without `/proc` (macOS, BSD)
//! still gives its root filesystem.

use crate::probe::{CpuCounters, Mem, cpu_times, df_row, parse_mem};

/// The read-only POSIX sh command run on the host (one `exec`, no sudo).
/// `df` is asked about `/` only, so a dead network mount elsewhere cannot
/// hang it.
pub const BAR_COMMAND: &str = r#"LC_ALL=C; export LC_ALL
echo '@@cpu'; head -n1 /proc/stat 2>/dev/null
echo '@@mem'; grep -E '^(MemTotal|MemAvailable|MemFree|Buffers|Cached):' /proc/meminfo 2>/dev/null
echo '@@root'; df -P -k / 2>/dev/null
echo '@@end'
"#;

/// One run of [`BAR_COMMAND`]. Missing sections are `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BarSample {
    /// The cumulative CPU counters, for a share between two runs.
    pub cpu: Option<CpuCounters>,
    pub mem: Option<Mem>,
    pub root: Option<RootDisk>,
}

impl BarSample {
    /// Whether the host printed anything we read: without it (a switch or
    /// router command line rather than a Unix shell) there is nothing to
    /// show and no point in asking again.
    pub fn found_anything(&self) -> bool {
        self.cpu.is_some() || self.mem.is_some() || self.root.is_some()
    }
}

/// The filesystem mounted at `/`, sizes in KiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootDisk {
    pub total_kib: u64,
    pub used_kib: u64,
    pub avail_kib: u64,
}

impl RootDisk {
    /// The share in use as `df` shows it (`Use%`): used of used plus
    /// available, so the space reserved for root counts as free of
    /// neither. `None` for an empty filesystem.
    pub fn used_percent(&self) -> Option<f32> {
        let usable = self.used_kib.checked_add(self.avail_kib)?;
        (usable > 0).then(|| (100.0 * self.used_kib as f64 / usable as f64) as f32)
    }
}

/// Parses the output of [`BAR_COMMAND`]. Lines before the first marker (a
/// login banner) are ignored.
pub fn parse_bar(output: &str) -> BarSample {
    let mut sample = BarSample::default();
    let mut section: Option<&str> = None;
    let mut lines: Vec<&str> = Vec::new();
    let mut finish = |name: Option<&str>, lines: &mut Vec<&str>| {
        match name {
            Some("cpu") => {
                sample.cpu = lines
                    .iter()
                    .find_map(|l| cpu_times(l))
                    .map(|(total, idle)| CpuCounters { total, idle });
            }
            Some("mem") => sample.mem = parse_mem(lines),
            Some("root") => sample.root = parse_root(lines),
            _ => {}
        }
        lines.clear();
    };
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(name) = line.trim().strip_prefix("@@")
            && matches!(name, "cpu" | "mem" | "root" | "end")
        {
            finish(section, &mut lines);
            section = Some(name);
            continue;
        }
        if section.is_some() {
            lines.push(line);
        }
    }
    finish(section, &mut lines);
    sample
}

/// The `/` row of `df -P -k /`. Unlike the Dashboard's list, no
/// filesystem is skipped: in a container `/` is an `overlay`, and it is
/// still the disk the user asked about.
fn parse_root(lines: &[&str]) -> Option<RootDisk> {
    lines
        .iter()
        .filter_map(|l| df_row(l))
        .find(|row| row.mount == "/" && row.total_kib > 0)
        .map(|row| RootDisk {
            total_kib: row.total_kib,
            used_kib: row.used_kib,
            avail_kib: row.avail_kib,
        })
}

/// What the status bar shows, each as a share 0–100.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BarStats {
    /// Busy CPU between the previous run and this one; `None` after the
    /// first run (there is nothing to compare with yet).
    pub cpu_percent: Option<f32>,
    pub mem_percent: Option<f32>,
    pub root_percent: Option<f32>,
    /// Free space on `/` for the user (df's `Available`), in KiB.
    pub root_avail_kib: Option<u64>,
    /// The host has `/proc` (Linux): the CPU figure will come.
    pub has_cpu: bool,
}

impl BarStats {
    /// The figures from run `now`, with the CPU share since `earlier`.
    pub fn new(earlier: Option<&BarSample>, now: &BarSample) -> BarStats {
        let cpu_percent = match (earlier.and_then(|e| e.cpu), now.cpu) {
            (Some(a), Some(b)) => b.busy_since(a),
            _ => None,
        };
        let mem_percent = now
            .mem
            .filter(|m| m.total_kib > 0)
            .map(|m| (100.0 * m.used_kib.min(m.total_kib) as f64 / m.total_kib as f64) as f32);
        BarStats {
            cpu_percent,
            mem_percent,
            root_percent: now.root.and_then(|r| r.used_percent()),
            root_avail_kib: now.root.map(|r| r.avail_kib),
            has_cpu: now.cpu.is_some(),
        }
    }
}
