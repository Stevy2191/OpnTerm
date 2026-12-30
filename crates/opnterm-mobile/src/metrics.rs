// SPDX-License-Identifier: GPL-3.0-or-later
//! Host Metrics on the phone (#109): one host's CPU, load, memory and
//! swap, disks, network interfaces, uptime, OS and logins, read live by
//! running the desktop's detail command ([`DETAIL_COMMAND`]) over a command
//! connection ([`Core::open_tmux`] opens one, directly or through the
//! server, whichever the host is set to), and the history its server
//! stored when the server monitors the host. Read the same way as the
//! desktop's Metrics page (`opnterm_metrics::detail`,
//! `opnterm_state::metrics_page`). Blocking: call them off the main
//! thread.

use std::sync::Arc;

use opnterm_metrics::api::MetricsHistory;
use opnterm_metrics::{
    DETAIL_COMMAND, HistoryPoint, HostDetail, MetricsIssue, no_figures, parse_detail,
};
use opnterm_state::dashboard::uptime_text;
use opnterm_state::metrics_page::{LoginsView, logins_view, rate_text, server_points, size_text};
use opnterm_state::now_ms;

use crate::core::{Core, parse_id};
use crate::error::MobileError;
use crate::session::Session;

/// How far back the stored history goes on the phone: a day.
pub const HISTORY_SPAN_MS: i64 = 24 * 60 * 60 * 1000;

/// One point of a graph: when, and the figures known then.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MetricsPoint {
    pub at_ms: i64,
    /// Busy CPU, 0 to 100.
    pub cpu: Option<f32>,
    /// Memory used, 0 to 100.
    pub mem: Option<f32>,
    /// Disk used over every filesystem, 0 to 100.
    pub disk: Option<f32>,
    /// Network throughput, bytes per second.
    pub net_in_bps: Option<u64>,
    pub net_out_bps: Option<u64>,
}

/// One filesystem: where, and how full.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MetricsDisk {
    pub mount: String,
    /// "12.3 GiB of 50.0 GiB".
    pub text: String,
    /// Used, 0 to 100.
    pub used: f32,
}

/// One network interface.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MetricsInterface {
    pub name: String,
    /// "up", "down", where known.
    pub state: Option<String>,
    pub addresses: Vec<String>,
    /// "In 1.2 MiB/s, out 40 KiB/s", where measured.
    pub rates: Option<String>,
}

/// One login record, as `last` gave it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MetricsLogin {
    pub user: String,
    pub from: Option<String>,
    /// When, as `last` wrote it.
    pub when_text: String,
    pub still_logged_in: bool,
}

/// What one read of a host found.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostMetricsInfo {
    /// Something was read (CPU, memory, uptime or load): a switch or a
    /// host that refuses the command gives nothing.
    pub found_anything: bool,
    /// Why nothing was read, when nothing was.
    pub no_metrics: Option<String>,
    pub cpu: Option<f32>,
    pub cores: Option<u32>,
    pub cpu_model: Option<String>,
    /// "0.52  0.61  0.70".
    pub load: Option<String>,
    /// "3.1 GiB of 7.8 GiB".
    pub memory: Option<String>,
    pub memory_used: Option<f32>,
    /// "0 B of 2.0 GiB"; none without swap.
    pub swap: Option<String>,
    pub swap_used: Option<f32>,
    pub disks: Vec<MetricsDisk>,
    pub interfaces: Vec<MetricsInterface>,
    /// "3 d 4 h".
    pub uptime: Option<String>,
    /// "Ubuntu 24.04.1 LTS".
    pub os: Option<String>,
    /// "6.8.0-45-generic (x86_64)".
    pub kernel: Option<String>,
    pub hostname: Option<String>,
    /// Newest first.
    pub logins: Vec<MetricsLogin>,
    /// Why there are no login rows.
    pub logins_note: Option<String>,
    /// This read as a graph point.
    pub point: MetricsPoint,
}

fn percent(used: u64, total: u64) -> Option<f32> {
    (total > 0).then(|| (used as f64 * 100.0 / total as f64).clamp(0.0, 100.0) as f32)
}

fn of_text(used_kib: u64, total_kib: u64) -> String {
    format!(
        "{} of {}",
        size_text(used_kib.saturating_mul(1024)),
        size_text(total_kib.saturating_mul(1024))
    )
}

/// A history point as a graph point.
pub(crate) fn point(p: &HistoryPoint) -> MetricsPoint {
    let pair = |u: Option<u64>, t: Option<u64>| u.zip(t).and_then(|(u, t)| percent(u, t));
    MetricsPoint {
        at_ms: p.at_ms,
        cpu: p.cpu,
        mem: pair(p.mem_used_kib, p.mem_total_kib),
        disk: pair(p.disk_used_kib, p.disk_total_kib),
        net_in_bps: p.net_in_bps,
        net_out_bps: p.net_out_bps,
    }
}

