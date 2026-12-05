// SPDX-License-Identifier: GPL-3.0-or-later
//! The host detail command, run only while a host's Metrics page is open,
//! and its parser.
//!
//! Like the probe, the parser never fails as a whole: each section is
//! parsed on its own, so a host where a source is missing or unreadable
//! still yields every other section. Counters are read twice, one second
//! apart (one shared `sleep 1`), for per-core CPU shares and disk and
//! network throughput. All arithmetic on host figures saturates or is
//! checked, and no NaN or infinity is ever produced.

use opnterm_core::history_point::HistoryPoint;
use serde::{Deserialize, Serialize};

use crate::probe::{
    CpuCounters, DockerState, ProbeResult, first_line, parse_docker, parse_load, parse_mem,
    parse_uptime, real_filesystems,
};

/// The read-only POSIX sh command for the Metrics page (one `exec`, no
/// sudo, BusyBox-compatible, about 1.1 s: one `sleep 1` between the two
/// counter readings).
///
/// `last` is tried with ISO times, then plain, then BusyBox style; a
/// repeated `@@logins` marker replaces what a failed attempt printed.
/// `df` and `docker ps`, which can hang on a dead network mount or
/// daemon, get `timeout 5` where the host has a working `timeout` (GNU or
/// BusyBox). The interfaces' files are read by one `grep` and one `ls`,
/// however many interfaces there are.
pub const DETAIL_COMMAND: &str = r#"LC_ALL=C; export LC_ALL
T=; if command -v timeout >/dev/null 2>&1 && timeout 5 true >/dev/null 2>&1; then T='timeout 5'; fi
echo '@@t1'; cat /proc/uptime 2>/dev/null
echo '@@cpu1'; grep '^cpu' /proc/stat 2>/dev/null
echo '@@disk1'; cat /proc/diskstats 2>/dev/null
echo '@@net1'; cat /proc/net/dev 2>/dev/null
sleep 1
echo '@@t2'; cat /proc/uptime 2>/dev/null
echo '@@cpu2'; grep '^cpu' /proc/stat 2>/dev/null
echo '@@disk2'; cat /proc/diskstats 2>/dev/null
echo '@@net2'; cat /proc/net/dev 2>/dev/null
echo '@@nproc'; nproc 2>/dev/null
echo '@@cpuinfo'; grep -E '^(model name|cpu model|Model|Hardware)[[:space:]]*:' /proc/cpuinfo 2>/dev/null | head -n 4
echo '@@meminfo'; cat /proc/meminfo 2>/dev/null
echo '@@df'; $T df -P -k -T 2>/dev/null || { echo '@@df'; $T df -P -k 2>/dev/null; }
echo '@@block'; for d in /sys/block/*; do [ -e "$d" ] || continue; n=${d##*/}; case $n in loop*|ram*|zram*|dm-*|md*|sr*|fd*|nbd*|mmcblk*boot*|mmcblk*rpmb|nvme*c*n*) continue;; esac; printf '%s|%s|%s|%s|%s\n' "$n" "$(cat "$d/size" 2>/dev/null)" "$(cat "$d/queue/rotational" 2>/dev/null)" "$(cat "$d/removable" 2>/dev/null)" "$(cat "$d/device/model" 2>/dev/null)"; done
echo '@@ifaces'; grep -H . /sys/class/net/*/operstate /sys/class/net/*/address 2>/dev/null
echo '@@ifkind'; ls -d /sys/class/net/*/device /sys/class/net/*/master 2>/dev/null
echo '@@addr'; ip -o addr 2>/dev/null
echo '@@hostname'; hostname 2>/dev/null || cat /proc/sys/kernel/hostname 2>/dev/null
echo '@@osrel'; grep '^PRETTY_NAME=' /etc/os-release 2>/dev/null
echo '@@os'; uname -sr
echo '@@arch'; uname -m
echo '@@load'; cat /proc/loadavg 2>/dev/null
echo '@@virt'; systemd-detect-virt 2>/dev/null
echo '@@docker'; if command -v docker >/dev/null 2>&1; then $T docker ps -a --format '{{.Names}}|{{.Status}}' 2>&1 | head -n 300; else echo 'absent'; fi
echo '@@logins'; if command -v last >/dev/null 2>&1; then last -n 20 -w --time-format iso 2>&1 || { echo '@@logins'; last -n 20 -w 2>&1 || { echo '@@logins'; last 2>&1 | head -n 25; }; }; else echo 'absent'; fi
echo '@@end'
"#;

