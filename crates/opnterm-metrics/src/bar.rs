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
/// hang it. On macOS `/` is the small sealed system volume, so the Data
/// volume, which holds everything else, is read in its place.
pub const BAR_COMMAND: &str = r#"LC_ALL=C; export LC_ALL
echo '@@cpu'; head -n1 /proc/stat 2>/dev/null
echo '@@mem'; grep -E '^(MemTotal|MemAvailable|MemFree|Buffers|Cached):' /proc/meminfo 2>/dev/null
echo '@@root'; D=/; if [ -d /System/Volumes/Data ]; then D=/System/Volumes/Data; fi; df -P -k "$D" 2>/dev/null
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

/// The filesystem mounted at `/` (macOS: its Data volume), sizes in KiB.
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
        (usable > 0).then_some((100.0 * self.used_kib as f64 / usable as f64) as f32)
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

/// The row of `df -P -k /` (macOS: of the Data volume). Unlike the Dashboard's list, no
/// filesystem is skipped: in a container `/` is an `overlay`, and it is
/// still the disk the user asked about.
fn parse_root(lines: &[&str]) -> Option<RootDisk> {
    lines
        .iter()
        .filter_map(|l| df_row(l))
        .find(|row| matches!(row.mount, "/" | "/System/Volumes/Data") && row.total_kib > 0)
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

    /// The status line's text: "CPU 12%  MEM 41%  Disk / 62%", leaving out
    /// what the host doesn't give; `None` when it gives nothing.
    pub fn label(&self) -> Option<String> {
        let pct = |p: f32| p.clamp(0.0, 100.0) as u32;
        let mut parts = Vec::new();
        match self.cpu_percent {
            Some(p) => parts.push(format!("CPU {}%", pct(p.round()))),
            None if self.has_cpu => parts.push("CPU \u{2013}".to_string()),
            None => {}
        }
        if let Some(p) = self.mem_percent {
            parts.push(format!("MEM {}%", pct(p.round())));
        }
        if let Some(p) = self.root_percent {
            // Rounded up, as `df` does: a nearly full disk never reads lower.
            parts.push(format!("Disk / {}%", pct(p.ceil())));
        }
        (!parts.is_empty()).then(|| parts.join("  "))
    }
}

/// How often the front terminal asks its host for the figures, in ms.
pub const BAR_EVERY_MS: u64 = 3_000;
/// Failed runs in a row before a terminal stops asking (until it
/// reconnects).
pub const BAR_TRIES: u8 = 3;

/// The status line's figures for one terminal, for apps that keep time
/// themselves (the web page and the phone): asked for every
/// [`BAR_EVERY_MS`] while the terminal is the one in front.
#[derive(Clone, Debug, Default)]
pub struct BarPoller {
    /// The previous run and when it came (ms): the CPU share is worked out
    /// against it.
    last: Option<(BarSample, u64)>,
    shown: Option<BarStats>,
    next_at: Option<u64>,
    running: bool,
    failures: u8,
    /// The host has nothing to show (no Unix shell) or kept failing.
    gave_up: bool,
}

impl BarPoller {
    /// Whether a run is due at `now_ms`; when it is, the run counts as
    /// started: report it with [`BarPoller::done`].
    pub fn start(&mut self, now_ms: u64) -> bool {
        if self.running || self.gave_up || self.next_at.is_some_and(|t| now_ms < t) {
            return false;
        }
        self.running = true;
        true
    }

    /// A run ended at `now_ms` with the command's output, or failed.
    pub fn done(&mut self, now_ms: u64, output: Result<&str, ()>) {
        self.running = false;
        self.next_at = Some(now_ms + BAR_EVERY_MS);
        let Ok(out) = output else {
            self.failures = self.failures.saturating_add(1);
            if self.failures >= BAR_TRIES {
                self.gave_up = true;
                self.shown = None;
            }
            return;
        };
        let sample = parse_bar(out);
        if !sample.found_anything() {
            // A switch or router command line: nothing to show.
            self.gave_up = true;
            self.shown = None;
            return;
        }
        self.failures = 0;
        // After a while in the background the share would be an average
        // over all that time: start over instead.
        let earlier = self
            .last
            .as_ref()
            .filter(|(_, at)| now_ms.saturating_sub(*at) <= BAR_EVERY_MS * 3)
            .map(|(s, _)| s);
        let mut stats = BarStats::new(earlier, &sample);
        if stats.cpu_percent.is_none() && earlier.is_none() {
            // Keep the last share rather than flicker to "–".
            stats.cpu_percent = self.shown.and_then(|s| s.cpu_percent);
        }
        self.shown = Some(stats);
        self.last = Some((sample, now_ms));
    }

    /// The figures to show; `None` before the first run or after giving up.
    pub fn shown(&self) -> Option<BarStats> {
        self.shown
    }

    /// The host gives nothing, or kept failing: no more runs.
    pub fn gave_up(&self) -> bool {
        self.gave_up
    }
}
