// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::HashSet;
use std::time::Duration;

use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::metrics_store::Activity;
use opnterm_core::model::Protocol;
use opnterm_metrics::{
    Container, ContainerState, Disk, DockerState, HostSample, HostStatus, Mem, ProbeResult,
    SampleSource,
};
use opnterm_state::Limits;
use opnterm_state::dashboard::{
    Attention, Badge, Coverage, DashboardPrefs, DashboardView, Filter, Grouping, HostSort,
    HostView, Liveness, Options, Scope, ViewMenuItem, age_text, attention_first, build, build_with,
    bytes_text, device_offline, group_counts, host_card, push_history, seed_history, summary_line,
    view_menu,
};

const NOW: i64 = 1_000_000_000;
const GIB: u64 = 1024 * 1024;

struct World {
    ws: WorkspaceId,
    other: WorkspaceId,
    hosts: Vec<HostView>,
    samples: Vec<HostSample>,
}

fn view(ws: WorkspaceId, name: &str, folder: Option<(FolderId, &str)>) -> HostView {
    HostView {
        host: HostId::new(),
        workspace: ws,
        workspace_name: "Home".into(),
        folder: folder.map(|f| f.0),
        folder_path: folder.map(|f| f.1.to_string()).unwrap_or_default(),
        name: name.into(),
        address: format!("{}.lan", name.to_lowercase()),
        protocol: Protocol::Ssh,
        coverage: Coverage::Metrics,
        ignore_mounts: Vec::new(),
        container_alerts: true,
        job_alerts: false,
        main_mount: None,
        same_as: None,
        also_in: Vec::new(),
    }
}

fn probe(cpu: f32, mem_pct: u64, disk_pct: u64) -> ProbeResult {
    ProbeResult {
        os: Some("Linux 6.8".into()),
        uptime_secs: Some(3600),
        load: Some([0.1, 0.2, 0.3]),
        cpu_percent: Some(cpu),
        mem: Some(Mem {
            total_kib: 100 * GIB,
            used_kib: mem_pct * GIB,
            swap_total_kib: 0,
            swap_used_kib: 0,
        }),
        disks: vec![
            Disk {
                fs_type: None,
                mount: "/".into(),
                total_kib: 100 * GIB,
                used_kib: disk_pct * GIB,
            },
            Disk {
                fs_type: None,
                mount: "/boot".into(),
                total_kib: 100 * GIB,
                used_kib: GIB,
            },
        ],
        watched: Vec::new(),
        docker: DockerState::Absent,
        cpu_counters: None,
        cores: None,
        os_name: None,
        failed_jobs: Vec::new(),
    }
}

fn sample(host: HostId, at: i64, status: HostStatus, p: Option<ProbeResult>) -> HostSample {
    HostSample {
        refused: false,
        host,
        at_ms: at,
        source: SampleSource::App,
        status,
        rtt_ms: Some(3),
        probe: p,
        issue: None,
    }
}

fn scope(ws: &[WorkspaceId]) -> Scope {
    Scope {
        name: "All workspaces".into(),
        workspaces: ws.to_vec(),
    }
}

impl World {
    fn new() -> Self {
        World {
            ws: WorkspaceId::new(),
            other: WorkspaceId::new(),
            hosts: Vec::new(),
            samples: Vec::new(),
        }
    }

    fn add(&mut self, name: &str, status: Option<HostStatus>, p: Option<ProbeResult>) -> HostId {
        let v = view(self.ws, name, None);
        let id = v.host;
        self.hosts.push(v);
        if let Some(s) = status {
            self.samples.push(sample(id, NOW - 1000, s, p));
        }
        id
    }

    fn scope(&self) -> Scope {
        scope(&[self.ws, self.other])
    }
}

#[test]
fn counts_online_of_total() {
    let mut w = World::new();
    w.add("a", Some(HostStatus::Up), Some(probe(10.0, 10, 10)));
    w.add("b", Some(HostStatus::NeedsSignIn), None);
    let down = w.add("c", Some(HostStatus::Down), None);
    // Confirmed Down: two in a row.
    w.samples
        .push(sample(down, NOW - 31_000, HostStatus::Down, None));
    w.add("d", None, None);
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(m.summary.total, 4);
    // Up and "needs sign-in" both answer.
    assert_eq!(m.summary.online, 2);
    assert_eq!(m.summary.attention, 2);
    assert_eq!(m.summary.last_update_ms, Some(NOW - 1000));
    assert!(!m.summary.offline);
    assert!(m.summary.sync.is_empty());
}

