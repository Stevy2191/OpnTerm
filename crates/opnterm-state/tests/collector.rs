// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::{HashMap, HashSet};

use opnterm_core::ids::HostId;
use opnterm_core::model::Protocol;
use opnterm_metrics::{HostSample, HostStatus, ProbeError, SampleSource};
use opnterm_state::{Collector, Job, Limits, Polled};

const S: i64 = 1000;

fn polled(protocol: Protocol, metrics: bool) -> Polled {
    Polled {
        host: HostId::new(),
        address: "10.0.0.1".into(),
        port: protocol.default_port().unwrap_or(22),
        protocol,
        metrics,
        // The built-in "Status checks" default, as the desktop passes it:
        // on, at the Dashboard's metrics interval.
        status_check_secs: Some(0),
    }
}

fn ssh(n: usize) -> Vec<Polled> {
    (0..n).map(|_| polled(Protocol::Ssh, true)).collect()
}

fn ok(job: Job, now: i64) -> Result<HostSample, ProbeError> {
    Ok(HostSample {
        refused: false,
        host: job.host(),
        at_ms: now,
        source: SampleSource::App,
        status: HostStatus::Up,
        rtt_ms: Some(1),
        probe: None,
        issue: None,
    })
}

fn collector(hosts: Vec<Polled>) -> Collector {
    let mut c = Collector::new(Limits::default());
    c.set_hosts(hosts);
    c
}

/// The highest parallel limits, so they cannot hide a burst.
fn wide(hosts: Vec<Polled>) -> Collector {
    let mut c = Collector::new(Limits {
        status_parallel: 64,
        metrics_parallel: 16,
        ..Limits::default()
    });
    c.set_hosts(hosts);
    c
}

/// Steps the clock a second at a time from `from` to `to` (inclusive),
/// finishing every job at once. Returns each job with when it started.
fn run_instant(c: &mut Collector, from: i64, to: i64) -> Vec<(i64, Job)> {
    let mut log = Vec::new();
    let mut t = from;
    while t <= to {
        for job in c.due(t) {
            log.push((t, job));
            c.done(job, ok(job, t), t);
        }
        t += S;
    }
    log
}

fn times(log: &[(i64, Job)], job: Job) -> Vec<i64> {
    log.iter()
        .filter(|(_, j)| *j == job)
        .map(|(t, _)| *t)
        .collect()
}

fn diffs(t: &[i64]) -> Vec<i64> {
    t.windows(2).map(|w| w[1] - w[0]).collect()
}

#[test]
fn schedules_status_30s_metrics_60s() {
    let hosts = ssh(1);
    let id = hosts[0].host;
    let mut c = collector(hosts);
    let log = run_instant(&mut c, 0, 300 * S);
    let status = times(&log, Job::Status(id));
    let metrics = times(&log, Job::Metrics(id));
    assert!(status.len() >= 9, "{status:?}");
    assert!(metrics.len() >= 4, "{metrics:?}");
    assert!(diffs(&status).iter().all(|d| *d == 30 * S), "{status:?}");
    assert!(diffs(&metrics).iter().all(|d| *d == 60 * S), "{metrics:?}");
    // The first round starts within the first interval (the ticks are a
    // second apart, so an offset just under the interval runs on the tick
    // that ends it).
    assert!(
        status[0] <= 30 * S && metrics[0] <= 60 * S,
        "{status:?} {metrics:?}"
    );
}

#[test]
fn spread_over_interval() {
    let hosts = ssh(120);
    let ids: Vec<HostId> = hosts.iter().map(|p| p.host).collect();
    let mut c = wide(hosts);
    let log = run_instant(&mut c, 0, 30 * S);
    let mut per_second: HashMap<i64, usize> = HashMap::new();
    let mut checked = HashSet::new();
    for (t, job) in &log {
        if let Job::Status(h) = job {
            *per_second.entry(*t).or_default() += 1;
            checked.insert(*h);
        }
    }
    // Every host is checked in the first interval, a few at a time
    // (about 4 a second), not all at :00.
    assert_eq!(checked.len(), ids.len());
    assert!(per_second.len() >= 20, "{per_second:?}");
    assert!(per_second.values().all(|n| *n <= 16), "{per_second:?}");
}