/// Everything one detail run reported. Missing sections are `None` / empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostDetail {
    pub cpu: Option<CpuDetail>,
    pub mem: Option<MemDetail>,
    /// Real filesystems (as the Dashboard lists them), largest first is
    /// left to the page: in `df` order.
    pub filesystems: Vec<Filesystem>,
    /// Whole physical disks (no partitions, loop, RAM, device-mapper or
    /// RAID devices).
    pub block_devices: Vec<BlockDevice>,
    pub interfaces: Vec<NetInterface>,
    pub system: SystemInfo,
    pub docker: DockerState,
    pub logins: Logins,
}

/// CPU figures over the one-second window.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuDetail {
    /// From `/proc/cpuinfo`.
    pub model: Option<String>,
    /// `nproc`, or the number of per-core lines.
    pub cores: Option<u32>,
    /// The whole machine's split.
    pub total: Option<CpuSplit>,
    /// Busy share of each core, 0–100, in core order (empty if unknown).
    pub per_core: Vec<f32>,
    /// The whole machine's cumulative counters at the second reading, for
    /// a share over the whole time between two runs.
    #[serde(default)]
    pub counters: Option<CpuCounters>,
}

/// Shares of CPU time, each 0–100.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuSplit {
    /// Everything but idle and iowait (as the Dashboard's CPU figure).
    pub busy: f32,
    /// User and nice.
    pub user: f32,
    pub system: f32,
    pub iowait: f32,
    /// Hard and soft interrupts.
    pub irq: f32,
    pub steal: f32,
}

/// `/proc/meminfo` figures in KiB.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemDetail {
    pub total_kib: u64,
    /// As the Dashboard computes it (`total − MemAvailable`, or an
    /// estimate without `MemAvailable`).
    pub used_kib: u64,
    pub free_kib: Option<u64>,
    pub available_kib: Option<u64>,
    pub buffers_kib: Option<u64>,
    pub cached_kib: Option<u64>,
    pub shmem_kib: Option<u64>,
    pub slab_kib: Option<u64>,
    pub swap_total_kib: u64,
    pub swap_used_kib: u64,
    pub swap_cached_kib: Option<u64>,
    pub committed_kib: Option<u64>,
    pub commit_limit_kib: Option<u64>,
    pub dirty_kib: Option<u64>,
}

/// One real filesystem, sizes in KiB.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filesystem {
    pub mount: String,
    /// The `df` source, e.g. `/dev/sda1`.
    pub source: String,
    /// From `df -T` where supported, e.g. `ext4`.
    pub fs_type: Option<String>,
    pub total_kib: u64,
    pub used_kib: u64,
    pub avail_kib: u64,
}

/// One whole disk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlockDevice {
    /// Kernel name, e.g. `sda`, `nvme0n1`.
    pub name: String,
    pub model: Option<String>,
    pub rotational: Option<bool>,
    pub removable: Option<bool>,
    pub size_bytes: Option<u64>,
    pub read_bps: Option<u64>,
    pub write_bps: Option<u64>,
    /// Share of the window the disk was busy, 0–100.
    pub busy_percent: Option<f32>,
    /// Mean time per completed I/O in the window, in milliseconds (`None`
    /// when no I/O completed).
    pub latency_ms: Option<f32>,
}

/// One network interface.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetInterface {
    pub name: String,
    /// `/sys/class/net/*/operstate`: `up`, `down`, `unknown`, ...
    pub state: Option<String>,
    pub mac: Option<String>,
    /// `inet`/`inet6` addresses with their prefix, e.g. `10.0.0.5/24`.
    pub addresses: Vec<String>,
    pub rx_bps: Option<u64>,
    pub tx_bps: Option<u64>,
    /// Backed by a device (`/sys/class/net/*/device`): a real network card,
    /// a virtio one in a VM, Wi-Fi.
    #[serde(default)]
    pub physical: bool,
    /// Enslaved to another interface (a bond, a bridge): its traffic also
    /// shows on that one.
    #[serde(default)]
    pub has_master: bool,
}

/// System information.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemInfo {
    pub hostname: Option<String>,
    /// `/etc/os-release` `PRETTY_NAME`.
    pub os_pretty: Option<String>,
    /// `uname -sr`.
    pub kernel: Option<String>,
    /// `uname -m`.
    pub arch: Option<String>,
    pub uptime_secs: Option<u64>,
    pub load: Option<[f32; 3]>,
    /// `systemd-detect-virt` (e.g. `kvm`, `docker`); `None` on bare
    /// metal or without systemd.
    pub virtualization: Option<String>,
}

