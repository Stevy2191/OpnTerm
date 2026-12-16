// SPDX-License-Identifier: GPL-3.0-or-later
//! The probe command and its parser.
//!
//! The parser never fails: every section is optional and parsed on its own, so a
//! host without `/proc` (macOS), without `MemAvailable` (old kernels), with
//! BusyBox tools or with Docker it may not use still yields whatever it printed.

use serde::{Deserialize, Serialize};

/// The read-only POSIX sh command run on a host (one `exec`, no sudo, about 1 s).
///
/// `df` and `docker ps`, which can hang on a dead network mount or daemon,
/// get `timeout 5` where the host has a working `timeout` (GNU or BusyBox).
pub const PROBE_COMMAND: &str = r#"LC_ALL=C; export LC_ALL
T=; if command -v timeout >/dev/null 2>&1 && timeout 5 true >/dev/null 2>&1; then T='timeout 5'; fi
echo '@@os'; uname -sr
echo '@@uptime'; cat /proc/uptime 2>/dev/null
echo '@@load'; cat /proc/loadavg 2>/dev/null
echo '@@cpu'; head -n1 /proc/stat 2>/dev/null; sleep 1; head -n1 /proc/stat 2>/dev/null
echo '@@mem'; grep -E '^(MemTotal|MemAvailable|MemFree|Buffers|Cached|SwapTotal|SwapFree):' /proc/meminfo 2>/dev/null
echo '@@df'; $T df -P -k -T 2>/dev/null || { echo '@@df'; $T df -P -k 2>/dev/null; }
echo '@@docker'; if command -v docker >/dev/null 2>&1; then $T docker ps -a --format '{{.Names}}|{{.Status}}' 2>&1 | head -n 300; else echo 'absent'; fi
echo '@@nproc'; nproc 2>/dev/null
echo '@@osrel'; grep '^PRETTY_NAME=' /etc/os-release 2>/dev/null
echo '@@end'
"#;

/// [`PROBE_COMMAND`] plus the usage of each of `watch_paths` (the host's
/// "Also watch paths"), one `@@watch` section per path. A path that is not
/// absolute or holds a control character is left out, and the rest is
/// single-quoted, so nothing in a setting can run as a command.
pub fn probe_command(watch_paths: &[String]) -> String {
    probe_command_in(watch_paths, false)
}

/// [`probe_command`] that also runs the failed-jobs check (`jobs`: the
/// host's "Scheduled job alerts" is on): a `@@jobs` section with what
/// [`opnterm_core::scheduled_jobs::failed_jobs_probe`] prints. Off, the
/// command is the one every host always had.
pub fn probe_command_in(watch_paths: &[String], jobs: bool) -> String {
    let mut cmd = PROBE_COMMAND.to_owned();
    if jobs {
        let at = cmd.rfind("echo '@@end'").unwrap_or(cmd.len());
        cmd.insert_str(
            at,
            &format!(
                "echo '@@jobs'; {} 2>/dev/null\n",
                opnterm_core::scheduled_jobs::failed_jobs_probe()
            ),
        );
    }
    let paths: Vec<&str> = watch_paths
        .iter()
        .map(|p| p.trim())
        .filter(|p| p.starts_with('/') && !p.chars().any(char::is_control))
        .collect();
    if paths.is_empty() {
        return cmd;
    }
    // Before the closing marker: the parser stops reading at `@@end`.
    let at = cmd.rfind("echo '@@end'").unwrap_or(cmd.len());
    let mut extra = String::new();
    for p in paths {
        let quoted = p.replace('\'', "'\\''");
        extra.push_str(&format!(
            "echo '@@watch'; echo '{quoted}'; $T df -P -k -- '{quoted}' 2>/dev/null | tail -n 1\n"
        ));
    }
    cmd.insert_str(at, &extra);
    cmd
}

