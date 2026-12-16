// SPDX-License-Identifier: GPL-3.0-or-later
//! "Needs attention": the fixed thresholds of the Dashboard (owner
//! decision 4 of the Dashboard plan).
//!
//! - **Down** only after two failed checks in a row: the sample is `Down`
//!   and so is the host's previous sample.
//! - **CPU** ≥ 90 % for 5 minutes: see [`attention`] for the exact rule.
//! - **Memory** ≥ 90 %, any **disk** ≥ 90 % (≥ 95 % critical).
//! - A **container** `unhealthy`, `restarting` or exited with a non-zero code.
//! - A **scheduled job** that failed, one alert per job, only where the
//!   host's "Scheduled job alerts" is on.
//! - **Needs sign-in once** and **host key changed**.
//!
//! Percentages are floored: 89.9 % is 89 %, not 90 %.

use crate::probe::{ContainerState, Disk, DockerState};
use crate::sample::{HostSample, HostStatus};

/// Threshold for CPU, memory and disks, in percent.
pub const HIGH_PERCENT: u8 = 90;
/// A disk at or above this is shown as critical.
pub const CRITICAL_DISK_PERCENT: u8 = 95;
/// How long CPU must stay high.
pub const CPU_WINDOW_MS: i64 = 5 * 60 * 1000;
/// The CPU reading that opens the window may be at most this old: the
/// window plus the longest metrics interval (600 s). An older one (the
/// laptop slept) proves nothing about the minutes in between.
pub const CPU_ANCHOR_MAX_AGE_MS: i64 = CPU_WINDOW_MS + 10 * 60 * 1000;

/// One reason a host needs attention.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Attention {
    Down,
    CpuHigh,
    MemHigh,
    DiskHigh {
        mount: String,
        percent: u8,
        critical: bool,
    },
    Container {
        name: String,
        state: ContainerState,
    },
    /// A scheduled job failed (its last run). Only with Scheduled job
    /// alerts on.
    Job {
        name: String,
        exit: Option<i32>,
    },
    NeedsSignIn,
    HostKeyChanged,
}

/// `used / total` in whole percent, floored and capped at 100; `None` for
/// an empty total.
fn percent(used: u64, total: u64) -> Option<u8> {
    if total == 0 {
        return None;
    }
    let p = (used as u128 * 100 / total as u128).min(100);
    Some(p as u8)
}

fn cpu(s: &HostSample) -> Option<f32> {
    s.probe.as_ref().and_then(|p| p.cpu_percent)
}

fn cpu_high(c: f32) -> bool {
    c.floor() >= f32::from(HIGH_PERCENT)
}

/// What the alert rules may look at for one host (#127).
#[derive(Clone, Copy, Debug)]
pub struct AlertScope<'a> {
    /// The probe thresholds (CPU, memory, disks, containers) apply. Off
    /// for a host with metrics off, which is checked for up/down only.
    pub probe: bool,
    /// Mounts and filesystem types that never raise a disk alert; see
    /// [`mount_ignored`].
    pub ignore_mounts: &'a [String],
    /// Container rules (unhealthy, restarting, failed exit) apply: the
    /// host's "Container alerts".
    pub containers: bool,
    /// Scheduled job failures raise alerts: the host's "Scheduled job
    /// alerts".
    pub jobs: bool,
    /// The host's "Main disk": the mount the Dashboard's DISK ring shows.
    /// Alerts look at every mount; see [`ring_disk`] for the ring.
    pub main_mount: Option<&'a str>,
}

impl AlertScope<'_> {
    /// Everything on, nothing ignored.
    pub const ALL: AlertScope<'static> = AlertScope {
        probe: true,
        ignore_mounts: &[],
        containers: true,
        jobs: true,
        main_mount: None,
    };
}

/// The disk the DISK ring shows, as (mount, percent): the one mounted at
/// `main_mount` when it is set and among `disks` (trailing slashes
/// ignored, and shown even if it is on the ignore list: the user named
/// it), else the fullest disk not ignored. An unknown main mount falls
/// back to the fullest, so the ring never goes blank because a host's
/// disks changed.
pub fn ring_disk(
    disks: &[Disk],
    ignore: &[String],
    main_mount: Option<&str>,
) -> Option<(String, u8)> {
    ring_disk_in(disks, &[], ignore, main_mount)
}

/// [`ring_disk`] where the main mount may also be one of the `watched`
/// paths (they are only ever chosen by name, never as the fullest disk).
pub fn ring_disk_in(
    disks: &[Disk],
    watched: &[Disk],
    ignore: &[String],
    main_mount: Option<&str>,
) -> Option<(String, u8)> {
    let norm = |m: &str| {
        let t = m.trim().trim_end_matches('/');
        if t.is_empty() {
            "/".to_owned()
        } else {
            t.to_owned()
        }
    };
    if let Some(want) = main_mount.map(norm)
        && let Some(d) = disks.iter().chain(watched).find(|d| norm(&d.mount) == want)
        && let Some(p) = percent(d.used_kib, d.total_kib)
    {
        return Some((d.mount.clone(), p));
    }
    disks
        .iter()
        .filter(|d| !mount_ignored(&d.mount, d.fs_type.as_deref(), ignore))
        .filter_map(|d| percent(d.used_kib, d.total_kib).map(|p| (d, p)))
        .max_by_key(|(d, p)| (*p, d.total_kib))
        .map(|(d, p)| (d.mount.clone(), p))
}