/// Recent logins from `last`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Logins {
    /// The section was never printed (the output was cut off).
    #[default]
    Missing,
    /// No `last` command on the host.
    NoCommand,
    /// `last` could not read the login records (no wtmp, no permission).
    Unreadable,
    /// The logins listed, newest first (empty when none).
    Records(Vec<Login>),
}

/// One login. Shown, never logged, and kept only in the latest detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub user: String,
    pub tty: Option<String>,
    /// The remote address or name; `None` for a local login.
    pub from: Option<String>,
    /// The login time as `last` printed it.
    pub when: String,
    /// The login time in Unix seconds, when `last` printed an ISO time.
    pub at_secs: Option<i64>,
    pub still_logged_in: bool,
}

impl HostDetail {
    /// Whether the command found anything (a Linux shell answered).
    pub fn found_anything(&self) -> bool {
        self.cpu.is_some()
            || self.mem.is_some()
            || self.system.uptime_secs.is_some()
            || self.system.load.is_some()
    }

    /// The whole-host figures to record in the history. Network figures
    /// leave out loopback and container/bridge interfaces (their traffic
    /// is counted on the real interface too).
    pub fn history_point(&self, at_ms: i64) -> HistoryPoint {
        let (disk_used, disk_total) =
            disk_totals(self.filesystems.iter().map(|f| (f.used_kib, f.total_kib)));
        let any_physical = self.interfaces.iter().any(|i| i.physical);
        let real = || {
            self.interfaces
                .iter()
                .filter(move |i| counts_as_traffic(i, any_physical))
        };
        HistoryPoint {
            at_ms,
            cpu: self.cpu.as_ref().and_then(|c| c.total).map(|t| t.busy),
            mem_used_kib: self.mem.as_ref().map(|m| m.used_kib),
            mem_total_kib: self.mem.as_ref().map(|m| m.total_kib),
            disk_used_kib: disk_used,
            disk_total_kib: disk_total,
            net_in_bps: sum_some(real().map(|i| i.rx_bps)),
            net_out_bps: sum_some(real().map(|i| i.tx_bps)),
            disk_read_bps: sum_some(self.block_devices.iter().map(|d| d.read_bps)),
            disk_write_bps: sum_some(self.block_devices.iter().map(|d| d.write_bps)),
        }
        .sanitized()
    }
}

impl ProbeResult {
    /// The whole-host figures of a Dashboard probe to record in the
    /// history: CPU, memory and the disk total; no throughput.
    pub fn history_point(&self, at_ms: i64) -> HistoryPoint {
        let (disk_used, disk_total) =
            disk_totals(self.disks.iter().map(|d| (d.used_kib, d.total_kib)));
        HistoryPoint {
            at_ms,
            cpu: self.cpu_percent,
            mem_used_kib: self.mem.map(|m| m.used_kib),
            mem_total_kib: self.mem.map(|m| m.total_kib),
            disk_used_kib: disk_used,
            disk_total_kib: disk_total,
            ..HistoryPoint::default()
        }
        .sanitized()
    }
}

/// The saturating sum of the values present, none if none is.
fn sum_some(values: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    values.flatten().fold(None, |acc: Option<u64>, v| {
        Some(acc.unwrap_or(0).saturating_add(v))
    })
}

/// Summed used and total sizes (the Dashboard's disk total), none when
/// the total is zero.
fn disk_totals(disks: impl Iterator<Item = (u64, u64)>) -> (Option<u64>, Option<u64>) {
    let (used, total) = disks.fold((0u64, 0u64), |(u, t), (du, dt)| {
        (u.saturating_add(du), t.saturating_add(dt))
    });
    if total > 0 {
        (Some(used), Some(total))
    } else {
        (None, None)
    }
}

/// Whether an interface's traffic counts towards the host's total.
///
/// Where the host has interfaces backed by a device, only those count:
/// bridges, bonds, VLANs, veths and tunnels carry traffic that also
/// crosses a device. An enslaved device (a bond's or a bridge's port)
/// counts, as its master is virtual and never counted, so a bonded host's
/// traffic is the sum of its ports. Without any device-backed interface
/// (a container, a host where `/sys` is not readable), every interface
/// but loopback, enslaved ones and well-known virtual ones counts.
fn counts_as_traffic(i: &NetInterface, any_physical: bool) -> bool {
    const VIRTUAL: &[&str] = &[
        "veth", "docker", "br-", "virbr", "vnet", "cni", "flannel", "cali", "tap",
    ];
    if any_physical {
        return i.physical;
    }
    i.name != "lo" && !i.has_master && !VIRTUAL.iter().any(|p| i.name.starts_with(p))
}