#[test]
fn scope_filters() {
    let mut w = World::new();
    let a = w.add("a", Some(HostStatus::Up), None);
    let mut far = view(w.other, "far", None);
    far.workspace_name = "Work".into();
    let far_id = far.host;
    w.hosts.push(far);
    w.samples.push(sample(far_id, NOW, HostStatus::Up, None));
    // A deleted host's sample is still on the device: ignored.
    w.samples
        .push(sample(HostId::new(), NOW, HostStatus::Down, None));
    let only_home = scope(&[w.ws]);
    let m = build(
        &only_home,
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(m.summary.total, 1);
    assert_eq!(m.hosts.len(), 1);
    assert_eq!(m.hosts[0].host, a);
    let all = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(all.summary.total, 2);
    assert_eq!(all.summary.attention, 0);
    let none = build(
        &scope(&[]),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert!(none.no_hosts);
}

#[test]
fn sort_orders() {
    let mut w = World::new();
    let b = w.add("Bravo", Some(HostStatus::Up), Some(probe(20.0, 50, 30)));
    let a = w.add("alpha", Some(HostStatus::Up), Some(probe(80.0, 10, 70)));
    let c = w.add("charlie", Some(HostStatus::Down), None);
    w.samples
        .push(sample(c, NOW - 31_000, HostStatus::Down, None));
    let d = w.add("delta", None, None);
    let ids = |s: HostSort| -> Vec<HostId> {
        build(&w.scope(), &w.hosts, &w.samples, &[], NOW, s)
            .hosts
            .iter()
            .map(|r| r.host)
            .collect()
    };
    assert_eq!(ids(HostSort::Default), vec![b, a, c, d]);
    assert_eq!(ids(HostSort::Name), vec![a, b, c, d]);
    // Down first.
    assert_eq!(ids(HostSort::Status)[0], c);
    // Highest first, hosts without figures last.
    assert_eq!(ids(HostSort::Cpu), vec![a, b, c, d]);
    assert_eq!(ids(HostSort::Memory), vec![b, a, c, d]);
    assert_eq!(ids(HostSort::Disk), vec![a, b, c, d]);
    assert_eq!(ids(HostSort::Fullest), vec![a, b, c, d]);
}

#[test]
fn disk_counts_every_filesystem_and_names_the_fullest() {
    let mut w = World::new();
    let mut p = probe(5.0, 5, 0);
    // / 20 GiB with 5 used (25 %), /var 80 GiB with 46 used (57 %).
    p.disks = vec![
        Disk {
            fs_type: None,
            mount: "/".into(),
            total_kib: 20 * GIB,
            used_kib: 5 * GIB,
        },
        Disk {
            fs_type: None,
            mount: "/var".into(),
            total_kib: 80 * GIB,
            used_kib: 46 * GIB,
        },
    ];
    w.add("docker", Some(HostStatus::Up), Some(p.clone()));
    // Two filesystems equally full: the bigger one is named.
    p.disks = vec![
        Disk {
            fs_type: None,
            mount: "/big".into(),
            total_kib: 100 * GIB,
            used_kib: 50 * GIB,
        },
        Disk {
            fs_type: None,
            mount: "/small".into(),
            total_kib: 10 * GIB,
            used_kib: 5 * GIB,
        },
    ];
    w.add("tie", Some(HostStatus::Up), Some(p));
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    let docker = m.hosts.iter().find(|r| r.name == "docker").unwrap();
    assert_eq!(docker.disk_total, Some((51 * GIB, 100 * GIB)));
    assert_eq!(docker.disk_percent(), Some(51));
    assert_eq!(docker.disk_worst, Some(("/var".to_string(), 57)));
    let tie = m.hosts.iter().find(|r| r.name == "tie").unwrap();
    assert_eq!(tie.disk_worst, Some(("/big".to_string(), 50)));
    // No figures: no totals.
    let mut w = World::new();
    w.add("down", Some(HostStatus::Down), None);
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(m.hosts[0].disk_total, None);
}

#[test]
fn stale_values_show_age() {
    let mut w = World::new();
    let fresh = w.add("fresh", Some(HostStatus::Up), Some(probe(5.0, 5, 5)));
    let old = w.add("old", None, None);
    w.samples.push(sample(
        old,
        NOW - 12 * 60_000,
        HostStatus::Up,
        Some(probe(5.0, 5, 5)),
    ));
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    let row = |id| m.hosts.iter().find(|r| r.host == id).unwrap();
    assert_eq!(row(fresh).age, None);
    assert_eq!(row(old).age, Some(Duration::from_secs(12 * 60)));
    // Last known figures still show, with their age.
    assert_eq!(row(old).cpu, Some(5.0));
    assert_eq!(age_text(row(old).age.unwrap()), "12 min ago");

    // One failed check: the last good state with its age, not Down.
    let mut w = World::new();
    let h = w.add("flaky", None, None);
    w.samples.push(sample(
        h,
        NOW - 300_000,
        HostStatus::Up,
        Some(probe(1.0, 1, 1)),
    ));
    w.samples
        .push(sample(h, NOW - 1000, HostStatus::Down, None));
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(m.hosts[0].status, HostStatus::Up);
    assert_eq!(m.hosts[0].age, Some(Duration::from_secs(300)));
    assert!(m.attention.is_empty());
    // A second failure: Down.
    w.samples.push(sample(h, NOW, HostStatus::Down, None));
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(m.hosts[0].badge, Badge::Down);
    assert_eq!(m.hosts[0].cpu, None);
    assert_eq!(m.attention[0].kind, Attention::Down);

    device_offline_shows_last_values();
}

#[test]
fn attention_rows_sorted_critical_first() {
    let mut w = World::new();
    let mut p = probe(10.0, 95, 96);
    p.docker = DockerState::Containers(vec![
        Container {
            name: "nginx".into(),
            state: ContainerState::Unhealthy,
        },
        Container {
            name: "db".into(),
            state: ContainerState::Healthy,
        },
    ]);
    w.add("zulu", Some(HostStatus::Up), Some(p));
    w.add("yankee", Some(HostStatus::NeedsSignIn), None);
    w.add("xray", Some(HostStatus::HostKeyChanged), None);
    let down = w.add("whiskey", Some(HostStatus::Down), None);
    w.samples
        .push(sample(down, NOW - 31_000, HostStatus::Down, None));
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    let texts: Vec<(&str, &str, bool)> = m
        .attention
        .iter()
        .map(|a| (a.name.as_str(), a.text.as_str(), a.critical))
        .collect();
    assert_eq!(
        texts,
        vec![
            ("whiskey", "Down", true),
            ("xray", "Host key changed", true),
            ("zulu", "Disk / 96 %", true),
            ("zulu", "container nginx unhealthy", false),
            ("zulu", "Memory 95 %", false),
            ("yankee", "Sign in needed", false),
        ]
    );
    let zulu = m.hosts.iter().find(|r| r.name == "zulu").unwrap();
    assert_eq!(zulu.docker, Some((1, 2)));
    assert_eq!(zulu.disk_worst, Some(("/".to_string(), 96)));
    assert_eq!(
        m.hosts.iter().find(|r| r.name == "yankee").unwrap().badge,
        Badge::SignIn
    );
}

#[test]
fn groups_by_folder_with_counts() {
    let mut w = World::new();
    let docker = (FolderId::new(), "Docker Machines");
    let nested = (FolderId::new(), "Docker Machines / Edge");
    for (i, f) in [Some(docker), Some(docker), Some(nested), None]
        .into_iter()
        .enumerate()
    {
        let v = view(w.ws, &format!("h{i}"), f);
        let status = if i == 1 {
            HostStatus::NeedsSignIn
        } else {
            HostStatus::Up
        };
        w.samples.push(sample(v.host, NOW, status, None));
        w.hosts.push(v);
    }
    let down = view(w.ws, "h4", Some(docker));
    w.samples
        .push(sample(down.host, NOW, HostStatus::Down, None));
    w.samples
        .push(sample(down.host, NOW - 30_000, HostStatus::Down, None));
    w.hosts.push(down);
    let mut opts = Options::default();
    let m = build_with(&w.scope(), &w.hosts, &w.samples, &[], NOW, &opts);
    let g: Vec<(&str, usize, usize, usize, usize)> = m
        .groups
        .iter()
        .map(|g| {
            (
                g.title.as_str(),
                g.online,
                g.total,
                g.attention,
                g.rows.len(),
            )
        })
        .collect();
    assert_eq!(
        g,
        vec![
            ("Docker Machines", 2, 3, 2, 3),
            ("Docker Machines / Edge", 1, 1, 0, 1),
            ("Home", 1, 1, 0, 1),
        ]
    );
    // Collapsed state comes from the options.
    opts.folds.toggle(&m.groups[0].key);
    let m = build_with(&w.scope(), &w.hosts, &w.samples, &[], NOW, &opts);
    assert!(m.groups[0].collapsed && !m.groups[1].collapsed);
    // Groups that start collapsed: all are, but the one opened by hand.
    opts.folds = opnterm_core::folds::Folds {
        start_collapsed: true,
        ..Default::default()
    };
    opts.folds.toggle(&m.groups[1].key);
    let m = build_with(&w.scope(), &w.hosts, &w.samples, &[], NOW, &opts);
    assert!(m.groups[0].collapsed && !m.groups[1].collapsed && m.groups[2].collapsed);
    // A collapsed group still says what is wrong in it.
    let counts = group_counts(&m.groups[0]);
    assert_eq!(counts[0], ("2/3 online".to_string(), false));
    assert!(
        counts
            .iter()
            .any(|(t, red)| *red && t.ends_with("attention")),
        "{counts:?}"
    );
    opts.folds = Default::default();
    opts.grouping = Grouping::None;
    let m = build_with(&w.scope(), &w.hosts, &w.samples, &[], NOW, &opts);
    assert_eq!(m.groups.len(), 1);
    assert_eq!(m.groups[0].total, 5);
}

#[test]
fn filter_by_text_and_attention() {
    let mut w = World::new();
    w.add("web-1", Some(HostStatus::Up), Some(probe(1.0, 1, 1)));
    w.add("web-2", Some(HostStatus::NeedsSignIn), None);
    w.add("db", Some(HostStatus::Up), Some(probe(1.0, 1, 1)));
    let mut opts = Options {
        filter: Filter {
            text: "WEB".into(),
            attention_only: false,
        },
        ..Options::default()
    };
    let m = build_with(&w.scope(), &w.hosts, &w.samples, &[], NOW, &opts);
    assert_eq!(m.hosts.len(), 2);
    // Addresses match too.
    opts.filter.text = "db.lan".into();
    let m = build_with(&w.scope(), &w.hosts, &w.samples, &[], NOW, &opts);
    assert_eq!(m.hosts.len(), 1);
    opts.filter = Filter {
        text: String::new(),
        attention_only: true,
    };
    let m = build_with(&w.scope(), &w.hosts, &w.samples, &[], NOW, &opts);
    assert_eq!(m.hosts.len(), 1);
    assert_eq!(m.hosts[0].name, "web-2");
}

#[test]
fn summary_ignores_filter() {
    let mut w = World::new();
    w.add("web-1", Some(HostStatus::Up), None);
    w.add("web-2", Some(HostStatus::NeedsSignIn), None);
    w.add("db", Some(HostStatus::Up), None);
    let opts = Options {
        filter: Filter {
            text: "nothing matches".into(),
            attention_only: true,
        },
        ..Options::default()
    };
    let m = build_with(&w.scope(), &w.hosts, &w.samples, &[], NOW, &opts);
    assert!(m.hosts.is_empty());
    assert!(m.groups.is_empty());
    assert_eq!(m.summary.total, 3);
    assert_eq!(m.summary.online, 3);
    assert_eq!(m.summary.attention, 1);
    assert_eq!(m.attention.len(), 1);
}

#[test]
fn five_hundred_hosts_build_under_10ms() {
    let mut w = World::new();
    let folders: Vec<(FolderId, String)> = (0..25)
        .map(|i| (FolderId::new(), format!("Folder {i}")))
        .collect();
    for i in 0..500 {
        let f = &folders[i % folders.len()];
        let v = view(w.ws, &format!("host-{i}"), Some((f.0, f.1.as_str())));
        // Ten minutes of history per host, every 30 s.
        for k in 0..20 {
            let status = if i % 50 == 0 {
                HostStatus::Down
            } else {
                HostStatus::Up
            };
            w.samples.push(sample(
                v.host,
                NOW - k * 30_000,
                status,
                Some(probe((i % 100) as f32, (i % 97) as u64, (i % 91) as u64)),
            ));
        }
        w.hosts.push(v);
    }
    let activity: Vec<Activity> = (0..500)
        .map(|i| Activity {
            workspace: Some(w.ws),
            host: Some(w.hosts[i].host),
            at_ms: NOW - i as i64 * 1000,
            kind: "host_up".into(),
            detail: None,
        })
        .collect();
    let opts = Options {
        sort: HostSort::Status,
        ..Options::default()
    };
    // Warm up, then take the best of a few runs.
    let mut best = Duration::MAX;
    let mut m = None;
    for _ in 0..5 {
        let t = std::time::Instant::now();
        m = Some(build_with(
            &w.scope(),
            &w.hosts,
            &w.samples,
            &activity,
            NOW,
            &opts,
        ));
        best = best.min(t.elapsed());
    }
    let m = m.unwrap();
    assert_eq!(m.summary.total, 500);
    assert_eq!(m.hosts.len(), 500);
    assert_eq!(m.activity.len(), 50);
    #[cfg(not(debug_assertions))]
    assert!(best < Duration::from_millis(10), "took {best:?}");
    let _ = best;
}

#[test]
fn no_samples_shows_unknown() {
    let mut w = World::new();
    let h = w.add("new", None, None);
    let mut telnet = view(w.ws, "router", None);
    telnet.protocol = Protocol::Telnet;
    telnet.coverage = Coverage::NotChecked;
    // Even a stray sample does not make a not-checked host Down.
    w.samples
        .push(sample(telnet.host, NOW, HostStatus::Down, None));
    w.hosts.push(telnet);
    let mut rdp = view(w.ws, "desk", None);
    rdp.protocol = Protocol::Rdp;
    rdp.coverage = Coverage::StatusOnly;
    w.samples.push(sample(
        rdp.host,
        NOW,
        HostStatus::Up,
        Some(probe(99.0, 99, 99)),
    ));
    w.hosts.push(rdp);
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    let r = &m.hosts[0];
    assert_eq!(r.host, h);
    assert_eq!(r.status, HostStatus::Unknown);
    assert_eq!(r.badge, Badge::Unknown);
    assert_eq!((r.cpu, r.mem, r.age), (None, None, None));
    assert_eq!(m.hosts[1].badge, Badge::NotChecked);
    // Status only: no figures, no probe alerts.
    assert_eq!(m.hosts[2].badge, Badge::Reachable);
    assert_eq!(m.hosts[2].cpu, None);
    assert!(m.attention.is_empty());
    assert_eq!(m.summary.online, 1);

    // A first failed check of a new host: Unknown, not Down yet. A Down
    // read from the device store is the host's confirmed state.
    let mut w = World::new();
    let h = w.add("fresh", Some(HostStatus::Down), None);
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(m.hosts[0].badge, Badge::Unknown);
    assert!(m.attention.is_empty());
    let mut history = Vec::new();
    seed_history(&mut history, sample(h, NOW - 1000, HostStatus::Down, None));
    let m = build(&w.scope(), &w.hosts, &history, &[], NOW, HostSort::Default);
    assert_eq!(m.hosts[0].badge, Badge::Down);
}

/// Several checked hosts with the same history, through the history the
/// app keeps (`push_history`, `seed_history`).
fn hosts_with(w: &mut World, n: usize, steps: &[(i64, HostStatus, Option<ProbeResult>, bool)]) {
    for i in 0..n {
        let h = w.add(&format!("h{i}"), None, None);
        let mut history = Vec::new();
        for (at, status, p, stored) in steps {
            let s = sample(h, *at - i as i64, *status, p.clone());
            if *stored {
                seed_history(&mut history, s);
            } else {
                push_history(&mut history, s);
            }
        }
        w.samples.extend(history);
    }
}

/// The computer offline: rows show their last known state with its age and
/// a neutral badge, and there are no Down alerts.
fn device_offline_shows_last_values() {
    const MIN: i64 = 60_000;
    // Offline for 35 minutes, longer than the history kept.
    let mut w = World::new();
    let mut steps = vec![
        (
            NOW - 41 * MIN,
            HostStatus::Up,
            Some(probe(1.0, 1, 1)),
            false,
        ),
        (
            NOW - 40 * MIN,
            HostStatus::Up,
            Some(probe(1.0, 1, 1)),
            false,
        ),
    ];
    for k in (0..=70).rev() {
        // The collector's Down samples carry the last figures.
        steps.push((
            NOW - k * 30_000,
            HostStatus::Down,
            Some(probe(1.0, 1, 1)),
            false,
        ));
    }
    hosts_with(&mut w, 3, &steps);
    // Down long before the others: does not stop the rule.
    let gone = w.add("gone", None, None);
    let mut history = Vec::new();
    seed_history(
        &mut history,
        sample(gone, NOW - 90 * MIN, HostStatus::Down, None),
    );
    push_history(&mut history, sample(gone, NOW - 5, HostStatus::Down, None));
    w.samples.extend(history);
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert!(m.summary.offline);
    assert!(m.attention.is_empty());
    assert!(m.hosts.iter().all(|r| r.badge == Badge::LastKnown));
    assert_eq!(m.hosts[0].age.map(|a| a.as_secs() / 60), Some(40));
    // Last known figures, kept whole in the history.
    assert_eq!(m.hosts[0].mem, Some((GIB, 100 * GIB)));
    assert_eq!(m.hosts[3].age.map(|a| a.as_secs() / 60), Some(90));
    assert_eq!(m.hosts[3].cpu, None);

    // Restarted while offline: only stored Down samples (with the figures
    // they carry), then failing checks.
    let mut w = World::new();
    hosts_with(
        &mut w,
        3,
        &[
            (
                NOW - 20 * MIN,
                HostStatus::Down,
                Some(probe(7.0, 30, 40)),
                true,
            ),
            (
                NOW - 30_000,
                HostStatus::Down,
                Some(probe(7.0, 30, 40)),
                false,
            ),
            (NOW, HostStatus::Down, Some(probe(7.0, 30, 40)), false),
        ],
    );
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert!(m.summary.offline);
    assert!(m.attention.is_empty());
    let r = &m.hosts[0];
    assert_eq!(r.badge, Badge::LastKnown);
    assert_eq!(r.cpu, Some(7.0));
    assert_eq!(r.age.map(|a| a.as_secs() / 60), Some(20));

    // Two hosts down in the scope while a host of another workspace
    // answers: a real outage, with Down alerts.
    let mut w = World::new();
    let steps = [
        (NOW - 30_000, HostStatus::Down, None, false),
        (NOW, HostStatus::Down, None, false),
    ];
    hosts_with(&mut w, 2, &steps);
    let mut far = view(w.other, "far", None);
    far.workspace_name = "Work".into();
    w.samples
        .push(sample(far.host, NOW - 30_000, HostStatus::Down, None));
    w.samples
        .push(sample(far.host, NOW - 10_000, HostStatus::Up, None));
    w.hosts.push(far);
    let home = scope(&[w.ws]);
    let m = build(&home, &w.hosts, &w.samples, &[], NOW, HostSort::Default);
    assert!(!m.summary.offline);
    assert_eq!(m.attention.len(), 2);
    assert!(m.attention.iter().all(|a| a.kind == Attention::Down));

    // Five hosts refusing the connection at once: they answered, so the
    // network works. A real outage, with Down alerts.
    let mut w = World::new();
    for i in 0..5 {
        let h = w.add(&format!("r{i}"), None, None);
        for at in [NOW - 30_000 - i, NOW - i] {
            let mut s = sample(h, at, HostStatus::Down, None);
            s.refused = true;
            w.samples.push(s);
        }
    }
    let m = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert!(!m.summary.offline);
    assert_eq!(m.attention.len(), 5);
    assert!(m.hosts.iter().all(|r| r.badge == Badge::Down));

    // 500 hosts timing out 16 at a time over ~94 s: one round, offline.
    let limits = Limits::default();
    let round: Vec<Liveness> = (0..500)
        .map(|i| Liveness {
            down_since: Some(NOW - 94_000 + i * 188),
            last_answer: Some(NOW - 200_000),
        })
        .collect();
    assert!(device_offline(&round, NOW, limits));
    // Failures spread over far more than a round: not one event.
    let spread: Vec<Liveness> = (0..500)
        .map(|i| Liveness {
            down_since: Some(NOW - 1_000_000 + i * 2000),
            last_answer: Some(NOW - 2_000_000),
        })
        .collect();
    assert!(!device_offline(&spread, NOW, limits));
    // Fewer than three hosts never count as offline.
    assert!(!device_offline(&round[..2], NOW, limits));
}

#[test]
fn age_and_bytes_text() {
    assert_eq!(age_text(Duration::from_secs(5)), "just now");
    assert_eq!(age_text(Duration::from_secs(180)), "3 min ago");
    assert_eq!(age_text(Duration::from_secs(2 * 3600 + 5)), "2 h ago");
    assert_eq!(age_text(Duration::from_secs(30 * 3600)), "yesterday");
    assert_eq!(age_text(Duration::from_secs(3 * 86_400)), "3 days ago");
    assert_eq!(bytes_text(8 * GIB), "8.0 GiB");
    assert_eq!(bytes_text(3 * GIB + GIB / 10 + 1), "3.1 GiB");
    assert_eq!(bytes_text(1536 * GIB), "1.5 TiB");
    assert_eq!(bytes_text(0), "0.0 GiB");
}

#[test]
fn hosts_without_metrics_show_as_up_down_only_with_the_reason() {
    use opnterm_metrics::MetricsIssue;
    let mut w = World::new();
    let sw = w.add("switch", None, None);
    // Earlier figures (busy for minutes), then the probe found a switch CLI.
    for i in (2..12).rev() {
        w.samples.push(sample(
            sw,
            NOW - i * 30_000,
            HostStatus::Up,
            Some(probe(99.0, 95, 95)),
        ));
    }
    w.samples.push(HostSample {
        issue: Some(MetricsIssue::NoUnixShell),
        ..sample(sw, NOW - 1000, HostStatus::Up, None)
    });
    let build_now = |w: &World| {
        build(
            &w.scope(),
            &w.hosts,
            &w.samples,
            &[],
            NOW,
            HostSort::Default,
        )
    };
    let m = build_now(&w);
    let r = &m.hosts[0];
    // Like an up/down-only host: "Online", no figures, nothing to look at.
    assert_eq!(r.badge, Badge::Reachable);
    assert_eq!(r.badge.text(), "Online");
    assert_eq!(r.coverage, Coverage::StatusOnly);
    assert_eq!(
        (r.cpu, r.mem, r.disk_total, r.uptime),
        (None, None, None, None)
    );
    assert!(r.attention.is_empty());
    assert!(m.attention.is_empty());
    assert_eq!(m.summary.online, 1);
    assert_eq!(r.issue, Some(MetricsIssue::NoUnixShell));
    let why = r.explanation().unwrap();
    assert!(why.contains("command-line interface"), "{why}");
    assert!(why.starts_with("Up/down only"));

    // Down (twice in a row) is still Down, with the same quiet reason.
    for at in [NOW - 500, NOW - 100] {
        w.samples.push(HostSample {
            issue: Some(MetricsIssue::NoUnixShell),
            ..sample(sw, at, HostStatus::Down, None)
        });
    }
    let m = build_now(&w);
    assert_eq!(m.hosts[0].badge, Badge::Down);
    assert!(m.hosts[0].explanation().is_some());

    // Each reason says something different, in plain words.
    let texts: HashSet<&str> = [
        MetricsIssue::NoUnixShell,
        MetricsIssue::CommandRefused,
        MetricsIssue::TimedOut,
        MetricsIssue::NoCommonAlgorithm,
        MetricsIssue::ProxyCommand,
        MetricsIssue::BrokenRoute,
        MetricsIssue::Other,
    ]
    .into_iter()
    .map(opnterm_state::dashboard::issue_text)
    .collect();
    assert_eq!(texts.len(), 7);
    assert!(
        opnterm_state::dashboard::issue_text(MetricsIssue::NoCommonAlgorithm)
            .contains("legacy SSH")
    );

    // Metrics turned off for it: plain up/down, nothing to explain.
    w.hosts[0].coverage = Coverage::StatusOnly;
    w.samples.truncate(w.samples.len() - 2);
    let m = build_now(&w);
    assert_eq!(m.hosts[0].badge, Badge::Reachable);
    assert_eq!(m.hosts[0].issue, None);
    assert_eq!(m.hosts[0].explanation(), None);
}

fn build_now(w: &World) -> opnterm_state::dashboard::DashboardModel {
    build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    )
}

#[test]
fn a_host_with_metrics_off_and_a_full_disk_raises_nothing() {
    // An old stored sample at 100 % disk and 95 % memory (taken while
    // metrics were on): with metrics off now, no alert and not counted.
    let mut w = World::new();
    w.add("nas", Some(HostStatus::Up), Some(probe(10.0, 95, 100)));
    let m = build_now(&w);
    assert_eq!(m.summary.attention, 1, "alerts while metrics are on");
    w.hosts[0].coverage = Coverage::StatusOnly;
    let m = build_now(&w);
    assert!(m.hosts[0].attention.is_empty());
    assert_eq!(m.summary.attention, 0);
    assert!(m.attention.is_empty());
}

#[test]
fn an_ignored_mount_raises_no_alert() {
    let mut w = World::new();
    w.add("router", Some(HostStatus::Up), Some(probe(10.0, 10, 100)));
    assert_eq!(build_now(&w).summary.attention, 1);
    w.hosts[0].ignore_mounts = vec!["/".into()];
    let m = build_now(&w);
    assert_eq!(m.summary.attention, 0);
    assert!(m.hosts[0].attention.is_empty());
}

#[test]
fn the_same_machine_in_two_workspaces_is_one_row_in_all() {
    let mut w = World::new();
    let nas = w.add("nas", Some(HostStatus::Down), None);
    w.samples
        .push(sample(nas, NOW - 31_000, HostStatus::Down, None));
    let mut copy = view(w.other, "nas", None);
    copy.workspace_name = "Work".into();
    copy.same_as = Some(nas);
    let copy_id = copy.host;
    w.hosts.push(copy);
    w.samples
        .push(sample(copy_id, NOW - 1000, HostStatus::Down, None));
    w.samples
        .push(sample(copy_id, NOW - 31_000, HostStatus::Down, None));
    let all = build(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(all.summary.total, 1);
    assert_eq!(all.summary.attention, 1);
    assert_eq!(all.attention.len(), 1);
    assert_eq!(all.hosts.len(), 1);
    assert_eq!(all.hosts[0].host, nas);
    assert_eq!(all.hosts[0].also_in, vec!["Work".to_string()]);
    // One workspace alone: its own copy, nothing else.
    let work = build(
        &scope(&[w.other]),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        HostSort::Default,
    );
    assert_eq!(work.hosts.len(), 1);
    assert_eq!(work.hosts[0].host, copy_id);
    assert!(work.hosts[0].also_in.is_empty());
}

#[test]
fn view_keys_round_trip_and_read_old_web_values() {
    for v in DashboardView::ALL {
        assert_eq!(DashboardView::from_key(v.key()), v);
    }
    assert_eq!(DashboardView::from_key("cards"), DashboardView::Blocks);
    assert_eq!(DashboardView::from_key("table"), DashboardView::List);
    assert_eq!(DashboardView::from_key("x"), DashboardView::Blocks);
    assert_eq!(DashboardView::Attention.label(), "Attention first");
}

#[test]
fn prefs_keep_view() {
    let p = DashboardPrefs {
        view: DashboardView::List,
        ..DashboardPrefs::default()
    };
    let back = DashboardPrefs::from_json(Some(&p.to_json()));
    assert_eq!(back.view, DashboardView::List);
    let mut old = p.to_json();
    old.as_object_mut().unwrap().remove("view");
    assert_eq!(
        DashboardPrefs::from_json(Some(&old)).view,
        DashboardView::Blocks
    );
}

fn up_probe() -> ProbeResult {
    let mut p = probe(12.7, 23, 42);
    p.docker = DockerState::Containers(vec![
        Container {
            name: "a".into(),
            state: ContainerState::Running,
        },
        Container {
            name: "b".into(),
            state: ContainerState::Healthy,
        },
    ]);
    p.uptime_secs = Some(11 * 86_400 + 5);
    p
}

#[test]
fn card_rings_and_texts() {
    let mut w = World::new();
    w.add("web", Some(HostStatus::Up), Some(up_probe()));
    let m = build_now(&w);
    let c = host_card(&m.hosts[0], Vec::new());
    let pcts: Vec<_> = c.rings.iter().map(|r| r.percent).collect();
    assert_eq!(pcts, [Some(12), Some(23), Some(42)]);
    let labels: Vec<_> = c.rings.iter().map(|r| r.label).collect();
    assert_eq!(labels, ["CPU", "MEM", "DISK"]);
    assert_eq!(c.docker_text.as_deref(), Some("Docker 2"));
    assert_eq!(c.uptime_text.as_deref(), Some("11d"));
    assert_eq!(c.status_text, "Up");
    assert!(!c.attention);

    // Two failed checks in a row: Down.
    let mut w = World::new();
    let id = w.add("gone", None, None);
    w.samples
        .push(sample(id, NOW - 3000, HostStatus::Down, None));
    w.samples
        .push(sample(id, NOW - 1000, HostStatus::Down, None));
    let m = build_now(&w);
    let c = host_card(&m.hosts[0], Vec::new());
    assert_eq!(c.status_text, "Not answering");
    assert!(c.attention);

    // No metrics yet: empty rings, not 0 %.
    let mut w = World::new();
    w.add("new", None, None);
    let m = build_now(&w);
    let c = host_card(&m.hosts[0], Vec::new());
    assert!(c.rings.iter().all(|r| r.percent.is_none()));
    assert_eq!(c.docker_text, None);
}

#[test]
fn attention_gives_a_short_status() {
    let mut w = World::new();
    w.add("full", Some(HostStatus::Up), Some(probe(10.0, 10, 100)));
    let m = build_now(&w);
    assert_eq!(host_card(&m.hosts[0], Vec::new()).status_text, "Disk full");
}

#[test]
fn disk_ring_skips_ignored_mounts() {
    let mut w = World::new();
    let mut p = probe(10.0, 10, 100);
    p.disks[1].used_kib = 30 * GIB;
    w.add("router", Some(HostStatus::Up), Some(p));
    let m = build_now(&w);
    assert_eq!(
        host_card(&m.hosts[0], Vec::new()).rings[2].percent,
        Some(100)
    );
    w.hosts[0].ignore_mounts = vec!["/".into()];
    // "/" hides every mount; with nothing left the ring is empty.
    let m = build_now(&w);
    assert_eq!(host_card(&m.hosts[0], Vec::new()).rings[2].percent, None);
    w.hosts[0].ignore_mounts = vec!["/boot/".into()];
    let m = build_now(&w);
    assert_eq!(
        host_card(&m.hosts[0], Vec::new()).rings[2].percent,
        Some(100)
    );
    // Ignore the full one by type instead: the next fullest shows.
    w.hosts[0].ignore_mounts = vec!["SquashFS".into()];
    let mut p = probe(10.0, 10, 100);
    p.disks[0].fs_type = Some("squashfs".into());
    p.disks[1].used_kib = 30 * GIB;
    w.samples = vec![sample(w.hosts[0].host, NOW - 1000, HostStatus::Up, Some(p))];
    let m = build_now(&w);
    assert_eq!(m.hosts[0].disk_worst.as_ref().map(|d| d.1), Some(30));
}

#[test]
fn main_mount_drives_disk_ring() {
    let mut w = World::new();
    let mut p = probe(10.0, 10, 90);
    p.disks[1].used_kib = 30 * GIB;
    w.add("nas", Some(HostStatus::Up), Some(p));
    let ring = |w: &World| host_card(&build_now(w).hosts[0], Vec::new()).rings[2].percent;
    // Without a main mount: the fullest.
    assert_eq!(ring(&w), Some(90));
    // A main mount that is reported shows instead (a trailing slash is fine).
    w.hosts[0].main_mount = Some("/boot/".into());
    assert_eq!(ring(&w), Some(30));
    // Even one on the ignore list: the user named it.
    w.hosts[0].ignore_mounts = vec!["/boot".into()];
    assert_eq!(ring(&w), Some(30));
    // One the sample does not have falls back to the fullest.
    w.hosts[0].main_mount = Some("/gone".into());
    assert_eq!(ring(&w), Some(90));
}

#[test]
fn attention_first_moves_hosts_out_of_groups() {
    let mut w = World::new();
    w.add("a-ok", Some(HostStatus::Up), Some(probe(5.0, 10, 10)));
    w.add("b-full", Some(HostStatus::Up), Some(probe(5.0, 10, 100)));
    w.add("c-ok", Some(HostStatus::Up), Some(probe(5.0, 10, 10)));
    let gone = w.add("d-down", None, None);
    w.samples
        .push(sample(gone, NOW - 3000, HostStatus::Down, None));
    w.samples
        .push(sample(gone, NOW - 1000, HostStatus::Down, None));
    w.add("e-ok", Some(HostStatus::Up), Some(probe(5.0, 10, 10)));
    let m = build_with(
        &w.scope(),
        &w.hosts,
        &w.samples,
        &[],
        NOW,
        &Options::default(),
    );
    let (urgent, groups) = attention_first(&m);
    let names: Vec<_> = urgent.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["d-down", "b-full"], "Status order");
    let rest: Vec<_> = groups
        .iter()
        .flat_map(|g| g.rows.iter().map(|r| r.name.as_str()))
        .collect();
    assert_eq!(rest, ["a-ok", "c-ok", "e-ok"]);
    assert_eq!(groups[0].total, 5, "group counts stay whole");
}

#[test]
fn summary_line_text() {
    let s = opnterm_state::dashboard::Summary {
        online: 14,
        total: 16,
        attention: 4,
        ..Default::default()
    };
    assert_eq!(
        summary_line(&s, Some(Duration::from_secs(12))),
        "14 / 16 hosts online \u{b7} 4 need attention \u{b7} 12 s since last update"
    );
    let one = opnterm_state::dashboard::Summary { attention: 1, ..s };
    assert_eq!(
        summary_line(&one, None),
        "14 / 16 hosts online \u{b7} 1 needs attention"
    );
}

#[test]
fn view_menu_marks_current() {
    let prefs = DashboardPrefs {
        view: DashboardView::Attention,
        grouping: Grouping::Workspace,
        sort: HostSort::Cpu,
        ..DashboardPrefs::default()
    };
    let menu = view_menu(&prefs);
    let checked: Vec<_> = menu.iter().filter(|(_, c)| *c).map(|(i, _)| *i).collect();
    assert_eq!(
        checked,
        [
            ViewMenuItem::View(DashboardView::Attention),
            ViewMenuItem::Group(Grouping::Workspace),
            ViewMenuItem::Sort(HostSort::Cpu),
        ]
    );
    let items: Vec<_> = menu.iter().map(|(i, _)| *i).collect();
    assert_eq!(items.len(), 3 + 3 + 7 + 5);
    assert_eq!(items[0], ViewMenuItem::View(DashboardView::Blocks));
    assert_eq!(items[3], ViewMenuItem::Group(Grouping::Folder));
    assert_eq!(items[6], ViewMenuItem::Sort(HostSort::Default));
    assert_eq!(
        items[13..],
        [
            ViewMenuItem::Compact(true),
            ViewMenuItem::StartCollapsed(true),
            ViewMenuItem::CollapseAll,
            ViewMenuItem::ExpandAll,
            ViewMenuItem::Columns,
        ]
    );
    let on = DashboardPrefs {
        compact: true,
        ..prefs
    };
    assert!(view_menu(&on).contains(&(ViewMenuItem::Compact(false), true)));
}