/// Everything one probe run reported. Missing sections are `None` / empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProbeResult {
    /// `uname -sr`, e.g. `Linux 6.8.0-49-generic`.
    pub os: Option<String>,
    pub uptime_secs: Option<u64>,
    /// 1, 5 and 15 minute load averages.
    pub load: Option<[f32; 3]>,
    /// Busy CPU share over the probe's one-second window, 0–100.
    pub cpu_percent: Option<f32>,
    /// The host's cumulative CPU counters at the end of the window, for a
    /// share over the whole time between two runs..
    #[serde(default)]
    pub cpu_counters: Option<CpuCounters>,
    pub mem: Option<Mem>,
    pub disks: Vec<Disk>,
    /// The usage of the host's "Also watch paths", each under the path as
    /// set (not the mount `df` found it on). Missing in older samples:
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watched: Vec<Disk>,
    pub docker: DockerState,
    /// `nproc`: CPU cores, to judge the load against. `None` from older
    /// probes (and samples stored before it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    /// The distribution, from `/etc/os-release`'s `PRETTY_NAME`, e.g.
    /// `Ubuntu 24.04.1 LTS`. `None` as for `cores`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_name: Option<String>,
    /// Scheduled jobs that failed (cron lines of the last hour that say so,
    /// systemd timers whose service last failed). Only probed where the
    /// host's "Scheduled job alerts" is on; none otherwise, and in samples
    /// stored before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_jobs: Vec<opnterm_core::scheduled_jobs::FailedJob>,
}

impl ProbeResult {
    /// Whether the probe found anything (a Linux shell answered): without
    /// uptime, load, CPU or memory, metrics are not supported there.
    pub fn found_anything(&self) -> bool {
        self.uptime_secs.is_some()
            || self.load.is_some()
            || self.cpu_percent.is_some()
            || self.mem.is_some()
    }
}

/// Memory figures in KiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mem {
    pub total_kib: u64,
    /// `total − MemAvailable`, or `total − free − buffers − cached` without `MemAvailable`.
    pub used_kib: u64,
    pub swap_total_kib: u64,
    pub swap_used_kib: u64,
}

/// One mounted filesystem worth showing, sizes in KiB.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub mount: String,
    pub total_kib: u64,
    pub used_kib: u64,
    /// The filesystem type (`ext4`, `squashfs`), when `df` printed it
    /// (`-T`). Samples from before it was kept have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs_type: Option<String>,
}

/// What `docker ps` said.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockerState {
    /// No `docker` command (or the section was never printed).
    #[default]
    Absent,
    /// `docker` exists but the user may not talk to the daemon.
    NoPermission,
    /// The containers listed (empty when none, or when the daemon is not running).
    Containers(Vec<Container>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    pub name: String,
    pub state: ContainerState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContainerState {
    /// Up, with no health check (or one still starting).
    Running,
    Healthy,
    Unhealthy,
    Restarting,
    /// Exited with this exit code.
    Exited(i32),
    Paused,
    /// Created, dead, removing or anything unrecognised.
    Other,
}

/// Filesystem sources (the first `df` column) that are never real disks.
const SKIP_FILESYSTEMS: &[&str] = &[
    "tmpfs", "devtmpfs", "overlay", "squashfs", "proc", "sysfs", "efivarfs", "devfs",
];
/// Mount trees that never hold real disks; the directory itself is skipped as well.
const SKIP_MOUNT_TREES: &[&str] = &["/snap", "/run", "/sys", "/proc", "/dev"];

/// Parses the output of [`PROBE_COMMAND`]. Never fails; a truncated output (no
/// `@@end`) yields what was printed before it was cut off.
pub fn parse_probe(output: &str) -> ProbeResult {
    let mut result = ProbeResult::default();
    for (name, lines) in sections(output) {
        match name {
            "os" => result.os = parse_os(&lines),
            "uptime" => result.uptime_secs = parse_uptime(&lines),
            "load" => result.load = parse_load(&lines),
            "cpu" => {
                result.cpu_percent = parse_cpu(&lines);
                result.cpu_counters = lines
                    .iter()
                    .filter_map(|l| cpu_times(l))
                    .nth(1)
                    .map(|(total, idle)| CpuCounters { total, idle });
            }
            "mem" => result.mem = parse_mem(&lines),
            "df" => {
                // A host without `-T` prints nothing in the first section
                // and the untyped rows in the second: the first section
                // with rows wins.
                if result.disks.is_empty() {
                    result.disks = parse_df(&lines);
                }
            }
            "watch" => result.watched.extend(parse_watch(&lines)),
            "docker" => result.docker = parse_docker(&lines),
            "nproc" => {
                result.cores = first_line(&lines)
                    .and_then(|n| n.parse::<u32>().ok())
                    .filter(|n| *n > 0)
            }
            "osrel" => result.os_name = crate::detail::parse_os_release(&lines),
            "jobs" => {
                result.failed_jobs = opnterm_core::scheduled_jobs::parse_failed(&lines.join("\n"))
            }
            _ => {}
        }
    }
    result
}

const SECTIONS: &[&str] = &[
    "os", "uptime", "load", "cpu", "mem", "df", "watch", "docker", "nproc", "osrel", "jobs", "end",
];

/// Splits the output at its `@@name` marker lines. Lines before the first marker
/// (e.g. a login banner) are ignored.
fn sections(output: &str) -> Vec<(&str, Vec<&str>)> {
    let mut out: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(name) = line.trim().strip_prefix("@@")
            && SECTIONS.contains(&name)
        {
            out.push((name, Vec::new()));
            continue;
        }
        if let Some((_, lines)) = out.last_mut() {
            lines.push(line);
        }
    }
    out
}