const SECTIONS: &[&str] = &[
    "t1", "cpu1", "disk1", "net1", "t2", "cpu2", "disk2", "net2", "nproc", "cpuinfo", "meminfo",
    "df", "block", "ifaces", "ifkind", "addr", "hostname", "osrel", "os", "arch", "load", "virt",
    "docker", "logins", "end",
];

/// Splits the output at its `@@name` markers. A section printed twice
/// keeps only its last copy (a failed attempt is followed by a retry).
fn sections(output: &str) -> Vec<(&str, Vec<&str>)> {
    let mut out: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(name) = line.trim().strip_prefix("@@")
            && SECTIONS.contains(&name)
        {
            out.retain(|(n, _)| *n != name);
            out.push((name, Vec::new()));
            continue;
        }
        if let Some((_, lines)) = out.last_mut() {
            lines.push(line);
        }
    }
    out
}

/// Longest text kept from any single field the host prints.
const MAX_TEXT: usize = 200;

fn text(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut end = s.len().min(MAX_TEXT);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    Some(s[..end].chars().filter(|c| !c.is_control()).collect())
}

/// Parses the output of [`DETAIL_COMMAND`]. Never fails; a truncated
/// output yields what was printed before it was cut off.
pub fn parse_detail(output: &str) -> HostDetail {
    let sections = sections(output);
    let get = |name: &str| -> &[&str] {
        sections
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(&[][..], |(_, l)| l.as_slice())
    };
    let dt = interval_secs(get("t1"), get("t2"));
    let system = SystemInfo {
        hostname: first_line(get("hostname")).and_then(text),
        os_pretty: parse_os_release(get("osrel")),
        kernel: first_line(get("os")).and_then(text),
        arch: first_line(get("arch")).and_then(text),
        uptime_secs: parse_uptime(get("t2")).or_else(|| parse_uptime(get("t1"))),
        load: parse_load(get("load")),
        virtualization: first_line(get("virt"))
            .filter(|v| *v != "none")
            .and_then(text),
    };
    let docker = if sections.iter().any(|(n, _)| *n == "docker") {
        parse_docker(get("docker"))
    } else {
        DockerState::Absent
    };
    let logins = if sections.iter().any(|(n, _)| *n == "logins") {
        parse_logins(get("logins"))
    } else {
        Logins::Missing
    };
    HostDetail {
        cpu: parse_cpu(get("cpu1"), get("cpu2"), get("nproc"), get("cpuinfo")),
        mem: parse_meminfo(get("meminfo")),
        filesystems: parse_filesystems(get("df")),
        block_devices: parse_block(get("block"), get("disk1"), get("disk2"), dt),
        interfaces: parse_interfaces(
            get("net1"),
            get("net2"),
            get("ifaces"),
            get("ifkind"),
            get("addr"),
            dt,
        ),
        system,
        docker,
        logins,
    }
}

/// Seconds between the two readings, from `/proc/uptime`; one second when
/// unknown or implausible.
fn interval_secs(t1: &[&str], t2: &[&str]) -> f64 {
    let read = |lines: &[&str]| -> Option<f64> {
        let v: f64 = first_line(lines)?.split_whitespace().next()?.parse().ok()?;
        v.is_finite().then_some(v)
    };
    match (read(t1), read(t2)) {
        (Some(a), Some(b)) if b - a >= 0.2 && b - a <= 30.0 => b - a,
        _ => 1.0,
    }
}

