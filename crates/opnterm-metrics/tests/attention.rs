// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::HostId;
use opnterm_metrics::{
    AlertScope, Attention, Container, ContainerState, Disk, DockerState, HostSample, HostStatus,
    Mem, ProbeResult, SampleSource, attention, attention_in, mount_ignored, ring_disk,
    ring_disk_in,
};
use uuid::Uuid;

const MIN: i64 = 60_000;
const NOW: i64 = 1_800_000_000_000;

fn host() -> HostId {
    HostId(Uuid::from_u128(1))
}

fn status(at_ms: i64, status: HostStatus) -> HostSample {
    HostSample {
        refused: false,
        host: host(),
        at_ms,
        source: SampleSource::App,
        status,
        rtt_ms: None,
        probe: None,
        issue: None,
    }
}

fn with_probe(at_ms: i64, probe: ProbeResult) -> HostSample {
    HostSample {
        refused: false,
        probe: Some(probe),
        rtt_ms: Some(3),
        ..status(at_ms, HostStatus::Up)
    }
}

fn cpu(at_ms: i64, percent: f32) -> HostSample {
    with_probe(
        at_ms,
        ProbeResult {
            cpu_percent: Some(percent),
            ..Default::default()
        },
    )
}

fn mem(used_kib: u64, total_kib: u64) -> ProbeResult {
    ProbeResult {
        mem: Some(Mem {
            total_kib,
            used_kib,
            swap_total_kib: 0,
            swap_used_kib: 0,
        }),
        ..Default::default()
    }
}

fn disks(list: &[(&str, u64, u64)]) -> ProbeResult {
    ProbeResult {
        disks: list
            .iter()
            .map(|(m, used, total)| Disk {
                fs_type: None,
                mount: m.to_string(),
                total_kib: *total,
                used_kib: *used,
            })
            .collect(),
        ..Default::default()
    }
}

fn now(probe: ProbeResult) -> Vec<Attention> {
    attention(&with_probe(NOW, probe), &[], NOW)
}

/// CPU readings every minute from `from_min` minutes ago up to now (the
/// last one is the current sample), all at `percent` unless overridden.
fn cpu_series(from_min: i64, percent: f32) -> Vec<HostSample> {
    (0..=from_min)
        .rev()
        .map(|m| cpu(NOW - m * MIN, percent))
        .collect()
}

fn cpu_alert(series: &[HostSample]) -> bool {
    cpu_alert_at(series, NOW)
}

/// Like [`cpu_alert`], evaluated at `now_ms` (possibly late).
fn cpu_alert_at(series: &[HostSample], now_ms: i64) -> bool {
    let (current, history) = series.split_last().unwrap();
    attention(current, history, now_ms).contains(&Attention::CpuHigh)
}