#[test]
fn concurrency_caps_separate() {
    let mut hosts: Vec<Polled> = (0..17).map(|_| polled(Protocol::Telnet, true)).collect();
    // 5 of the 17 are SSH hosts with metrics: 17 checks, 5 probes.
    for p in hosts.iter_mut().take(5) {
        p.protocol = Protocol::Ssh;
        p.port = 22;
    }
    let mut c = collector(hosts);
    let mut running: Vec<Job> = Vec::new();
    let mut t = 0;
    while t <= 120 * S {
        running.extend(c.due(t));
        t += S;
    }
    let status: Vec<Job> = running
        .iter()
        .copied()
        .filter(|j| matches!(j, Job::Status(_)))
        .collect();
    let metrics: Vec<Job> = running
        .iter()
        .copied()
        .filter(|j| matches!(j, Job::Metrics(_)))
        .collect();
    assert_eq!(status.len(), 16);
    assert_eq!(metrics.len(), 4);
    assert_eq!(c.in_flight(), (16, 4));
    // Finishing a probe frees a probe slot only, and a check a check slot.
    c.done(metrics[0], ok(metrics[0], t), t);
    let next = c.due(t);
    assert_eq!(next.len(), 1);
    assert!(matches!(next[0], Job::Metrics(_)));
    assert_ne!(next[0], metrics[0]);
    c.done(status[0], ok(status[0], t), t);
    let next = c.due(t);
    assert_eq!(next.len(), 1);
    assert!(matches!(next[0], Job::Status(_)));
    assert_ne!(next[0], status[0]);
}

#[test]
fn limits_clamped() {
    let low = Limits {
        status_interval_s: 0,
        metrics_interval_s: 1,
        status_parallel: 0,
        metrics_parallel: 0,
    };
    assert_eq!(
        low.clamped(),
        Limits {
            status_interval_s: 10,
            metrics_interval_s: 30,
            status_parallel: 1,
            metrics_parallel: 1,
        }
    );
    let high = Limits {
        status_interval_s: 10_000,
        metrics_interval_s: 10_000,
        status_parallel: 255,
        metrics_parallel: 255,
    };
    let mut c = Collector::new(Limits::default());
    c.set_limits(high);
    assert_eq!(
        c.limits(),
        Limits {
            status_interval_s: 300,
            metrics_interval_s: 600,
            status_parallel: 64,
            metrics_parallel: 16,
        }
    );
    assert_eq!(
        Limits::default(),
        Limits {
            status_interval_s: 30,
            metrics_interval_s: 60,
            status_parallel: 16,
            metrics_parallel: 4,
        }
    );
    assert_eq!(Collector::new(low).limits(), low.clamped());
}

#[test]
fn more_hosts_than_fit_are_all_checked() {
    // 300 hosts, 16 checks at a time, each taking 3 s: 160 fit in 30 s.
    let hosts: Vec<Polled> = (0..300).map(|_| polled(Protocol::Rdp, false)).collect();
    let ids: Vec<HostId> = hosts.iter().map(|p| p.host).collect();
    let mut c = collector(hosts);
    let mut pending: Vec<(i64, Job)> = Vec::new();
    let mut checked: HashMap<HostId, usize> = HashMap::new();
    let mut t = 0;
    // Six intervals.
    while t < 180 * S {
        let (finished, rest): (Vec<_>, Vec<_>) =
            pending.into_iter().partition(|(end, _)| *end <= t);
        pending = rest;
        for (_, job) in finished {
            c.done(job, ok(job, t), t);
        }
        for job in c.due(t) {
            *checked.entry(job.host()).or_default() += 1;
            pending.push((t + 3 * S, job));
        }
        assert!(pending.len() <= 16);
        t += S;
    }
    // About 960 checks for 300 hosts: each is checked again and again,
    // none is starved.
    let least = ids
        .iter()
        .map(|id| checked.get(id).copied().unwrap_or(0))
        .min()
        .unwrap_or(0);
    assert!(least >= 3, "a host was checked only {least} times");
    let most = checked.values().copied().max().unwrap_or(0);
    assert!(most <= 4, "a host was checked {most} times");
}