/// A finite share of `part` in `whole`, clamped to 0–100.
fn share(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        return 0.0;
    }
    let v = (100.0 * part as f64 / whole as f64) as f32;
    if v.is_finite() {
        v.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// A finite per-second rate of `delta` over `secs`.
fn rate(delta: u64, secs: f64) -> u64 {
    let v = delta as f64 / secs;
    // `as` saturates for large values; NaN is excluded by the check.
    if v.is_finite() && v >= 0.0 {
        v as u64
    } else {
        0
    }
}

/// One `cpu`/`cpuN` line: (core index or `None` for the total, counters
/// user nice system idle iowait irq softirq steal).
fn cpu_line(line: &str) -> Option<(Option<u32>, [u64; 8])> {
    let mut fields = line.split_whitespace();
    let name = fields.next()?.strip_prefix("cpu")?;
    let core = if name.is_empty() {
        None
    } else {
        Some(name.parse().ok()?)
    };
    let values: Vec<u64> = fields.take(8).map_while(|f| f.parse().ok()).collect();
    if values.len() < 4 {
        return None;
    }
    let mut out = [0u64; 8];
    out[..values.len()].copy_from_slice(&values);
    Some((core, out))
}

/// The split between two readings of one CPU line.
fn cpu_split(a: &[u64; 8], b: &[u64; 8]) -> Option<CpuSplit> {
    let mut d = [0u64; 8];
    for i in 0..8 {
        d[i] = b[i].checked_sub(a[i])?;
    }
    let total = d.iter().try_fold(0u64, |acc, &v| acc.checked_add(v))?;
    if total == 0 {
        return None;
    }
    let idle = d[3].saturating_add(d[4]);
    Some(CpuSplit {
        busy: share(total.saturating_sub(idle), total),
        user: share(d[0].saturating_add(d[1]), total),
        system: share(d[2], total),
        iowait: share(d[4], total),
        irq: share(d[5].saturating_add(d[6]), total),
        steal: share(d[7], total),
    })
}

fn parse_cpu(
    first: &[&str],
    second: &[&str],
    nproc: &[&str],
    cpuinfo: &[&str],
) -> Option<CpuDetail> {
    let read = |lines: &[&str]| -> Vec<(Option<u32>, [u64; 8])> {
        lines.iter().filter_map(|l| cpu_line(l)).collect()
    };
    let (a, b) = (read(first), read(second));
    let find = |list: &[(Option<u32>, [u64; 8])], core: Option<u32>| {
        list.iter().find(|(c, _)| *c == core).map(|(_, v)| *v)
    };
    let total = find(&a, None)
        .zip(find(&b, None))
        .and_then(|(x, y)| cpu_split(&x, &y));
    let mut cores: Vec<u32> = a.iter().filter_map(|(c, _)| *c).collect();
    cores.sort_unstable();
    cores.dedup();
    // Bounded: no host has more cores than this, garbage might claim so.
    cores.truncate(4096);
    let per_core: Vec<f32> = cores
        .iter()
        .map_while(|&c| {
            let (x, y) = find(&a, Some(c)).zip(find(&b, Some(c)))?;
            cpu_split(&x, &y).map(|s| s.busy)
        })
        .collect();
    let per_core = if per_core.len() == cores.len() {
        per_core
    } else {
        Vec::new()
    };
    let count = first_line(nproc)
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| *n > 0)
        .or_else(|| u32::try_from(cores.len()).ok().filter(|n| *n > 0));
    let model = ["model name", "cpu model", "Model", "Hardware"]
        .iter()
        .find_map(|key| {
            cpuinfo.iter().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.trim() == *key).then(|| text(v)).flatten()
            })
        });
    if total.is_none() && per_core.is_empty() && count.is_none() && model.is_none() {
        return None;
    }
    let counters = find(&b, None).and_then(|v| {
        Some(CpuCounters {
            total: v.iter().try_fold(0u64, |acc, &x| acc.checked_add(x))?,
            idle: v[3].checked_add(v[4])?,
        })
    });
    Some(CpuDetail {
        model,
        cores: count,
        total,
        per_core,
        counters,
    })
}

fn parse_meminfo(lines: &[&str]) -> Option<MemDetail> {
    let base = parse_mem(lines)?;
    let field = |key: &str| -> Option<u64> {
        lines.iter().find_map(|line| {
            let (name, rest) = line.split_once(':')?;
            (name.trim() == key)
                .then(|| rest.split_whitespace().next()?.parse().ok())
                .flatten()
        })
    };
    Some(MemDetail {
        total_kib: base.total_kib,
        used_kib: base.used_kib,
        free_kib: field("MemFree"),
        available_kib: field("MemAvailable"),
        buffers_kib: field("Buffers"),
        cached_kib: field("Cached"),
        shmem_kib: field("Shmem"),
        slab_kib: field("Slab"),
        swap_total_kib: base.swap_total_kib,
        swap_used_kib: base.swap_used_kib,
        swap_cached_kib: field("SwapCached"),
        committed_kib: field("Committed_AS"),
        commit_limit_kib: field("CommitLimit"),
        dirty_kib: field("Dirty"),
    })
}