pub(crate) fn first_line<'a>(lines: &[&'a str]) -> Option<&'a str> {
    lines.iter().map(|l| l.trim()).find(|l| !l.is_empty())
}

fn parse_os(lines: &[&str]) -> Option<String> {
    first_line(lines).map(str::to_owned)
}

/// `/proc/uptime`: `350735.47 1382345.92` → 350735.
pub(crate) fn parse_uptime(lines: &[&str]) -> Option<u64> {
    let secs: f64 = first_line(lines)?.split_whitespace().next()?.parse().ok()?;
    (secs.is_finite() && secs >= 0.0).then_some(secs as u64)
}

/// `/proc/loadavg`: `0.52 0.58 0.59 1/389 12345`.
pub(crate) fn parse_load(lines: &[&str]) -> Option<[f32; 3]> {
    let mut fields = first_line(lines)?.split_whitespace();
    let mut load = [0.0; 3];
    for slot in &mut load {
        let v: f32 = fields.next()?.parse().ok()?;
        // NaN or infinity would not survive the JSON the sample is stored as.
        if !v.is_finite() || v < 0.0 {
            return None;
        }
        *slot = v;
    }
    Some(load)
}

/// A host's cumulative CPU time in jiffies (`/proc/stat`'s `cpu` line):
/// all of it, and idle plus iowait.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuCounters {
    pub total: u64,
    pub idle: u64,
}

impl CpuCounters {
    /// The busy share, 0–100, between `earlier` and these counters; `None`
    /// when they went backwards (a reboot), did not move, or are garbage.
    pub fn busy_since(self, earlier: CpuCounters) -> Option<f32> {
        let total = self.total.checked_sub(earlier.total)?;
        let idle = self.idle.checked_sub(earlier.idle)?;
        if total == 0 || idle > total {
            return None;
        }
        Some((100.0 * (total - idle) as f64 / total as f64) as f32)
    }
}

/// One aggregate `cpu` line of `/proc/stat` as (total, idle incl. iowait) jiffies.
pub(crate) fn cpu_times(line: &str) -> Option<(u64, u64)> {
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    // user nice system idle iowait irq softirq steal; guest and guest_nice are
    // already counted in user and nice, so they are left out.
    let values: Vec<u64> = fields.take(8).map_while(|f| f.parse().ok()).collect();
    if values.len() < 4 {
        return None;
    }
    // Checked: garbage counters must not overflow (and panic in debug builds).
    let total = values.iter().try_fold(0u64, |a, &v| a.checked_add(v))?;
    let idle = values[3].checked_add(values.get(4).copied().unwrap_or(0))?;
    Some((total, idle))
}

/// Busy share between the two `/proc/stat` samples.
fn parse_cpu(lines: &[&str]) -> Option<f32> {
    let mut samples = lines.iter().filter_map(|l| cpu_times(l));
    let (total1, idle1) = samples.next()?;
    let (total2, idle2) = samples.next()?;
    let total = total2.checked_sub(total1)?;
    let idle = idle2.checked_sub(idle1)?;
    if total == 0 || idle > total {
        return None;
    }
    Some(100.0 * (total - idle) as f32 / total as f32)
}