#[test]
fn no_overlap_per_host() {
    let hosts = ssh(1);
    let id = hosts[0].host;
    let mut c = collector(hosts);
    let mut started: Vec<(i64, Job)> = Vec::new();
    let mut t = 0;
    while t <= 600 * S {
        started.extend(c.due(t).into_iter().map(|j| (t, j)));
        t += S;
    }
    // Never reported back: one of each, however long it takes.
    assert_eq!(times(&started, Job::Status(id)).len(), 1);
    assert_eq!(times(&started, Job::Metrics(id)).len(), 1);
    // Once done, the next one follows.
    c.done(Job::Metrics(id), ok(Job::Metrics(id), t), t);
    let log = run_instant(&mut c, t, t + 61 * S);
    assert!(!times(&log, Job::Metrics(id)).is_empty());
}

#[test]
fn backoff_and_reset() {
    let p = polled(Protocol::Telnet, false);
    let id = p.host;
    let mut c = collector(vec![p]);
    let job = Job::Status(id);
    // Runs the clock until the next check of the host and answers it.
    let mut t = 0;
    let mut next_check = |c: &mut Collector, result: Result<(), ProbeError>| -> i64 {
        loop {
            if c.due(t).contains(&job) {
                let at = t;
                c.done(job, result.map(|()| ok(job, at).unwrap()), at);
                t += S;
                return at;
            }
            t += S;
            assert!(t < 3600 * S, "no check");
        }
    };
    let first = next_check(&mut c, Err(ProbeError::Unreachable));
    let mut at = vec![first];
    for _ in 0..5 {
        at.push(next_check(&mut c, Err(ProbeError::Unreachable)));
    }
    assert_eq!(diffs(&at), vec![60 * S, 120 * S, 240 * S, 300 * S, 300 * S]);
    // A success resets: the next check after it is an interval away again.
    let last = next_check(&mut c, Ok(()));
    assert_eq!(last - at[5], 300 * S);
    let a = next_check(&mut c, Ok(()));
    let b = next_check(&mut c, Ok(()));
    assert!((29 * S..=31 * S).contains(&(a - last)), "{}", a - last);
    assert_eq!(b - a, 30 * S);
    // And the next failure starts again at 60 s.
    let d = next_check(&mut c, Err(ProbeError::NeedsSignIn));
    let e = next_check(&mut c, Ok(()));
    assert_eq!(e - d, 60 * S);
}

/// Jobs started in each second.
fn per_second(log: &[(i64, Job)]) -> HashMap<i64, usize> {
    let mut m = HashMap::new();
    for (t, _) in log {
        *m.entry(*t).or_default() += 1;
    }
    m
}

#[test]
fn wake_does_not_burst() {
    let hosts = ssh(100);
    let mut c = wide(hosts);
    let mut t = 120 * S;
    run_instant(&mut c, 0, t);
    // Locked and asleep for two hours.
    c.pause();
    assert!(c.due(t).is_empty());
    t += 2 * 3600 * S;
    c.resume(t);
    let log = run_instant(&mut c, t, t + 60 * S);
    let busiest = per_second(&log).values().copied().max().unwrap_or(0);
    assert!(busiest <= 20, "burst of {busiest} on wake");
    // The first round after wake still checks every host within an interval.
    let checked: HashSet<HostId> = log
        .iter()
        .filter(|(at, j)| matches!(j, Job::Status(_)) && *at <= t + 30 * S)
        .map(|(_, j)| j.host())
        .collect();
    assert_eq!(checked.len(), 100);
    let probed: HashSet<HostId> = log
        .iter()
        .filter(|(_, j)| matches!(j, Job::Metrics(_)))
        .map(|(_, j)| j.host())
        .collect();
    assert_eq!(probed.len(), 100);

    // A sleep without a lock (no pause) does not burst either.
    let t = t + 60 * S + 3 * 3600 * S;
    let log = run_instant(&mut c, t, t + 30 * S);
    let busiest = per_second(&log).values().copied().max().unwrap_or(0);
    assert!(busiest <= 20, "burst of {busiest} after an unlocked sleep");
}