#[test]
fn attention_thresholds() {
    // Healthy host: nothing.
    assert!(now(ProbeResult::default()).is_empty());
    assert!(attention(&status(NOW, HostStatus::Up), &[], NOW).is_empty());

    // Memory: 89.99 % is 89 (floored), 90 % alerts.
    assert!(now(mem(8999, 10_000)).is_empty());
    assert_eq!(now(mem(9000, 10_000)), vec![Attention::MemHigh]);
    assert!(now(mem(0, 0)).is_empty(), "no total, no alert");

    // Disks: 89 % nothing, 90 % warns, 94.99 % warns, 95 % is critical.
    assert!(now(disks(&[("/", 8999, 10_000)])).is_empty());
    assert_eq!(
        now(disks(&[
            ("/", 9000, 10_000),
            ("/boot", 9499, 10_000),
            ("/srv/data", 9500, 10_000),
            ("/home", 10, 10_000),
        ])),
        vec![
            Attention::DiskHigh {
                mount: "/".into(),
                percent: 90,
                critical: false
            },
            Attention::DiskHigh {
                mount: "/boot".into(),
                percent: 94,
                critical: false
            },
            Attention::DiskHigh {
                mount: "/srv/data".into(),
                percent: 95,
                critical: true
            },
        ]
    );

    // Containers: unhealthy, restarting and a non-zero exit; a clean exit,
    // running, healthy and paused are fine.
    let c = |name: &str, state| Container {
        name: name.into(),
        state,
    };
    let probe = ProbeResult {
        docker: DockerState::Containers(vec![
            c("web", ContainerState::Healthy),
            c("db", ContainerState::Unhealthy),
            c("job", ContainerState::Exited(0)),
            c("crash", ContainerState::Exited(137)),
            c("loop", ContainerState::Restarting),
            c("idle", ContainerState::Paused),
            c("plain", ContainerState::Running),
        ]),
        ..Default::default()
    };
    assert_eq!(
        now(probe),
        vec![
            Attention::Container {
                name: "db".into(),
                state: ContainerState::Unhealthy
            },
            Attention::Container {
                name: "crash".into(),
                state: ContainerState::Exited(137)
            },
            Attention::Container {
                name: "loop".into(),
                state: ContainerState::Restarting
            },
        ]
    );

    // Sign-in and host key.
    assert_eq!(
        attention(&status(NOW, HostStatus::NeedsSignIn), &[], NOW),
        vec![Attention::NeedsSignIn]
    );
    assert_eq!(
        attention(&status(NOW, HostStatus::HostKeyChanged), &[], NOW),
        vec![Attention::HostKeyChanged]
    );

    // CPU: needs every reading of the last 5 minutes at 90 % or more.
    assert!(cpu_alert(&cpu_series(5, 90.0)), "exactly 5 minutes at 90 %");
    assert!(cpu_alert(&cpu_series(10, 99.0)));
    assert!(!cpu_alert(&cpu_series(5, 89.9)), "89.9 % is 89 %");
    assert!(
        !cpu_alert(&cpu_series(4, 99.0)),
        "only 4 minutes of history"
    );
    assert!(!cpu_alert(&[cpu(NOW, 100.0)]), "a single reading");
    let mut dip = cpu_series(5, 95.0);
    dip[3].probe.as_mut().unwrap().cpu_percent = Some(50.0);
    assert!(!cpu_alert(&dip), "one low reading inside the window");
    let mut low_now = cpu_series(5, 95.0);
    low_now
        .last_mut()
        .unwrap()
        .probe
        .as_mut()
        .unwrap()
        .cpu_percent = Some(80.0);
    assert!(!cpu_alert(&low_now), "current reading low");
    // A low reading before the anchor (6 minutes ago) does not matter.
    let mut old_low = cpu_series(6, 95.0);
    old_low[0].probe.as_mut().unwrap().cpu_percent = Some(10.0);
    assert!(cpu_alert(&old_low));
    // Status-only samples in between carry no CPU figure and are ignored.
    let mut mixed = cpu_series(5, 92.0);
    mixed.insert(2, status(NOW - 3 * MIN - 30_000, HostStatus::Up));
    assert!(cpu_alert(&mixed));
    // The anchor must be recent: one reading 2 hours ago (laptop slept) and
    // one now prove nothing about the minutes in between.
    assert!(!cpu_alert(&[cpu(NOW - 120 * MIN, 99.0), cpu(NOW, 99.0)]));
    // Readings ten minutes apart (the longest metrics interval) still count.
    assert!(cpu_alert(&[cpu(NOW - 10 * MIN, 99.0), cpu(NOW, 99.0)]));
    // Other hosts' samples do not fill the window.
    let mut other = cpu(NOW - 6 * MIN, 99.0);
    other.host = HostId(Uuid::from_u128(2));
    assert!(!cpu_alert(&[other, cpu(NOW, 99.0)]));

    // The window is measured from the sample, not from when it is checked:
    // one minute of high readings checked 4 minutes later is still one
    // minute.
    let short = [cpu(NOW - MIN, 95.0), cpu(NOW, 95.0)];
    assert!(!cpu_alert_at(&short, NOW + 4 * MIN));
    assert!(!cpu_alert_at(&short, NOW + 60 * MIN));
    // Readings ten minutes apart give the same answer checked on time or 9
    // minutes late.
    let spaced = [cpu(NOW - 10 * MIN, 99.0), cpu(NOW, 99.0)];
    assert!(cpu_alert_at(&spaced, NOW));
    assert!(cpu_alert_at(&spaced, NOW + 9 * MIN));
    let too_far = [cpu(NOW - 16 * MIN, 99.0), cpu(NOW, 99.0)];
    assert!(!cpu_alert_at(&too_far, NOW));
    assert!(!cpu_alert_at(&too_far, NOW + 9 * MIN));
}