/// `/proc/meminfo` lines such as `MemTotal:       16318480 kB`.
pub(crate) fn parse_mem(lines: &[&str]) -> Option<Mem> {
    let field = |key: &str| -> Option<u64> {
        lines.iter().find_map(|line| {
            let (name, rest) = line.split_once(':')?;
            (name.trim() == key)
                .then(|| rest.split_whitespace().next()?.parse().ok())
                .flatten()
        })
    };
    let total = field("MemTotal")?;
    let used = match field("MemAvailable") {
        Some(available) => total.saturating_sub(available),
        None => total
            .saturating_sub(field("MemFree")?)
            .saturating_sub(field("Buffers").unwrap_or(0))
            .saturating_sub(field("Cached").unwrap_or(0)),
    };
    let swap_total = field("SwapTotal").unwrap_or(0);
    let swap_used = swap_total.saturating_sub(field("SwapFree").unwrap_or(swap_total));
    Some(Mem {
        total_kib: total,
        used_kib: used,
        swap_total_kib: swap_total,
        swap_used_kib: swap_used,
    })
}

/// One `@@watch` section: the path as set, then its `df -P -k` row.
fn parse_watch(lines: &[&str]) -> Option<Disk> {
    let mut it = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty());
    let path = it.next()?;
    let row = df_row(it.next()?)?;
    if row.total_kib == 0 {
        return None;
    }
    Some(Disk {
        mount: path.to_owned(),
        total_kib: row.total_kib,
        used_kib: row.used_kib,
        fs_type: None,
    })
}

/// `df -P -k` (GNU, BusyBox and BSD/macOS layouts). Pseudo filesystems, system
/// mount trees and zero-sized entries are dropped, and a filesystem mounted more
/// than once (bind mounts) is listed only at its first mount.
fn parse_df(lines: &[&str]) -> Vec<Disk> {
    real_filesystems(lines)
        .into_iter()
        .map(|(row, fs_type)| Disk {
            mount: row.mount.to_owned(),
            total_kib: row.total_kib,
            used_kib: row.used_kib,
            fs_type,
        })
        .collect()
}

/// The real filesystems of `df -P -k` output, by the Dashboard's rule:
/// pseudo filesystems, system mount trees and zero-sized entries are
/// dropped, and a filesystem mounted more than once (bind mounts) is
/// listed only at its first mount. With `df -P -k -T` output (a `Type`
/// header), the type column is split off the source first and returned,
/// so typed and untyped output give the same rows.
pub(crate) fn real_filesystems<'a>(lines: &[&'a str]) -> Vec<(DfRow<'a>, Option<String>)> {
    let typed = lines
        .iter()
        .find(|l| !l.trim().is_empty())
        .is_some_and(|header| header.split_whitespace().any(|w| w == "Type"));
    let mut out = Vec::new();
    // A bind mount repeats another row's source and figures; list it once.
    // Same source with different figures (several `none` or `/dev/fuse`
    // mounts) are different filesystems and are all kept.
    let mut seen: Vec<(String, u64, u64)> = Vec::new();
    for line in lines {
        let Some(mut row) = df_row(line) else {
            continue;
        };
        let fs_type = if typed {
            let Some((source, t)) = row.source.rsplit_once(char::is_whitespace) else {
                continue;
            };
            let t = t.to_owned();
            row.source = source.trim_end().to_owned();
            if row.source.is_empty() {
                continue;
            }
            Some(t)
        } else {
            None
        };
        if row.total_kib == 0 || skip_filesystem(&row.source) || skip_mount(row.mount) {
            continue;
        }
        let key = (row.source.clone(), row.total_kib, row.used_kib);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push((row, fs_type));
    }
    out
}

pub(crate) struct DfRow<'a> {
    pub(crate) source: String,
    pub(crate) total_kib: u64,
    pub(crate) used_kib: u64,
    pub(crate) avail_kib: u64,
    pub(crate) mount: &'a str,
}