/// What the screen shows of `d`, read at `at_ms`.
pub(crate) fn info(d: &HostDetail, at_ms: i64) -> HostMetricsInfo {
    let mem = d.mem.as_ref();
    let (logins, logins_note) = match logins_view(&d.logins) {
        LoginsView::Rows(rows) => (
            rows.into_iter()
                .take(20)
                .map(|l| MetricsLogin {
                    user: l.user,
                    from: l.from,
                    when_text: l.when,
                    still_logged_in: l.still_logged_in,
                })
                .collect(),
            None,
        ),
        LoginsView::Note(n) => (Vec::new(), Some(n.to_string())),
    };
    let mut disks: Vec<MetricsDisk> = d
        .filesystems
        .iter()
        .filter(|f| f.total_kib > 0)
        .map(|f| MetricsDisk {
            mount: f.mount.clone(),
            text: of_text(f.used_kib, f.total_kib),
            used: percent(f.used_kib, f.total_kib).unwrap_or(0.0),
        })
        .collect();
    disks.sort_by(|a, b| a.mount.cmp(&b.mount));
    HostMetricsInfo {
        found_anything: d.found_anything(),
        no_metrics: (!d.found_anything()).then(|| {
            match no_figures(d.system.kernel.as_deref()) {
                MetricsIssue::NotLinux => {
                    "CPU and memory are only read from Linux hosts for now, and this host is not Linux."
                }
                _ => {
                    "This host gives no metrics: its SSH may not open a Unix shell (common on switches and routers), or it refused the command."
                }
            }
            .to_string()
        }),
        cpu: d.cpu.as_ref().and_then(|c| c.total).map(|t| t.busy),
        cores: d.cpu.as_ref().and_then(|c| c.cores),
        cpu_model: d.cpu.as_ref().and_then(|c| c.model.clone()),
        load: d
            .system
            .load
            .map(|[a, b, c]| format!("{a:.2}  {b:.2}  {c:.2}")),
        memory: mem.map(|m| of_text(m.used_kib, m.total_kib)),
        memory_used: mem.and_then(|m| percent(m.used_kib, m.total_kib)),
        swap: mem
            .filter(|m| m.swap_total_kib > 0)
            .map(|m| of_text(m.swap_used_kib, m.swap_total_kib)),
        swap_used: mem.and_then(|m| percent(m.swap_used_kib, m.swap_total_kib)),
        disks,
        interfaces: d
            .interfaces
            .iter()
            .map(|i| MetricsInterface {
                name: i.name.clone(),
                state: i.state.clone(),
                addresses: i.addresses.clone(),
                rates: match (i.rx_bps, i.tx_bps) {
                    (None, None) => None,
                    (rx, tx) => Some(format!(
                        "In {}, out {}",
                        rate_text(rx.unwrap_or(0) as f64),
                        rate_text(tx.unwrap_or(0) as f64)
                    )),
                },
            })
            .collect(),
        uptime: d.system.uptime_secs.map(uptime_text),
        os: d.system.os_pretty.clone(),
        kernel: match (&d.system.kernel, &d.system.arch) {
            (Some(k), Some(a)) => Some(format!("{k} ({a})")),
            (Some(k), None) => Some(k.clone()),
            _ => None,
        },
        hostname: d.system.hostname.clone(),
        logins,
        logins_note,
        point: point(&d.history_point(at_ms)),
    }
}

#[uniffi::export]
impl Core {
    /// Reads `host_id`'s figures now over `session` (a command connection
    /// to it). Takes about a second: the command samples counters twice.
    pub fn host_metrics(
        &self,
        session: Arc<Session>,
        host_id: String,
    ) -> Result<HostMetricsInfo, MobileError> {
        let _ = parse_id(&host_id)?;
        let (out, _) = session.exec(DETAIL_COMMAND)?;
        Ok(info(&parse_detail(&out), now_ms()))
    }