/// `df -P -k -T` (or `df -P -k` where `-T` is not supported), filtered
/// by the Dashboard's own rule, so the history's disk total is the same
/// from the probe and from the detail.
fn parse_filesystems(lines: &[&str]) -> Vec<Filesystem> {
    real_filesystems(lines)
        .into_iter()
        .take(4096)
        .filter_map(|(row, fs_type)| {
            Some(Filesystem {
                mount: text(row.mount)?,
                source: text(&row.source)?,
                fs_type: fs_type.as_deref().and_then(text),
                total_kib: row.total_kib,
                used_kib: row.used_kib,
                avail_kib: row.avail_kib,
            })
        })
        .collect()
}

/// One `/proc/diskstats` line: name and the counters used (reads,
/// sectors read, ms reading, writes, sectors written, ms writing, ms
/// doing I/O).
fn diskstats_line(line: &str) -> Option<(&str, [u64; 7])> {
    let f: Vec<&str> = line.split_whitespace().collect();
    if f.len() < 14 {
        return None;
    }
    f[0].parse::<u64>().ok()?;
    f[1].parse::<u64>().ok()?;
    let n = |i: usize| f[i].parse::<u64>().ok();
    Some((f[2], [n(3)?, n(5)?, n(6)?, n(7)?, n(9)?, n(10)?, n(12)?]))
}

/// Names never shown as physical disks.
fn virtual_disk(name: &str) -> bool {
    const SKIP: &[&str] = &["loop", "ram", "zram", "dm-", "md", "sr", "fd", "nbd"];
    if SKIP.iter().any(|p| name.starts_with(p)) {
        return true;
    }
    // An eMMC's boot and RPMB areas are parts of the same chip.
    if let Some(rest) = name.strip_prefix("mmcblk")
        && (rest.contains("boot") || rest.ends_with("rpmb"))
    {
        return true;
    }
    // nvme0c0n1: one controller's path to a multipath namespace (nvme0n1).
    name.strip_prefix("nvme")
        .and_then(|rest| rest.split_once('c'))
        .is_some_and(|(_, after)| after.contains('n'))
}

/// Whether a `/proc/diskstats` name is a whole disk (used when
/// `/sys/block` is not readable, as in some containers).
fn whole_disk(name: &str) -> bool {
    let ends_digit = name.ends_with(|c: char| c.is_ascii_digit());
    if let Some(rest) = name.strip_prefix("nvme") {
        // nvme0n1, not nvme0n1p1.
        return !rest.contains('p') && rest.contains('n');
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        return !rest.contains('p');
    }
    ["sd", "vd", "xvd", "hd"]
        .iter()
        .any(|p| name.starts_with(p) && name.len() > p.len())
        && !ends_digit
}

fn parse_block(block: &[&str], disk1: &[&str], disk2: &[&str], dt: f64) -> Vec<BlockDevice> {
    let stats = |lines: &[&str]| -> Vec<(String, [u64; 7])> {
        lines
            .iter()
            .filter_map(|l| diskstats_line(l))
            .map(|(n, v)| (n.to_owned(), v))
            .collect()
    };
    let (s1, s2) = (stats(disk1), stats(disk2));
    let mut devices: Vec<BlockDevice> = block
        .iter()
        .filter_map(|line| {
            let mut f = line.splitn(5, '|');
            let name = text(f.next()?)?;
            if virtual_disk(&name) || name.contains(char::is_whitespace) {
                return None;
            }
            let size = f.next().and_then(|s| s.trim().parse::<u64>().ok());
            let flag = |s: Option<&str>| match s.map(str::trim) {
                Some("1") => Some(true),
                Some("0") => Some(false),
                _ => None,
            };
            Some(BlockDevice {
                name,
                size_bytes: size.map(|s| s.saturating_mul(512)),
                rotational: flag(f.next()),
                removable: flag(f.next()),
                model: f.next().and_then(text),
                ..BlockDevice::default()
            })
        })
        .filter(|d| d.size_bytes != Some(0))
        .collect();
    if devices.is_empty() {
        devices = s1
            .iter()
            .filter(|(n, _)| whole_disk(n) && !virtual_disk(n))
            .filter_map(|(n, _)| {
                Some(BlockDevice {
                    name: text(n)?,
                    ..BlockDevice::default()
                })
            })
            .collect();
    }
    devices.truncate(256);
    for d in &mut devices {
        let name = d.name.clone();
        let find = |list: &[(String, [u64; 7])]| list.iter().find(|(n, _)| *n == name).map(|x| x.1);
        let (Some(a), Some(b)) = (find(&s1), find(&s2)) else {
            continue;
        };
        let delta = |i: usize| b[i].checked_sub(a[i]);
        if let (Some(sr), Some(sw)) = (delta(1), delta(4)) {
            d.read_bps = Some(rate(sr.saturating_mul(512), dt));
            d.write_bps = Some(rate(sw.saturating_mul(512), dt));
        }
        if let Some(io_ms) = delta(6) {
            let window_ms = (dt * 1000.0).max(1.0);
            let busy = (io_ms as f64 / window_ms * 100.0) as f32;
            d.busy_percent = busy.is_finite().then(|| busy.clamp(0.0, 100.0));
        }
        if let (Some(r), Some(rm), Some(w), Some(wm)) = (delta(0), delta(2), delta(3), delta(5)) {
            let ios = r.saturating_add(w);
            if ios > 0 {
                let lat = (rm.saturating_add(wm) as f64 / ios as f64) as f32;
                d.latency_ms = lat.is_finite().then_some(lat);
            }
        }
    }
    devices
}