#[test]
fn metrics_off_means_status_only() {
    let off = polled(Protocol::Ssh, false);
    let telnet = polled(Protocol::Telnet, true);
    let rdp = polled(Protocol::Rdp, true);
    let (off_id, telnet_id, rdp_id) = (off.host, telnet.host, rdp.host);
    let mut c = collector(vec![off.clone(), telnet.clone(), rdp.clone()]);
    let log = run_instant(&mut c, 0, 180 * S);
    assert!(log.iter().all(|(_, j)| matches!(j, Job::Status(_))));
    for id in [off_id, telnet_id, rdp_id] {
        assert!(times(&log, Job::Status(id)).len() >= 5);
    }
    // Turned on: probes start, the check keeps its schedule.
    let on = Polled {
        metrics: true,
        ..off
    };
    c.set_hosts(vec![on, telnet, rdp]);
    let log = run_instant(&mut c, 181 * S, 300 * S);
    assert!(!times(&log, Job::Metrics(off_id)).is_empty());
    assert!(times(&log, Job::Metrics(telnet_id)).is_empty());
}

#[test]
fn status_checks_off_means_tcp_only() {
    let mut p = polled(Protocol::Ssh, true);
    p.status_check_secs = None;
    let id = p.host;
    let mut c = collector(vec![p]);
    let log = run_instant(&mut c, 0, 600 * S);
    assert!(times(&log, Job::Status(id)).len() >= 15);
    assert!(
        times(&log, Job::Metrics(id)).is_empty(),
        "no sign-in when status checks are off"
    );
}

#[test]
fn status_checks_follow_the_hosts_interval() {
    let mut p = polled(Protocol::Ssh, true);
    p.status_check_secs = Some(300);
    let id = p.host;
    let mut c = collector(vec![p.clone()]);
    let log = run_instant(&mut c, 0, 1500 * S);
    let metrics = times(&log, Job::Metrics(id));
    assert!(metrics.len() >= 4, "{metrics:?}");
    assert!(diffs(&metrics).iter().all(|d| *d == 300 * S), "{metrics:?}");
    // The up/down check keeps the Dashboard's interval.
    assert!(
        diffs(&times(&log, Job::Status(id)))
            .iter()
            .all(|d| *d == 30 * S)
    );
    // Never faster than the Dashboard's own interval.
    p.status_check_secs = Some(10);
    let mut c = collector(vec![p]);
    let log = run_instant(&mut c, 0, 600 * S);
    assert!(
        diffs(&times(&log, Job::Metrics(id)))
            .iter()
            .all(|d| *d == 60 * S)
    );
}

#[test]
fn only_a_set_interval_slows_the_host_down() {
    use opnterm_core::inherit::{Source, Sourced};
    use opnterm_state::collector::status_check_for;
    let at = |value, source| status_check_for(&Sourced { value, source });
    // The built-in default follows the Dashboard (a 30 s Dashboard stays 30 s).
    assert_eq!(at(Some(60), Source::App), Some(0));
    // Set anywhere above it, the interval applies.
    assert_eq!(at(Some(60), Source::Workspace), Some(60));
    assert_eq!(at(Some(300), Source::Host), Some(300));
    // Off stays off wherever it comes from.
    assert_eq!(at(None, Source::App), None);
    assert_eq!(at(None, Source::Host), None);
    let mut p = polled(Protocol::Ssh, true);
    p.status_check_secs = at(Some(60), Source::App);
    let id = p.host;
    let mut c = collector(vec![p]);
    c.set_limits(Limits {
        metrics_interval_s: 30,
        ..Limits::default()
    });
    let log = run_instant(&mut c, 0, 600 * S);
    let metrics = times(&log, Job::Metrics(id));
    assert!(diffs(&metrics).iter().all(|d| *d == 30 * S), "{metrics:?}");
}