#[test]
fn probe_thresholds_need_an_up_sample() {
    // A sample that is not Up but still carries the last probe (for
    // display) raises no probe alerts.
    let full = ProbeResult {
        cpu_percent: Some(99.0),
        disks: vec![Disk {
            fs_type: None,
            mount: "/".into(),
            total_kib: 100,
            used_kib: 99,
        }],
        docker: DockerState::Containers(vec![Container {
            name: "db".into(),
            state: ContainerState::Unhealthy,
        }]),
        ..mem(99, 100)
    };
    let history: Vec<HostSample> = (1..=6).rev().map(|m| cpu(NOW - m * MIN, 99.0)).collect();
    let up = with_probe(NOW, full.clone());
    assert_eq!(attention(&up, &history, NOW).len(), 4, "all four when Up");
    for status in [
        HostStatus::Down,
        HostStatus::Unknown,
        HostStatus::NotSupported,
        HostStatus::NeedsSignIn,
        HostStatus::HostKeyChanged,
    ] {
        let s = HostSample {
            refused: false,
            status,
            ..up.clone()
        };
        let got = attention(&s, &history, NOW);
        assert!(
            got.iter().all(|a| matches!(
                a,
                Attention::Down | Attention::NeedsSignIn | Attention::HostKeyChanged
            )),
            "{status:?}: {got:?}"
        );
    }
    // A Down sample after a Down one: only Down.
    let mut down_hist = history.clone();
    down_hist.push(status(NOW - 30_000, HostStatus::Down));
    let down = HostSample {
        refused: false,
        status: HostStatus::Down,
        ..up
    };
    assert_eq!(attention(&down, &down_hist, NOW), vec![Attention::Down]);
}

#[test]
fn down_needs_two_failures() {
    let down = |at| status(at, HostStatus::Down);
    let up = |at| status(at, HostStatus::Up);
    // The first failed check alone is not enough.
    assert!(attention(&down(NOW), &[], NOW).is_empty());
    assert!(attention(&down(NOW), &[up(NOW - 30_000)], NOW).is_empty());
    // Two in a row.
    assert_eq!(
        attention(&down(NOW), &[down(NOW - 30_000)], NOW),
        vec![Attention::Down]
    );
    // The previous sample is the latest earlier one, whatever the order of
    // the history: here it was up, so this is only the first failure.
    assert!(attention(&down(NOW), &[up(NOW - 30_000), down(NOW - 60_000)], NOW).is_empty());
    assert!(attention(&down(NOW), &[down(NOW - 60_000), up(NOW - 30_000)], NOW).is_empty());
    assert_eq!(
        attention(&down(NOW), &[down(NOW - 30_000), up(NOW - 60_000)], NOW),
        vec![Attention::Down]
    );
    // The current sample inside the history does not count as its own
    // predecessor, and later samples are ignored.
    assert!(attention(&down(NOW), &[down(NOW), down(NOW + 30_000)], NOW).is_empty());
    // Another host's failure does not count.
    let mut other = down(NOW - 30_000);
    other.host = HostId(Uuid::from_u128(2));
    assert!(attention(&down(NOW), &[other], NOW).is_empty());
    // Up again: nothing.
    assert!(attention(&up(NOW), &[down(NOW - 30_000), down(NOW - 60_000)], NOW).is_empty());
}

const NO_PROBE: AlertScope<'static> = AlertScope {
    probe: false,
    ignore_mounts: &[],
    containers: true,
    jobs: true,
    main_mount: None,
};

#[test]
fn metrics_off_raises_only_reachability() {
    // Up, a full disk, high memory and CPU high for five minutes: with
    // metrics off none of it counts (an old stored sample included).
    let full = ProbeResult {
        cpu_percent: Some(99.0),
        disks: vec![Disk {
            fs_type: None,
            mount: "/".into(),
            total_kib: 100,
            used_kib: 100,
        }],
        ..mem(95, 100)
    };
    let history: Vec<HostSample> = (1..=6).rev().map(|m| cpu(NOW - m * MIN, 99.0)).collect();
    let up = with_probe(NOW, full);
    assert_eq!(attention_in(&up, &history, NOW, &NO_PROBE), vec![]);
    assert_eq!(attention_in(&up, &history, NOW, &AlertScope::ALL).len(), 3);
    // Down twice is still Down; sign-in and host key stay too.
    let down = status(NOW, HostStatus::Down);
    assert_eq!(
        attention_in(
            &down,
            &[status(NOW - 30_000, HostStatus::Down)],
            NOW,
            &NO_PROBE
        ),
        vec![Attention::Down]
    );
    assert_eq!(
        attention_in(&status(NOW, HostStatus::NeedsSignIn), &[], NOW, &NO_PROBE),
        vec![Attention::NeedsSignIn]
    );
}

#[test]
fn ignored_mount_never_alerts() {
    let ignore = vec!["/rom/".to_string()];
    let scope = AlertScope {
        probe: true,
        ignore_mounts: &ignore,
        ..AlertScope::ALL
    };
    let s = with_probe(
        NOW,
        disks(&[("/rom", 10_000, 10_000), ("/data", 9600, 10_000)]),
    );
    assert_eq!(
        attention_in(&s, &[], NOW, &scope),
        vec![Attention::DiskHigh {
            mount: "/data".into(),
            percent: 96,
            critical: true
        }]
    );
}

