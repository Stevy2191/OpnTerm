// SPDX-License-Identifier: GPL-3.0-or-later
//! The status bar's host figures: parsing and the CPU share between runs.

use opnterm_metrics::{BAR_EVERY_MS, BarPoller, BarStats, RootDisk, parse_bar};

const LINUX: &str = "@@cpu
cpu  1000 0 500 8000 500 0 0 0 0 0
@@mem
MemTotal:       16000000 kB
MemFree:         2000000 kB
MemAvailable:   10000000 kB
Buffers:          500000 kB
Cached:          3000000 kB
@@root
Filesystem     1024-blocks     Used Available Capacity Mounted on
/dev/sda2         102400000 60000000  37000000      62% /
@@end
";

#[test]
fn reads_cpu_memory_and_root() {
    let s = parse_bar(LINUX);
    let cpu = s.cpu.expect("cpu");
    assert_eq!((cpu.total, cpu.idle), (10000, 8500));
    let mem = s.mem.expect("mem");
    assert_eq!(mem.total_kib, 16_000_000);
    assert_eq!(mem.used_kib, 6_000_000);
    assert_eq!(
        s.root,
        Some(RootDisk {
            total_kib: 102_400_000,
            used_kib: 60_000_000,
            avail_kib: 37_000_000,
        })
    );
    assert!(s.found_anything());
}

#[test]
fn cpu_share_needs_two_runs() {
    let first = parse_bar(LINUX);
    let stats = BarStats::new(None, &first);
    assert_eq!(stats.cpu_percent, None);
    assert!(stats.has_cpu);
    assert_eq!(stats.mem_percent.map(f32::round), Some(38.0));
    // df's Use%: used / (used + available).
    let root = stats.root_percent.expect("root");
    assert!((root - 61.86).abs() < 0.01, "{root}");
    assert_eq!(stats.root_avail_kib, Some(37_000_000));

    // 1000 more jiffies, 250 of them idle: 75 % busy.
    let second = parse_bar(&LINUX.replace("cpu  1000 0 500 8000 500", "cpu  1500 0 750 8200 550"));
    let stats = BarStats::new(Some(&first), &second);
    assert_eq!(stats.cpu_percent, Some(75.0));
}

#[test]
fn counters_going_backwards_give_no_cpu() {
    let first = parse_bar(LINUX);
    let rebooted = parse_bar(&LINUX.replace("cpu  1000 0 500 8000 500", "cpu  10 0 5 80 5"));
    assert_eq!(BarStats::new(Some(&first), &rebooted).cpu_percent, None);
}

#[test]
fn root_in_a_container_is_an_overlay() {
    let s = parse_bar(
        "@@cpu\n@@mem\n@@root\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
         overlay 1000 250 750 25% /\n@@end\n",
    );
    assert_eq!(s.root.and_then(|r| r.used_percent()), Some(25.0));
}

#[test]
fn macos_has_only_the_disk() {
    let s = parse_bar(
        "@@cpu\n@@mem\n@@root\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
         /dev/disk3s1s1 488245288 10000000 300000000 4% /\n@@end\n",
    );
    assert!(s.cpu.is_none() && s.mem.is_none());
    assert!(s.root.is_some());
    assert!(!BarStats::new(None, &s).has_cpu);
}

#[test]
fn macos_shows_the_data_volume() {
    let s = parse_bar(
        "@@cpu\n@@mem\n@@root\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
         /dev/disk3s5 1000 600 400 60% /System/Volumes/Data\n@@end\n",
    );
    assert_eq!(s.root.and_then(|r| r.used_percent()), Some(60.0));
}

#[test]
fn a_router_cli_gives_nothing() {
    let s = parse_bar("\n% Invalid input detected at '^' marker.\n\nrouter#\n");
    assert!(!s.found_anything());
}

#[test]
fn a_banner_before_the_markers_is_ignored() {
    let s = parse_bar(&format!("cpu 1 2 3 4\nWelcome!\r\n{LINUX}"));
    assert_eq!(s.cpu.map(|c| c.total), Some(10000));
}

#[test]
fn the_poller_keeps_the_pace_and_the_label() {
    let mut p = BarPoller::default();
    assert!(p.start(0));
    // One run at a time.
    assert!(!p.start(10));
    p.done(100, Ok(LINUX));
    assert_eq!(
        p.shown().and_then(|s| s.label()).as_deref(),
        Some("CPU \u{2013}  MEM 38%  Disk / 62%")
    );
    // Not again before 3 s.
    assert!(!p.start(100 + BAR_EVERY_MS - 1));
    assert!(p.start(100 + BAR_EVERY_MS));
    let busier = LINUX.replace("cpu  1000 0 500 8000 500", "cpu  1500 0 750 8200 550");
    p.done(200 + BAR_EVERY_MS, Ok(&busier));
    assert_eq!(
        p.shown().and_then(|s| s.label()).as_deref(),
        Some("CPU 75%  MEM 38%  Disk / 62%")
    );
}

#[test]
fn the_poller_gives_up_after_three_failures_or_nothing_to_show() {
    let mut p = BarPoller::default();
    for i in 0..3 {
        assert!(p.start(i * 10_000));
        p.done(i * 10_000, Err(()));
    }
    assert!(p.gave_up());
    assert!(!p.start(100_000));

    let mut p = BarPoller::default();
    assert!(p.start(0));
    p.done(0, Ok("% Unknown command\n"));
    assert!(p.gave_up());
    assert_eq!(p.shown(), None);
}