#[test]
fn lock_stops_polling() {
    let hosts = ssh(20);
    let mut c = collector(hosts);
    let mut running: Vec<Job> = Vec::new();
    let mut t = 0;
    while t < 30 * S {
        running.extend(c.due(t));
        t += S;
    }
    assert!(!running.is_empty());
    c.pause();
    assert!(c.is_paused());
    // Nothing new while locked, however long; jobs in flight still finish.
    for job in running {
        c.done(job, Err(ProbeError::Failed), t);
    }
    assert_eq!(c.in_flight(), (0, 0));
    while t < 900 * S {
        assert!(c.due(t).is_empty());
        t += S;
    }
    c.resume(t);
    let log = run_instant(&mut c, t, t + 60 * S);
    assert!(!log.is_empty());
}

#[test]
fn removed_hosts_stop_and_their_jobs_still_count() {
    let hosts = ssh(2);
    let (a, b) = (hosts[0].clone(), hosts[1].clone());
    let mut c = Collector::new(Limits {
        status_parallel: 1,
        ..Limits::default()
    });
    c.set_hosts(hosts);
    let mut running = Vec::new();
    let mut t = 0;
    while running.iter().all(|j| !matches!(j, Job::Status(_))) {
        running.extend(c.due(t));
        t += S;
    }
    let first = *running
        .iter()
        .find(|j| matches!(j, Job::Status(_)))
        .unwrap();
    let keep = if first.host() == a.host { b } else { a };
    c.set_hosts(vec![keep.clone()]);
    // The removed host's check still holds the only slot.
    assert!(
        c.due(t + 40 * S)
            .iter()
            .all(|j| !matches!(j, Job::Status(_)))
    );
    c.done(first, Err(ProbeError::Failed), t + 40 * S);
    let log = run_instant(&mut c, t + 41 * S, t + 80 * S);
    assert!(log.iter().all(|(_, j)| j.host() == keep.host));
    assert!(!times(&log, Job::Status(keep.host)).is_empty());
}

#[test]
fn slow_ticks_still_check_every_host() {
    // The window's timer throttled (App Nap): a call every 11 s with a
    // 10 s interval, for an hour.
    let hosts: Vec<Polled> = (0..60).map(|_| polled(Protocol::Rdp, false)).collect();
    let ids: Vec<HostId> = hosts.iter().map(|p| p.host).collect();
    let mut c = Collector::new(Limits {
        status_interval_s: 10,
        status_parallel: 64,
        ..Limits::default()
    });
    c.set_hosts(hosts);
    let mut checked: HashMap<HostId, usize> = HashMap::new();
    let mut ticks = 0;
    let mut t = 0;
    while t <= 3600 * S {
        for job in c.due(t) {
            *checked.entry(job.host()).or_default() += 1;
            c.done(job, ok(job, t), t);
        }
        ticks += 1;
        t += 11 * S;
    }
    // Close to once a call (it cannot be more often than that), not once
    // every other call.
    for id in &ids {
        let n = checked.get(id).copied().unwrap_or(0);
        assert!(n * 100 >= ticks * 85, "checked {n} times in {ticks} calls");
    }
}