#[test]
fn ignore_matches_fs_type_case_insensitively() {
    let ignore = vec!["SquashFS".to_string()];
    let scope = AlertScope {
        probe: true,
        ignore_mounts: &ignore,
        ..AlertScope::ALL
    };
    let mut p = disks(&[("/rom", 10_000, 10_000), ("/data", 9600, 10_000)]);
    p.disks[0].fs_type = Some("squashfs".into());
    let got = attention_in(&with_probe(NOW, p), &[], NOW, &scope);
    assert_eq!(got.len(), 1);
    assert!(matches!(&got[0], Attention::DiskHigh { mount, .. } if mount == "/data"));
    // A path entry never matches by type, and a type entry never by path.
    assert!(!mount_ignored("/squashfs", None, &ignore));
    assert!(!mount_ignored("/rom", Some("ext4"), &ignore));
}

#[test]
fn path_entry_is_not_a_prefix_of_siblings() {
    let rom = vec!["/rom".to_string()];
    assert!(!mount_ignored("/romdata", None, &rom));
    assert!(mount_ignored("/rom/sub", None, &rom));
    assert!(mount_ignored("/rom", None, &rom));
    assert!(mount_ignored("/rom/", None, &rom));
    assert!(mount_ignored("/rom", None, &["/rom///".to_string()]));
    assert!(!mount_ignored("/", None, &rom));
    assert!(!mount_ignored("/rom", None, &[String::new()]));
}

fn with_containers() -> HostSample {
    with_probe(
        NOW,
        ProbeResult {
            docker: DockerState::Containers(vec![Container {
                name: "db".into(),
                state: ContainerState::Unhealthy,
            }]),
            ..Default::default()
        },
    )
}

#[test]
fn containers_off_no_container_alerts() {
    let s = with_containers();
    assert_eq!(
        attention(&s, &[], NOW),
        vec![Attention::Container {
            name: "db".into(),
            state: ContainerState::Unhealthy
        }]
    );
    let off = AlertScope {
        containers: false,
        jobs: true,
        ..AlertScope::ALL
    };
    assert!(attention_in(&s, &[], NOW, &off).is_empty());
}

#[test]
fn watched_path_alerts_like_a_disk() {
    let mut p = disks(&[("/", 1000, 10_000)]);
    p.watched = vec![Disk {
        mount: "/srv/media".into(),
        total_kib: 10_000,
        used_kib: 9700,
        fs_type: None,
    }];
    let s = with_probe(NOW, p);
    assert_eq!(
        attention(&s, &[], NOW),
        vec![Attention::DiskHigh {
            mount: "/srv/media".into(),
            percent: 97,
            critical: true
        }]
    );
    // The ignore list covers a watched path too.
    let ignore = vec!["/srv".to_string()];
    let scope = AlertScope {
        ignore_mounts: &ignore,
        ..AlertScope::ALL
    };
    assert!(attention_in(&s, &[], NOW, &scope).is_empty());
}

#[test]
fn a_watched_path_on_a_listed_disk_alerts_once() {
    let mut p = disks(&[("/", 9700, 10_000)]);
    // The same filesystem, reached by another path.
    p.watched = vec![Disk {
        mount: "/srv/media".into(),
        total_kib: 10_000,
        used_kib: 9700,
        fs_type: None,
    }];
    let s = with_probe(NOW, p);
    let disk_alerts = attention(&s, &[], NOW)
        .into_iter()
        .filter(|a| matches!(a, Attention::DiskHigh { .. }))
        .count();
    assert_eq!(disk_alerts, 1);
}

#[test]
fn the_main_disk_can_be_a_watched_path() {
    let mut p = disks(&[("/", 9000, 10_000)]);
    p.watched = vec![Disk {
        mount: "/srv/media".into(),
        total_kib: 10_000,
        used_kib: 3000,
        fs_type: None,
    }];
    let ring = |main: Option<&str>| ring_disk_in(&p.disks, &p.watched, &[], main);
    assert_eq!(ring(Some("/srv/media")), Some(("/srv/media".into(), 30)));
    // Never chosen as the fullest disk: only by name.
    assert_eq!(ring(None), Some(("/".into(), 90)));
}

#[test]
fn ring_disk_prefers_the_main_mount() {
    let p = disks(&[("/", 9000, 10_000), ("/data", 3000, 10_000)]);
    let ring = |ign: &[String], main: Option<&str>| ring_disk(&p.disks, ign, main);
    assert_eq!(ring(&[], None), Some(("/".into(), 90)));
    assert_eq!(ring(&[], Some("/data/")), Some(("/data".into(), 30)));
    assert_eq!(ring(&[], Some("/nope")), Some(("/".into(), 90)));
    assert_eq!(ring(&["/".into()], None), None, "\"/\" hides every mount");
    assert_eq!(ring(&["/data".into()], None), Some(("/".into(), 90)));
}
