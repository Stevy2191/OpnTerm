// SPDX-License-Identifier: GPL-3.0-or-later
//! The status bar's host figures as text.

use opnterm_metrics::BarStats;
use opnterm_state::host_stats_label;

fn stats(cpu: Option<f32>, mem: Option<f32>, root: Option<f32>, has_cpu: bool) -> BarStats {
    BarStats {
        cpu_percent: cpu,
        mem_percent: mem,
        root_percent: root,
        root_avail_kib: None,
        has_cpu,
    }
}

#[test]
fn shows_cpu_memory_and_root() {
    assert_eq!(
        host_stats_label(&stats(Some(12.4), Some(40.6), Some(61.2), true)).as_deref(),
        Some("CPU 12%  MEM 41%  Disk / 62%")
    );
}

#[test]
fn cpu_waits_for_the_second_run() {
    assert_eq!(
        host_stats_label(&stats(None, Some(40.0), Some(10.0), true)).as_deref(),
        Some("CPU \u{2013}  MEM 40%  Disk / 10%")
    );
}

#[test]
fn a_host_without_proc_shows_the_disk_only() {
    assert_eq!(
        host_stats_label(&stats(None, None, Some(4.0), false)).as_deref(),
        Some("Disk / 4%")
    );
}

#[test]
fn nothing_to_show() {
    assert_eq!(host_stats_label(&stats(None, None, None, false)), None);
}

#[test]
fn a_nearly_full_disk_never_reads_lower() {
    assert_eq!(
        host_stats_label(&stats(None, None, Some(99.1), false)).as_deref(),
        Some("Disk / 100%")
    );
}