#[test]
fn sign_in_failures_park_metrics() {
    let hosts = ssh(3);
    let (a, b, k) = (hosts[0].host, hosts[1].host, hosts[2].host);
    let mut c = collector(hosts.clone());
    let mut t = 0;
    let mut probes: HashMap<HostId, usize> = HashMap::new();
    let mut status: HashMap<HostId, usize> = HashMap::new();
    while t <= 3600 * S {
        for job in c.due(t) {
            let result = match job {
                Job::Metrics(h) if h == a => Err(ProbeError::NeedsSignIn),
                Job::Metrics(h) if h == k => Err(ProbeError::HostKeyChanged),
                _ => ok(job, t),
            };
            match job {
                Job::Metrics(h) => *probes.entry(h).or_default() += 1,
                Job::Status(h) => *status.entry(h).or_default() += 1,
            }
            c.done(job, result, t);
        }
        t += S;
    }
    // One sign-in each in an hour, not one every few minutes.
    assert_eq!(probes.get(&a), Some(&1));
    assert_eq!(probes.get(&k), Some(&1));
    assert!(probes.get(&b).copied().unwrap_or(0) >= 59);
    assert!(c.is_parked(a) && c.is_parked(k) && !c.is_parked(b));
    // Up/down checks go on.
    for h in [a, b, k] {
        assert!(status.get(&h).copied().unwrap_or(0) >= 119);
    }
    // Other failures do not park.
    let p = polled(Protocol::Ssh, true);
    let mut d = collector(vec![p.clone()]);
    let mut u = 0;
    let mut n = 0;
    while u <= 1800 * S {
        for job in d.due(u) {
            if matches!(job, Job::Metrics(_)) {
                n += 1;
                d.done(job, Err(ProbeError::Unreachable), u);
            } else {
                d.done(job, ok(job, u), u);
            }
        }
        u += S;
    }
    assert!(n >= 5 && !d.is_parked(p.host));

    // Unparked (its data changed): probes start again within an interval.
    c.unpark(a);
    assert!(!c.is_parked(a));
    let log = run_instant(&mut c, t, t + 61 * S);
    assert!(!times(&log, Job::Metrics(a)).is_empty());
    assert!(times(&log, Job::Metrics(k)).is_empty());
    // A host kept by set_hosts stays parked; turning metrics off and on
    // unparks it.
    c.set_hosts(hosts.clone());
    assert!(c.is_parked(k));
    let mut off = hosts.clone();
    off[2].metrics = false;
    c.set_hosts(off);
    assert!(!c.is_parked(k));
    // Parked by hand (a broken route): no probes.
    c.set_hosts(hosts);
    c.park(b);
    let t = t + 62 * S;
    let log = run_instant(&mut c, t, t + 300 * S);
    assert!(times(&log, Job::Metrics(b)).is_empty());
    assert!(!times(&log, Job::Status(b)).is_empty());
}

#[test]
fn hosts_without_metrics_are_parked_for_a_while() {
    use opnterm_state::collector::METRICS_RETRY_MS;
    let hosts = ssh(2);
    let (sw, linux) = (hosts[0].host, hosts[1].host);
    let mut c = collector(hosts);
    let mut t = 0;
    let mut probes: HashMap<HostId, usize> = HashMap::new();
    let mut status = 0;
    // Two hours: the switch answers every probe with a CLI, as the runner
    // does it (done, then parked until the retry time).
    while t <= 7200 * S {
        for job in c.due(t) {
            match job {
                Job::Metrics(h) if h == sw => {
                    *probes.entry(h).or_default() += 1;
                    c.done(job, Err(ProbeError::NoUnixShell), t);
                    c.park_until(h, t + METRICS_RETRY_MS);
                    assert_eq!(c.parked_until(h), Some(t + METRICS_RETRY_MS));
                }
                Job::Metrics(h) => {
                    *probes.entry(h).or_default() += 1;
                    c.done(job, ok(job, t), t);
                }
                Job::Status(h) => {
                    if h == sw {
                        status += 1;
                    }
                    c.done(job, ok(job, t), t);
                }
            }
        }
        t += S;
    }
    // About one sign-in every 30 minutes, not one a minute.
    let n = probes.get(&sw).copied().unwrap_or(0);
    assert!((4..=5).contains(&n), "{n}");
    assert!(probes.get(&linux).copied().unwrap_or(0) >= 119);
    // Up/down checks go on.
    assert!(status >= 239);
    // Changing the limits does not cut the wait short. (Park it afresh:
    // where the last retry fell depends on the host's random spread, so
    // the earlier park may already have run out at the end of the loop.)
    c.park_until(sw, t + METRICS_RETRY_MS);
    c.set_limits(Limits {
        metrics_interval_s: 30,
        ..Limits::default()
    });
    let until = c.parked_until(sw).unwrap();
    assert!(until > t);
    let log = run_instant(&mut c, t, until - S);
    assert!(times(&log, Job::Metrics(sw)).is_empty());
    // Unparked (its connection data changed): tried again within an
    // interval, and no longer parked once it worked.
    c.park_until(sw, until + METRICS_RETRY_MS);
    c.unpark(sw);
    assert_eq!(c.parked_until(sw), None);
    let log = run_instant(&mut c, until, until + 31 * S);
    assert!(!times(&log, Job::Metrics(sw)).is_empty());
    assert_eq!(c.parked_until(sw), None);
}