/// `/proc/net/dev` lines: name, received bytes, sent bytes.
fn netdev(lines: &[&str]) -> Vec<(String, u64, u64)> {
    lines
        .iter()
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let name = name.trim();
            if name.is_empty() || name.contains(char::is_whitespace) || name.contains('|') {
                return None;
            }
            let f: Vec<u64> = rest
                .split_whitespace()
                .map_while(|v| v.parse().ok())
                .collect();
            if f.len() < 9 {
                return None;
            }
            Some((name.to_owned(), f[0], f[8]))
        })
        .collect()
}

fn parse_interfaces(
    net1: &[&str],
    net2: &[&str],
    ifaces: &[&str],
    ifkind: &[&str],
    addr: &[&str],
    dt: f64,
) -> Vec<NetInterface> {
    let (n1, n2) = (netdev(net1), netdev(net2));
    let mut out: Vec<NetInterface> = Vec::new();
    fn entry<'a>(out: &'a mut Vec<NetInterface>, name: &str) -> Option<&'a mut NetInterface> {
        if let Some(i) = out.iter().position(|i| i.name == name) {
            return Some(&mut out[i]);
        }
        if out.len() >= 256 {
            return None;
        }
        out.push(NetInterface {
            name: text(name)?,
            ..NetInterface::default()
        });
        out.last_mut()
    }
    for (name, rx1, tx1) in &n1 {
        let Some(i) = entry(&mut out, name) else {
            continue;
        };
        if let Some((_, rx2, tx2)) = n2.iter().find(|(n, _, _)| n == name) {
            i.rx_bps = rx2.checked_sub(*rx1).map(|d| rate(d, dt));
            i.tx_bps = tx2.checked_sub(*tx1).map(|d| rate(d, dt));
        }
    }
    // `/sys/class/net/<name>/<file>` paths: `grep -H` lines carry
    // `:<value>` after the path; `ls -d` lines are the path alone.
    let sys_path = |line: &str| -> Option<(String, String, Option<String>)> {
        let rest = line.trim().strip_prefix("/sys/class/net/")?;
        let (name, rest) = rest.split_once('/')?;
        let (file, value) = match rest.split_once(':') {
            Some((f, v)) => (f, Some(v)),
            None => (rest, None),
        };
        if name.is_empty() || name.contains(char::is_whitespace) {
            return None;
        }
        Some((name.to_owned(), file.to_owned(), value.and_then(text)))
    };
    for line in ifaces {
        let Some((name, file, value)) = sys_path(line) else {
            continue;
        };
        let Some(i) = entry(&mut out, &name) else {
            continue;
        };
        match file.as_str() {
            "operstate" => i.state = value,
            "address" => i.mac = value,
            _ => {}
        }
    }
    for line in ifkind {
        let Some((name, file, None)) = sys_path(line) else {
            continue;
        };
        let Some(i) = entry(&mut out, &name) else {
            continue;
        };
        match file.as_str() {
            "device" => i.physical = true,
            "master" => i.has_master = true,
            _ => {}
        }
    }
    for line in addr {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() < 4 || !matches!(t[2], "inet" | "inet6") {
            continue;
        }
        let name = t[1].trim_end_matches(':');
        let name = name.split('@').next().unwrap_or(name);
        let Some(i) = entry(&mut out, name) else {
            continue;
        };
        if let Some(a) = text(t[3])
            && !i.addresses.contains(&a)
            && i.addresses.len() < 32
        {
            i.addresses.push(a);
        }
    }
    out
}