/// Whether a disk is on the ignore list. An entry starting with `/` is a
/// path: it matches the mount itself or a directory above it (`/rom`
/// hides `/rom` and `/rom/sub`, never `/romdata`), trailing slashes
/// ignored. Any other entry is a filesystem type, compared ignoring case.
pub fn mount_ignored(mount: &str, fs_type: Option<&str>, ignore: &[String]) -> bool {
    ignore.iter().any(|entry| {
        let entry = entry.trim();
        if entry.starts_with('/') {
            let dir = entry.trim_end_matches('/');
            let m = mount.trim_end_matches('/');
            // "/" trims to "": the root hides everything.
            dir.is_empty()
                || m == dir
                || m.strip_prefix(dir)
                    .is_some_and(|rest| rest.starts_with('/'))
        } else {
            !entry.is_empty() && fs_type.is_some_and(|t| t.eq_ignore_ascii_case(entry))
        }
    })
}

/// [`attention_in`] with every rule on and nothing ignored.
pub fn attention(sample: &HostSample, history: &[HostSample], now_ms: i64) -> Vec<Attention> {
    attention_in(sample, history, now_ms, &AlertScope::ALL)
}

/// What needs attention for `sample`, given earlier samples of the host.
///
/// `history` may hold samples of other hosts and the current sample itself;
/// only the same host's samples taken before `sample.at_ms` count.
///
/// The probe thresholds (CPU, memory, disks, containers) apply only to a
/// sample whose status is `Up`: a down or unreachable sample may still
/// carry the last probe for display, and must not raise stale alerts.
///
/// CPU rule (precise): consider the CPU readings (samples with a
/// `cpu_percent`) of the host, plus the current one. With `T` the current
/// sample's `at_ms`, CPU is high when
/// - the current reading is ≥ 90 %, and
/// - there is an earlier reading taken at or before `T − 5 min` (the
///   *anchor*, the latest such reading), no older than `T − 15 min`
///   ([`CPU_ANCHOR_MAX_AGE_MS`]), and
/// - the anchor and every reading after it are ≥ 90 %.
///
/// So the history must cover the whole 5 minutes before the sample, and a
/// single reading below 90 % inside the window clears it. The result
/// depends only on the samples, never on when it is evaluated: `now_ms`
/// is accepted for callers (and later rules) but not used by these rules.
pub fn attention_in(
    sample: &HostSample,
    history: &[HostSample],
    now_ms: i64,
    scope: &AlertScope,
) -> Vec<Attention> {
    let _ = now_ms;
    let mut earlier: Vec<&HostSample> = history
        .iter()
        .filter(|h| h.host == sample.host && h.at_ms < sample.at_ms)
        .collect();
    earlier.sort_by_key(|h| h.at_ms);

    let mut out = Vec::new();
    match sample.status {
        HostStatus::Down => {
            if earlier.last().is_some_and(|p| p.status == HostStatus::Down) {
                out.push(Attention::Down);
            }
        }
        HostStatus::NeedsSignIn => out.push(Attention::NeedsSignIn),
        HostStatus::HostKeyChanged => out.push(Attention::HostKeyChanged),
        HostStatus::Up | HostStatus::NotSupported | HostStatus::Unknown => {}
    }

    if sample.status != HostStatus::Up || !scope.probe {
        return out;
    }
    let Some(probe) = &sample.probe else {
        return out;
    };

    if cpu(sample).is_some_and(cpu_high) && cpu_held(&earlier, sample.at_ms) {
        out.push(Attention::CpuHigh);
    }
    if let Some(m) = &probe.mem
        && percent(m.used_kib, m.total_kib).is_some_and(|p| p >= HIGH_PERCENT)
    {
        out.push(Attention::MemHigh);
    }
    // A watched path on a filesystem already listed (the same figures) is
    // the same full disk: one alert.
    let mut seen: Vec<(u64, u64)> = Vec::new();
    for d in probe.disks.iter().chain(&probe.watched) {
        if mount_ignored(&d.mount, d.fs_type.as_deref(), scope.ignore_mounts) {
            continue;
        }
        if seen.contains(&(d.total_kib, d.used_kib)) {
            continue;
        }
        seen.push((d.total_kib, d.used_kib));
        if let Some(p) = percent(d.used_kib, d.total_kib)
            && p >= HIGH_PERCENT
        {
            out.push(Attention::DiskHigh {
                mount: d.mount.clone(),
                percent: p,
                critical: p >= CRITICAL_DISK_PERCENT,
            });
        }
    }
    if scope.containers
        && let DockerState::Containers(list) = &probe.docker
    {
        for c in list {
            let bad = match c.state {
                ContainerState::Unhealthy | ContainerState::Restarting => true,
                ContainerState::Exited(code) => code != 0,
                ContainerState::Running
                | ContainerState::Healthy
                | ContainerState::Paused
                | ContainerState::Other => false,
            };
            if bad {
                out.push(Attention::Container {
                    name: c.name.clone(),
                    state: c.state,
                });
            }
        }
    }
    if scope.jobs {
        for j in &probe.failed_jobs {
            out.push(Attention::Job {
                name: j.name.clone(),
                exit: j.exit,
            });
        }
    }
    out
}

/// Whether the earlier CPU readings (sorted by time) keep CPU high over the
/// whole window ending at the current sample's time `at_ms` (see
/// [`attention`]).
fn cpu_held(earlier: &[&HostSample], at_ms: i64) -> bool {
    let readings: Vec<(i64, f32)> = earlier
        .iter()
        .filter_map(|s| cpu(s).map(|c| (s.at_ms, c)))
        .collect();
    let window_start = at_ms - CPU_WINDOW_MS;
    let Some(anchor) = readings.iter().rposition(|(at, _)| *at <= window_start) else {
        return false;
    };
    if readings[anchor].0 < at_ms - CPU_ANCHOR_MAX_AGE_MS {
        return false;
    }
    readings[anchor..].iter().all(|(_, c)| cpu_high(*c))
}