    /// The last day of `host_id`'s figures its server stored, oldest first:
    /// empty when the host is not in a server's workspace, the server is
    /// not signed in, or it does not monitor the host.
    pub fn host_metrics_history(&self, host_id: String) -> Result<Vec<MetricsPoint>, MobileError> {
        let uuid = parse_id(&host_id)?;
        let account = {
            let data = self.data();
            let ws = Self::host_workspace(&data, uuid)?;
            data.account_of(ws)
        };
        let Some(account) = account else {
            return Ok(Vec::new());
        };
        let Some((client, shared)) = self.servers().live_client(account) else {
            return Ok(Vec::new());
        };
        let since = now_ms() - HISTORY_SPAN_MS;
        let history = self
            .runtime
            .block_on(opnterm_sync::hub_work::server_metrics_history(
                &client, &shared, uuid, since,
            ))
            .ok()
            .and_then(|v| serde_json::from_value::<MetricsHistory>(v).ok())
            .unwrap_or_default();
        Ok(server_points(&history.samples).iter().map(point).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_metrics::detail::{
        CpuDetail, CpuSplit, Filesystem, Login, Logins, MemDetail, NetInterface, SystemInfo,
    };

    fn detail() -> HostDetail {
        HostDetail {
            cpu: Some(CpuDetail {
                model: Some("Test CPU".into()),
                cores: Some(4),
                total: Some(CpuSplit {
                    busy: 25.0,
                    ..CpuSplit::default()
                }),
                ..CpuDetail::default()
            }),
            mem: Some(MemDetail {
                total_kib: 8 * 1024 * 1024,
                used_kib: 2 * 1024 * 1024,
                swap_total_kib: 0,
                ..MemDetail::default()
            }),
            filesystems: vec![
                Filesystem {
                    mount: "/var".into(),
                    source: "/dev/sdb1".into(),
                    fs_type: None,
                    total_kib: 100,
                    used_kib: 90,
                    avail_kib: 10,
                },
                Filesystem {
                    mount: "/".into(),
                    source: "/dev/sda1".into(),
                    fs_type: None,
                    total_kib: 1000,
                    used_kib: 500,
                    avail_kib: 500,
                },
            ],
            interfaces: vec![NetInterface {
                name: "eth0".into(),
                state: Some("up".into()),
                addresses: vec!["10.0.0.5/24".into()],
                rx_bps: Some(2048),
                tx_bps: None,
                physical: true,
                ..NetInterface::default()
            }],
            system: SystemInfo {
                os_pretty: Some("Debian GNU/Linux 12".into()),
                kernel: Some("6.1.0".into()),
                arch: Some("x86_64".into()),
                uptime_secs: Some(3 * 86_400 + 4 * 3600),
                load: Some([0.5, 0.25, 0.125]),
                ..SystemInfo::default()
            },
            logins: Logins::Records(vec![Login {
                user: "ops".into(),
                tty: None,
                from: Some("10.0.0.9".into()),
                when: "2026-12-11 09:00".into(),
                at_secs: Some(1),
                still_logged_in: true,
            }]),
            ..HostDetail::default()
        }
    }

    #[test]
    fn a_read_is_shown_in_words_and_figures() {
        let i = info(&detail(), 1_000);
        assert!(i.found_anything);
        assert_eq!(i.no_metrics, None);
        assert_eq!(i.cpu, Some(25.0));
        assert_eq!(i.cores, Some(4));
        assert_eq!(i.load.as_deref(), Some("0.50  0.25  0.12"));
        assert_eq!(i.memory.as_deref(), Some("2.0 GiB of 8.0 GiB"));
        assert_eq!(i.memory_used, Some(25.0));
        // No swap: none shown.
        assert_eq!(i.swap, None);
        // Sorted by mount point.
        let mounts: Vec<&str> = i.disks.iter().map(|d| d.mount.as_str()).collect();
        assert_eq!(mounts, ["/", "/var"]);
        assert_eq!(i.disks[1].used, 90.0);
        assert_eq!(
            i.interfaces[0].rates.as_deref(),
            Some("In 2.0 KiB/s, out 0 B/s")
        );
        assert_eq!(i.uptime.as_deref(), Some("3 d 4 h"));
        assert_eq!(i.kernel.as_deref(), Some("6.1.0 (x86_64)"));
        assert_eq!(i.logins.len(), 1);
        assert_eq!(i.logins_note, None);
        assert_eq!(i.point.at_ms, 1_000);
        assert_eq!(i.point.mem, Some(25.0));
    }

    #[test]
    fn a_mac_is_not_called_a_switch() {
        let mut d = HostDetail::default();
        d.system.kernel = Some("Darwin 24.1.0".into());
        let note = info(&d, 0).no_metrics.unwrap();
        assert!(note.contains("only read from Linux"), "{note}");
    }

    #[test]
    fn a_host_that_gives_nothing_says_so() {
        let i = info(&HostDetail::default(), 0);
        assert!(!i.found_anything);
        assert!(i.no_metrics.unwrap().contains("switches and routers"));
        assert!(i.disks.is_empty());
        assert_eq!(i.logins_note.as_deref(), Some("Not read yet."));
        assert_eq!(i.point.cpu, None);
    }
}