/// `PRETTY_NAME="Ubuntu 24.04.1 LTS"`.
pub(crate) fn parse_os_release(lines: &[&str]) -> Option<String> {
    lines.iter().find_map(|l| {
        let v = l.trim().strip_prefix("PRETTY_NAME=")?;
        let v = v.trim();
        let v = v
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(v);
        text(v)
    })
}

/// BusyBox `last`'s header, `USER  TTY  HOST  LOGIN  TIME` (a user
/// really named `user` is a login).
fn is_busybox_header(line: &str) -> bool {
    let mut t = line.split_whitespace();
    t.next().is_some_and(|w| w.eq_ignore_ascii_case("user"))
        && t.next().is_some_and(|w| w.eq_ignore_ascii_case("tty"))
}

const WEEKDAYS: &[&str] = &["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Most login records kept.
const MAX_LOGINS: usize = 20;

fn parse_logins(lines: &[&str]) -> Logins {
    if first_line(lines) == Some("absent") {
        return Logins::NoCommand;
    }
    let mut records = Vec::new();
    let mut unreadable = false;
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("wtmp begins")
            || lower.starts_with("btmp begins")
            || lower.starts_with("wtmpdb begins")
            || is_busybox_header(line)
        {
            continue;
        }
        if lower.contains("cannot open")
            || lower.contains("permission denied")
            || lower.contains("no such file")
        {
            unreadable = true;
            continue;
        }
        if records.len() < MAX_LOGINS
            && let Some(r) = login_line(line)
        {
            records.push(r);
        }
    }
    if records.is_empty() && unreadable {
        Logins::Unreadable
    } else {
        Logins::Records(records)
    }
}

/// One `last` line: `user tty [from] time ...`, with an ISO time
/// (`--time-format iso`) or a `Wed Dec  2 10:01` style time.
fn login_line(line: &str) -> Option<Login> {
    let t: Vec<&str> = line.split_whitespace().collect();
    let user = *t.first()?;
    if matches!(user, "reboot" | "shutdown" | "runlevel") {
        return None;
    }
    let time_at = (1..t.len()).find(|&i| iso_secs(t[i]).is_some() || WEEKDAYS.contains(&t[i]))?;
    let iso = iso_secs(t[time_at]);
    let when = match iso {
        Some(_) => t[time_at].to_owned(),
        None => t[time_at..(time_at + 4).min(t.len())].join(" "),
    };
    let tty = (time_at >= 2).then(|| t[1]).and_then(text);
    let from = (time_at >= 3)
        .then(|| t[2..time_at].join(" "))
        .and_then(|f| text(&f));
    Some(Login {
        user: text(user)?,
        tty,
        from,
        when: text(&when)?,
        at_secs: iso,
        still_logged_in: line.contains("still logged in"),
    })
}

/// Unix seconds of an ISO 8601 time such as `2026-12-02T10:01:12+00:00`
/// (also `Z`, `+0100`, and a fraction after the seconds).
fn iso_secs(s: &str) -> Option<i64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.splitn(3, '-');
    let (y, m, day): (i64, i64, i64) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    if date.len() != 10 || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    if !(1970..=9999).contains(&y) {
        return None;
    }
    let split = time.find(['Z', '+', '-'])?;
    let (clock, zone) = time.split_at(split);
    let clock = clock.split(['.', ',']).next()?;
    let mut c = clock.splitn(3, ':');
    let (hh, mm, ss): (i64, i64, i64) = (
        c.next()?.parse().ok()?,
        c.next()?.parse().ok()?,
        c.next().unwrap_or("0").parse().ok()?,
    );
    if hh > 23 || mm > 59 || ss > 60 || hh < 0 || mm < 0 || ss < 0 {
        return None;
    }
    let offset = if zone == "Z" {
        0
    } else {
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let digits: String = zone[1..].chars().filter(|c| *c != ':').collect();
        if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let oh: i64 = digits[..2].parse().ok()?;
        let om: i64 = digits[2..].parse().ok()?;
        sign * (oh * 3600 + om * 60)
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss - offset)
}
