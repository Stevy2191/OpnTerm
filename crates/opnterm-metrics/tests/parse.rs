// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::HostId;
use opnterm_metrics::{
    ContainerState, Disk, DockerState, HostSample, HostStatus, Mem, PROBE_COMMAND, ProbeResult,
    SampleSource, newer, parse_probe, probe_command,
};

fn fixture(name: &str) -> ProbeResult {
    let path = format!("{}/tests/fixtures/{name}.txt", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    parse_probe(&text)
}

fn disk(mount: &str, total_kib: u64, used_kib: u64) -> Disk {
    Disk {
        fs_type: None,
        mount: mount.into(),
        total_kib,
        used_kib,
    }
}

fn mounts(result: &ProbeResult) -> Vec<&str> {
    result.disks.iter().map(|d| d.mount.as_str()).collect()
}

fn containers(result: &ProbeResult) -> Vec<(&str, ContainerState)> {
    match &result.docker {
        DockerState::Containers(list) => list.iter().map(|c| (c.name.as_str(), c.state)).collect(),
        other => panic!("expected containers, got {other:?}"),
    }
}

fn assert_close(actual: Option<f32>, expected: f32) {
    let actual = actual.expect("value present");
    assert!(
        (actual - expected).abs() < 0.01,
        "{actual} is not {expected}"
    );
}

#[test]
fn ubuntu_full() {
    let r = fixture("ubuntu_full");
    assert_eq!(r.os.as_deref(), Some("Linux 6.8.0-49-generic"));
    assert_eq!(r.os_name.as_deref(), Some("Ubuntu 24.04.1 LTS"));
    assert_eq!(r.cores, Some(8));
    assert_eq!(r.uptime_secs, Some(350_735));
    assert_eq!(r.load, Some([0.52, 0.58, 0.59]));
    // Busy 68 of 454 jiffies.
    assert_close(r.cpu_percent, 100.0 * 68.0 / 454.0);
    assert_eq!(
        r.mem,
        Some(Mem {
            total_kib: 16_318_480,
            used_kib: 16_318_480 - 10_234_112,
            swap_total_kib: 4_194_300,
            swap_used_kib: 262_144,
        })
    );
    assert_eq!(
        r.disks,
        vec![
            disk("/", 490_617_784, 187_234_560),
            disk("/boot/efi", 1_098_632, 6_220),
            disk("/mnt/data", 1_921_724_676, 912_345_088),
        ]
    );
    assert_eq!(
        containers(&r),
        vec![
            ("nginx", ContainerState::Healthy),
            ("postgres", ContainerState::Healthy),
            ("redis", ContainerState::Running),
            ("certbot", ContainerState::Exited(0)),
        ]
    );
}

#[test]
fn debian_no_docker() {
    let r = fixture("debian_no_docker");
    assert_eq!(r.os.as_deref(), Some("Linux 6.1.0-28-amd64"));
    assert_eq!(r.uptime_secs, Some(4_512_893));
    assert_eq!(r.docker, DockerState::Absent);
    assert_eq!(mounts(&r), vec!["/", "/boot/efi"]);
    let mem = r.mem.unwrap();
    assert_eq!(mem.used_kib, 2_014_236 - 1_412_004);
    assert_eq!(mem.swap_used_kib, 0);
    // Busy 2 of 401 jiffies.
    assert_close(r.cpu_percent, 100.0 * 2.0 / 401.0);
}

#[test]
fn rhel_docker_permission_denied() {
    let r = fixture("rhel_docker_permission_denied");
    assert_eq!(r.docker, DockerState::NoPermission);
    // The rest of the sample is unaffected.
    assert_eq!(r.mem.unwrap().used_kib, 7_862_536 - 3_123_908);
    assert_eq!(mounts(&r), vec!["/", "/boot", "/home", "/var"]);
    assert_eq!(r.disks[3], disk("/var", 52_403_200, 47_890_432));
    assert!(r.cpu_percent.is_some());
}

#[test]
fn alpine_busybox_df() {
    let r = fixture("alpine_busybox_df");
    assert_eq!(r.os.as_deref(), Some("Linux 6.6.58-0-virt"));
    assert_eq!(
        r.disks,
        vec![
            disk("/", 7_676_384, 912_340),
            disk("/boot", 523_248, 28_672),
            disk("/srv/data", 20_511_312, 18_923_456),
        ]
    );
    assert_eq!(
        r.mem,
        Some(Mem {
            total_kib: 1_004_364,
            used_kib: 1_004_364 - 823_412,
            swap_total_kib: 0,
            swap_used_kib: 0,
        })
    );
    assert_eq!(r.docker, DockerState::Absent);
}

#[test]
fn proxmox_many_mounts() {
    let r = fixture("proxmox_many_mounts");
    assert_eq!(
        mounts(&r),
        vec![
            "/",
            "/boot/efi",
            "/rpool",
            "/rpool/ROOT",
            "/rpool/data",
            "/rpool/data/subvol-101-disk-0",
            "/rpool/data/subvol-102-disk-0",
            "/tank",
            "/tank/backups",
            // `/var/lib/vz/dump` is a bind mount of the same device: listed once.
            "/mnt/pve/usb-backup",
            "/etc/pve",
            "/mnt/pve/nas",
        ]
    );
    assert_eq!(r.disks[0], disk("/", 898_410_496, 12_345_678));
    assert_eq!(
        r.disks[6],
        disk("/rpool/data/subvol-102-disk-0", 33_554_432, 29_123_456)
    );
    // Guest time is part of user time and not counted twice: busy 1736 of 8413.
    assert_close(r.cpu_percent, 100.0 * 1736.0 / 8413.0);
    assert_eq!(r.load, Some([2.31, 2.05, 1.98]));
}

#[test]
fn old_kernel_no_memavailable() {
    let r = fixture("old_kernel_no_memavailable");
    assert_eq!(
        r.mem,
        Some(Mem {
            total_kib: 3_924_348,
            used_kib: 3_924_348 - 523_412 - 234_120 - 1_834_560,
            swap_total_kib: 2_097_148,
            swap_used_kib: 2_097_148 - 2_047_996,
        })
    );
    assert_eq!(mounts(&r), vec!["/", "/boot", "/home"]);
    // Busy 3 of 102 jiffies.
    assert_close(r.cpu_percent, 100.0 * 3.0 / 102.0);
}

#[test]
fn macos_no_proc() {
    let r = fixture("macos_no_proc");
    assert_eq!(r.os.as_deref(), Some("Darwin 23.4.0"));
    // No nproc or /etc/os-release there.
    assert_eq!((r.cores, r.os_name.as_deref()), (None, None));
    assert_eq!(r.uptime_secs, None);
    assert_eq!(r.load, None);
    assert_eq!(r.cpu_percent, None);
    assert_eq!(r.mem, None);
    // `/` and the Data volume are kept; other system volumes, devfs and the
    // zero-sized automount are dropped; a volume name with a space survives.
    assert_eq!(
        r.disks,
        vec![
            disk("/", 482_797_652, 10_184_048),
            disk("/System/Volumes/Data", 482_797_652, 276_374_088),
            disk("/Volumes/Backup Drive", 976_284_672, 512_345_678),
        ]
    );
    assert_eq!(r.docker, DockerState::Absent);
}

#[test]
fn a_unix_shell_without_proc_is_not_a_switch() {
    use opnterm_metrics::{HostStatus, MetricsIssue, no_figures};
    assert_eq!(no_figures(Some("Darwin 23.4.0")), MetricsIssue::NotLinux);
    assert_eq!(no_figures(Some("FreeBSD 14.1")), MetricsIssue::NotLinux);
    assert_eq!(no_figures(None), MetricsIssue::NoUnixShell);
    // The server stores the probe and no reason.
    let mut s = HostSample {
        host: opnterm_core::ids::HostId::new(),
        at_ms: 1,
        source: SampleSource::Server,
        status: HostStatus::Up,
        rtt_ms: None,
        probe: Some(fixture("macos_no_proc")),
        refused: false,
        issue: None,
    };
    assert_eq!(s.metrics_issue(), Some(MetricsIssue::NotLinux));
    s.probe = Some(fixture("ubuntu_full"));
    assert_eq!(s.metrics_issue(), None);
    s.probe = None;
    assert_eq!(s.metrics_issue(), None);
}

#[test]
fn docker_statuses_all_kinds() {
    let r = fixture("docker_statuses_all_kinds");
    assert_eq!(
        containers(&r),
        vec![
            ("traefik", ContainerState::Healthy),
            ("grafana", ContainerState::Unhealthy),
            ("loki", ContainerState::Running),
            ("promtail", ContainerState::Restarting),
            ("backup-job", ContainerState::Exited(137)),
            ("migrate", ContainerState::Exited(0)),
            ("homeassistant", ContainerState::Paused),
            ("portainer", ContainerState::Running),
            ("new-app", ContainerState::Other),
            ("old-app", ContainerState::Other),
        ]
    );
}

#[test]
fn truncated_output() {
    let r = fixture("truncated_output");
    // The login banner before the first marker is ignored.
    assert_eq!(r.os.as_deref(), Some("Linux 6.8.0-49-generic"));
    assert_eq!(r.uptime_secs, Some(7_265));
    assert_eq!(r.load, Some([3.45, 2.10, 1.20]));
    assert!(r.cpu_percent.is_some());
    assert_eq!(r.mem.unwrap().used_kib, 4_027_420 - 1_234_567);
    // The half-printed second df line is dropped.
    assert_eq!(r.disks, vec![disk("/", 61_255_492, 33_123_456)]);
    assert_eq!(r.docker, DockerState::Absent);

    // Cut off inside the cpu section: one /proc/stat line is not enough.
    let cut = parse_probe("@@os\nLinux 6.8.0\n@@cpu\ncpu  1 2 3 4 5 6 7 8 0 0\n");
    assert_eq!(cut.os.as_deref(), Some("Linux 6.8.0"));
    assert_eq!(cut.cpu_percent, None);
    assert_eq!(parse_probe(""), ProbeResult::default());
}

#[test]
fn cpu_percent_from_two_lines() {
    // Deltas: user +150, system +100, idle +700, iowait +50, guest +100.
    // Total (without guest) +1000, idle incl. iowait +750 → 25 % busy.
    let output = "@@cpu\n\
        cpu  1000 0 500 8000 500 0 0 0 100 0\n\
        cpu  1150 0 600 8700 550 0 0 0 200 0\n\
        @@end\n";
    assert_eq!(parse_probe(output).cpu_percent, Some(25.0));
}

#[test]
fn newer_prefers_later_then_app() {
    let host = HostId::new();
    let sample = |at_ms, source| HostSample {
        refused: false,
        host,
        at_ms,
        source,
        status: HostStatus::Up,
        rtt_ms: Some(3),
        probe: None,
        issue: None,
    };
    let app_old = sample(1_000, SampleSource::App);
    let server_new = sample(2_000, SampleSource::Server);
    assert_eq!(newer(&app_old, &server_new), &server_new);
    assert_eq!(newer(&server_new, &app_old), &server_new);

    let app = sample(5_000, SampleSource::App);
    let server = sample(5_000, SampleSource::Server);
    assert_eq!(newer(&app, &server).source, SampleSource::App);
    assert_eq!(newer(&server, &app).source, SampleSource::App);
}

#[test]
fn sample_round_trips_through_json() {
    let sample = HostSample {
        refused: false,
        host: HostId::new(),
        at_ms: 1_764_590_400_000,
        source: SampleSource::App,
        status: HostStatus::Up,
        rtt_ms: Some(4),
        probe: Some(fixture("docker_statuses_all_kinds")),
        issue: None,
    };
    let json = serde_json::to_string(&sample).unwrap();
    assert_eq!(serde_json::from_str::<HostSample>(&json).unwrap(), sample);
}

#[test]
fn probe_command_is_read_only_and_ends_with_marker() {
    assert!(PROBE_COMMAND.starts_with("LC_ALL=C; export LC_ALL\n"));
    assert!(PROBE_COMMAND.trim_end().ends_with("echo '@@end'"));
    assert!(!PROBE_COMMAND.contains("sudo"));
}

#[test]
fn garbage_never_panics_or_breaks_json() {
    // Counters that would overflow when summed, and a load average that is
    // not a finite number: no panic, the broken field is just missing.
    let cpu =
        parse_probe("@@cpu\ncpu 18446744073709551615 1 0 0\ncpu 18446744073709551615 2 0 0\n");
    assert_eq!(cpu.cpu_percent, None);
    let idle =
        parse_probe("@@cpu\ncpu 0 0 0 18446744073709551615 1\ncpu 0 0 0 18446744073709551615 2\n");
    assert_eq!(idle.cpu_percent, None);
    let load = parse_probe("@@load\nnan inf -inf 1/2 3\n@@uptime\n100.5 50.0\n");
    assert_eq!(load.load, None);
    assert_eq!(load.uptime_secs, Some(100));
    let sample = HostSample {
        refused: false,
        host: HostId::new(),
        at_ms: 1,
        source: SampleSource::App,
        status: HostStatus::Up,
        rtt_ms: None,
        probe: Some(load),
        issue: None,
    };
    let json = serde_json::to_string(&sample).unwrap();
    assert_eq!(serde_json::from_str::<HostSample>(&json).unwrap(), sample);
}

#[test]
fn docker_daemon_down_or_empty() {
    // Installed but the daemon isn't running: no containers, not "no permission".
    let down = parse_probe(
        "@@docker\nCannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?\n@@end\n",
    );
    assert_eq!(down.docker, DockerState::Containers(vec![]));
    let empty = parse_probe("@@docker\n@@end\n");
    assert_eq!(empty.docker, DockerState::Containers(vec![]));
    // A warning line with a `|` in it is not a container.
    let warn = parse_probe("@@docker\nWARNING: a | b | c\nweb|Up 2 hours\n@@end\n");
    assert_eq!(
        warn.docker,
        DockerState::Containers(vec![opnterm_metrics::Container {
            name: "web".into(),
            state: ContainerState::Running,
        }])
    );
}

#[test]
fn same_source_different_filesystems_kept() {
    let out = parse_probe(
        "@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
         none 1000 100 900 10% /mnt/a\n\
         none 2000 500 1500 25% /mnt/b\n\
         /dev/sda1 5000 1000 4000 20% /data\n\
         /dev/sda1 5000 1000 4000 20% /data/bind\n@@end\n",
    );
    let mounts: Vec<&str> = out.disks.iter().map(|d| d.mount.as_str()).collect();
    assert_eq!(mounts, vec!["/mnt/a", "/mnt/b", "/data"]);
}

#[test]
fn metrics_issue_round_trips_and_older_samples_read_none() {
    let sample = HostSample {
        refused: false,
        host: HostId::new(),
        at_ms: 1,
        source: SampleSource::App,
        status: HostStatus::NotSupported,
        rtt_ms: None,
        probe: None,
        issue: Some(opnterm_metrics::MetricsIssue::NoUnixShell),
    };
    let json = serde_json::to_string(&sample).unwrap();
    assert_eq!(serde_json::from_str::<HostSample>(&json).unwrap(), sample);
    // No issue: the field is left out, as in samples stored before it.
    let none = HostSample {
        issue: None,
        ..sample.clone()
    };
    let json = serde_json::to_string(&none).unwrap();
    assert!(!json.contains("issue"));
    let mut old: serde_json::Value = serde_json::to_value(&sample).unwrap();
    old.as_object_mut().unwrap().remove("issue");
    assert_eq!(
        serde_json::from_value::<HostSample>(old).unwrap().issue,
        None
    );
}

#[test]
fn probe_errors_say_why_there_are_no_metrics() {
    use opnterm_metrics::{MetricsIssue, ProbeError};
    for (e, issue) in [
        (ProbeError::NoUnixShell, MetricsIssue::NoUnixShell),
        (ProbeError::CommandRefused, MetricsIssue::CommandRefused),
        (ProbeError::TimedOut, MetricsIssue::TimedOut),
        (
            ProbeError::NoCommonAlgorithm,
            MetricsIssue::NoCommonAlgorithm,
        ),
        (ProbeError::ProxyCommand, MetricsIssue::ProxyCommand),
        (ProbeError::Failed, MetricsIssue::Other),
    ] {
        assert_eq!(e.issue(), Some(issue));
        assert_eq!(e.status(), Some(HostStatus::NotSupported));
    }
    for e in [
        ProbeError::NeedsSignIn,
        ProbeError::HostKeyChanged,
        ProbeError::Unreachable,
    ] {
        assert_eq!(e.issue(), None);
        assert!(!e.lasting());
    }
    // A network failure is never "lasting": it is retried as usual.
    assert_eq!(ProbeError::Unreachable.status(), None);
    assert!(!ProbeError::Failed.lasting());
    assert!(ProbeError::CommandRefused.lasting() && ProbeError::NoUnixShell.lasting());
}

#[test]
fn cpu_over_the_whole_interval() {
    use opnterm_metrics::CpuCounters;
    let p =
        parse_probe("@@cpu\ncpu  100 0 100 700 100 0 0 0\ncpu  150 0 150 750 150 0 0 0\n@@end\n");
    // The second reading is kept for the next run.
    assert_eq!(
        p.cpu_counters,
        Some(CpuCounters {
            total: 1200,
            idle: 900
        })
    );
    // 60 s later: 600 more jiffies, 150 of them busy.
    let later = CpuCounters {
        total: 1800,
        idle: 1350,
    };
    assert_eq!(later.busy_since(p.cpu_counters.unwrap()), Some(25.0));
    // Backwards (a reboot), nothing moved, or idle beyond total: none.
    let earlier = p.cpu_counters.unwrap();
    assert_eq!(earlier.busy_since(later), None);
    assert_eq!(earlier.busy_since(earlier), None);
    let bad = CpuCounters {
        total: 1300,
        idle: 1100,
    };
    assert_eq!(bad.busy_since(earlier), None);
    // Samples stored before this field read as having none.
    let old: opnterm_metrics::ProbeResult = serde_json::from_str(
        r#"{"os":null,"uptime_secs":null,"load":null,"cpu_percent":1.0,"mem":null,"disks":[],"docker":"Absent"}"#,
    )
    .unwrap();
    assert_eq!(old.cpu_counters, None);
}

const TYPED_DF: &str = "@@df
Filesystem     Type     1024-blocks     Used Available Capacity Mounted on
/dev/sda1      ext4       102400000 51200000  51200000      50% /
/dev/loop3     squashfs      100000   100000         0     100% /mnt/image
@@end
";

#[test]
fn fs_type_ignore_now_matches() {
    let p = parse_probe(TYPED_DF);
    assert_eq!(mounts(&p), ["/", "/mnt/image"]);
    assert_eq!(p.disks[1].fs_type.as_deref(), Some("squashfs"));
    let ignore = vec!["squashfs".to_string()];
    let kept: Vec<_> = p
        .disks
        .iter()
        .filter(|d| !opnterm_metrics::mount_ignored(&d.mount, d.fs_type.as_deref(), &ignore))
        .map(|d| d.mount.as_str())
        .collect();
    assert_eq!(kept, ["/"]);
}

#[test]
fn df_t_fallback() {
    // `df -T` failed and printed nothing; the fallback section has the
    // untyped rows (busybox), which still parse.
    let out = "@@df
@@df
Filesystem           1024-blocks    Used Available Capacity Mounted on
/dev/sda1              102400000 51200000  51200000      50% /
@@end
";
    let p = parse_probe(out);
    assert_eq!(mounts(&p), ["/"]);
    assert_eq!(p.disks[0].fs_type, None);
    // Both the typed and the fallback commands are in the probe.
    assert!(PROBE_COMMAND.contains("df -P -k -T"));
    assert!(PROBE_COMMAND.contains("|| { echo '@@df'; $T df -P -k"));
}

#[test]
fn watch_path_reported() {
    let cmd = probe_command(&["/srv/it's".into(), "relative".into(), "/a\nb".into()]);
    assert!(cmd.contains("df -P -k -- '/srv/it'\\''s'"), "{cmd}");
    assert!(!cmd.contains("relative") && !cmd.contains("a\nb"));
    // The watch sections come before the end marker.
    assert!(cmd.find("@@watch").unwrap() < cmd.find("@@end").unwrap());
    assert_eq!(probe_command(&[]), PROBE_COMMAND);

    let out = "@@os
Linux 6.8
@@watch
/srv/media
/dev/sdb1  1000000  250000  750000  25% /mnt/disk2
@@watch
/gone
@@end
";
    let p = parse_probe(out);
    assert_eq!(p.watched.len(), 1);
    assert_eq!(p.watched[0].mount, "/srv/media");
    assert_eq!(
        (p.watched[0].total_kib, p.watched[0].used_kib),
        (1_000_000, 250_000)
    );
}

#[test]
fn failed_jobs_are_probed_only_when_asked_and_raise_one_alert_each() {
    use opnterm_metrics::{AlertScope, Attention, attention_in, probe_command_in};
    assert_eq!(probe_command_in(&[], false), probe_command(&[]));
    let on = probe_command_in(&[], true);
    assert!(on.contains("@@jobs") && on.trim_end().ends_with("echo '@@end'"));
    let out = "@@uptime\n10.0 1.0\n@@jobs\n@@opnterm-failed a.timer\nResult=exit-code\nExecMainStatus=3\n@@opnterm-failed b.timer\nResult=timeout\n@@end\n";
    let p = parse_probe(out);
    assert_eq!(p.failed_jobs.len(), 2);
    let s = HostSample {
        host: opnterm_core::ids::HostId::new(),
        at_ms: 1,
        source: SampleSource::App,
        status: HostStatus::Up,
        rtt_ms: Some(1),
        probe: Some(p),
        refused: false,
        issue: None,
    };
    let jobs = |scope: &AlertScope| {
        attention_in(&s, &[], 1, scope)
            .into_iter()
            .filter(|a| matches!(a, Attention::Job { .. }))
            .count()
    };
    assert_eq!(jobs(&AlertScope::ALL), 2);
    assert_eq!(
        jobs(&AlertScope {
            jobs: false,
            ..AlertScope::ALL
        }),
        0
    );
    assert_eq!(
        jobs(&AlertScope {
            probe: false,
            ..AlertScope::ALL
        }),
        0
    );
}