/// Reads one `df -P` row: `source blocks used available capacity mount`.
///
/// The row is anchored on the capacity column (`42%`, or `-`) preceded by three
/// numbers, so a source with spaces (macOS `map auto_home`) still parses; the
/// mount is the rest of the line after it, spaces included. The header and any
/// line that does not fit are skipped.
pub(crate) fn df_row(line: &str) -> Option<DfRow<'_>> {
    let tokens = tokens_with_offsets(line);
    for i in 4..tokens.len().saturating_sub(1) {
        let (cap_end, cap) = (tokens[i].0 + tokens[i].1.len(), tokens[i].1);
        let is_capacity = cap == "-"
            || cap
                .strip_suffix('%')
                .is_some_and(|n| n.parse::<u32>().is_ok());
        if !is_capacity {
            continue;
        }
        let (Ok(total), Ok(used), Ok(avail)) = (
            tokens[i - 3].1.parse::<u64>(),
            tokens[i - 2].1.parse::<u64>(),
            tokens[i - 1].1.parse::<u64>(),
        ) else {
            continue;
        };
        let source = line[..tokens[i - 3].0].trim().to_owned();
        let mount = line[cap_end..].trim();
        if source.is_empty() || mount.is_empty() {
            return None;
        }
        return Some(DfRow {
            source,
            total_kib: total,
            used_kib: used,
            avail_kib: avail,
            mount,
        });
    }
    None
}

fn tokens_with_offsets(line: &str) -> Vec<(usize, &str)> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                tokens.push((s, &line[s..i]));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push((s, &line[s..]));
    }
    tokens
}

pub(crate) fn skip_filesystem(source: &str) -> bool {
    SKIP_FILESYSTEMS.contains(&source) || source.starts_with("cgroup")
}

pub(crate) fn skip_mount(mount: &str) -> bool {
    let in_tree = |tree: &str| {
        mount == tree
            || mount
                .strip_prefix(tree)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    if SKIP_MOUNT_TREES.iter().any(|tree| in_tree(tree)) {
        return true;
    }
    // macOS: `/` is the sealed system snapshot and `/System/Volumes/Data` holds the
    // user's data; the other system volumes (VM, Preboot, Update, ...) are noise.
    mount.starts_with("/System/Volumes/") && mount != "/System/Volumes/Data"
}

/// `absent`, a permission error, or `name|status` lines from `docker ps -a`.
/// Docker container names: `[A-Za-z0-9][A-Za-z0-9_.-]*`. Anything else with a
/// `|` in it is an error or warning line, not a container.
fn is_container_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub(crate) fn parse_docker(lines: &[&str]) -> DockerState {
    if first_line(lines) == Some("absent") {
        return DockerState::Absent;
    }
    let mut containers = Vec::new();
    let mut denied = false;
    for line in lines {
        let line = line.trim();
        match line.split_once('|') {
            Some((name, status)) if is_container_name(name) => containers.push(Container {
                name: name.to_owned(),
                state: container_state(status),
            }),
            _ => denied |= line.to_ascii_lowercase().contains("permission denied"),
        }
    }
    if containers.is_empty() && denied {
        DockerState::NoPermission
    } else {
        DockerState::Containers(containers)
    }
}

/// Reads the `Status` column of `docker ps`.
fn container_state(status: &str) -> ContainerState {
    let status = status.trim();
    let lower = status.to_ascii_lowercase();
    if lower.starts_with("up") {
        if lower.contains("(paused)") {
            ContainerState::Paused
        } else if lower.contains("(unhealthy)") {
            ContainerState::Unhealthy
        } else if lower.contains("(healthy)") {
            ContainerState::Healthy
        } else {
            ContainerState::Running
        }
    } else if lower.starts_with("restarting") {
        ContainerState::Restarting
    } else if let Some(rest) = lower.strip_prefix("exited") {
        rest.trim_start()
            .strip_prefix('(')
            .and_then(|r| r.split_once(')'))
            .and_then(|(code, _)| code.trim().parse().ok())
            .map_or(ContainerState::Other, ContainerState::Exited)
    } else {
        ContainerState::Other
    }
}
