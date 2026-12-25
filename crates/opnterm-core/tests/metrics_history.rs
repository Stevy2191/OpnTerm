// SPDX-License-Identifier: GPL-3.0-or-later
//! The device-local metrics history and latest host detail.
use opnterm_core::ids::*;
use opnterm_core::metrics_history::{
    HistoryPoint, KEEP_FOR_MS, MINUTE_AVERAGES_FOR_MS, MINUTE_MS, RAW_FOR_MS, TEN_MINUTES_MS,
    downsample,
};
use opnterm_core::metrics_store::NewActivity;
use opnterm_core::model::*;
use opnterm_core::store::Store;
use opnterm_vault::{KdfParams, create_vault};
use serde::{Deserialize, Serialize};

const HOUR: i64 = 60 * MINUTE_MS;
const DAY: i64 = 24 * HOUR;
/// A fixed "now", aligned to nothing in particular.
const NOW: i64 = 1_796_202_764_123;

fn workspace(store: &Store) -> WorkspaceId {
    let (_, header, _) = create_vault(
        "correct horse battery",
        KdfParams {
            m_kib: 64,
            t: 1,
            p: 1,
        },
    )
    .unwrap();
    let ws = Workspace {
        id: WorkspaceId::new(),
        name: "W".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    };
    store.create_workspace(&ws, &header).unwrap();
    ws.id
}

fn point(at_ms: i64, v: u64) -> HistoryPoint {
    HistoryPoint {
        at_ms,
        cpu: Some((v % 100) as f32),
        mem_used_kib: Some(v),
        mem_total_kib: Some(1000),
        disk_used_kib: Some(v * 2),
        disk_total_kib: Some(5000),
        net_in_bps: None,
        net_out_bps: None,
        disk_read_bps: Some(v),
        disk_write_bps: None,
    }
}

fn close(a: &[HistoryPoint], b: &[HistoryPoint]) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        let (mut x2, mut y2) = (*x, *y);
        let (cx, cy) = (x2.cpu.take(), y2.cpu.take());
        assert_eq!(x2, y2);
        match (cx, cy) {
            (Some(p), Some(q)) => assert!((p - q).abs() < 0.01, "{p} {q} {x:?} {y:?}"),
            (p, q) => assert_eq!(p, q),
        }
    }
}

#[test]
fn downsample_rule() {
    // A point every 5 s for 8 days.
    let raw: Vec<HistoryPoint> = (0..8 * DAY / 5000)
        .map(|i| point(NOW - i * 5000, i as u64))
        .rev()
        .collect();
    let kept = downsample(&raw, NOW);
    assert!(kept.windows(2).all(|w| w[0].at_ms < w[1].at_ms), "sorted");
    assert!(kept.iter().all(|p| p.at_ms >= NOW - KEEP_FOR_MS), "7 days");
    assert!(kept[0].at_ms - (NOW - KEEP_FOR_MS) < TEN_MINUTES_MS);
    // The last hour as it was.
    let recent: Vec<_> = kept
        .iter()
        .filter(|p| p.at_ms >= NOW - RAW_FOR_MS)
        .collect();
    assert!(recent.len() >= (RAW_FOR_MS / 5000) as usize);
    assert!(recent.iter().all(|p| raw.contains(p)));
    // Minute averages to a day, at minute starts.
    let minutes: Vec<_> = kept
        .iter()
        .filter(|p| {
            p.at_ms < NOW - RAW_FOR_MS - MINUTE_MS && p.at_ms >= NOW - MINUTE_AVERAGES_FOR_MS
        })
        .collect();
    assert!(minutes.iter().all(|p| p.at_ms % MINUTE_MS == 0));
    let n = minutes.len() as i64;
    assert!((n - (23 * 60 - 1)).abs() <= 10, "{n}");
    // Ten-minute averages to seven days.
    let tens: Vec<_> = kept
        .iter()
        .filter(|p| p.at_ms < NOW - MINUTE_AVERAGES_FOR_MS - TEN_MINUTES_MS)
        .collect();
    assert!(tens.iter().all(|p| p.at_ms % TEN_MINUTES_MS == 0));
    let n = tens.len() as i64;
    assert!((n - 6 * 24 * 6).abs() <= 3, "{n}");
    assert!(kept.len() < 720 + 1440 + 864 + 20, "{}", kept.len());

    // Each average is the mean of its bucket's points; a figure no point
    // has stays missing.
    let m = minutes[100];
    let members: Vec<_> = raw
        .iter()
        .filter(|p| p.at_ms >= m.at_ms && p.at_ms < m.at_ms + MINUTE_MS)
        .collect();
    assert_eq!(members.len(), 12);
    let mean = members.iter().map(|p| p.mem_used_kib.unwrap()).sum::<u64>() / 12;
    assert_eq!(m.mem_used_kib, Some(mean));
    assert_eq!(m.mem_total_kib, Some(1000));
    assert_eq!(m.net_in_bps, None);

    // Idempotent.
    assert_eq!(downsample(&kept, NOW), kept);
    // A bucket is averaged only once all of it is old enough.
    let edge = (NOW - RAW_FOR_MS).div_euclid(MINUTE_MS) * MINUTE_MS;
    let straddling = [point(edge + 1, 1), point(NOW - RAW_FOR_MS + 1, 3)];
    assert_eq!(downsample(&straddling, NOW), straddling, "not yet");
    let older = [point(edge - 2, 1), point(edge - 1, 3)];
    assert_eq!(
        downsample(&older, NOW),
        [HistoryPoint {
            cpu: Some(2.0),
            ..point(edge - MINUTE_MS, 2)
        }]
    );
    // Missing figures are ignored in a mean; non-finite CPU never stored.
    let mixed = [
        HistoryPoint {
            cpu: Some(f32::NAN),
            mem_used_kib: None,
            ..point(edge - 3, 10)
        },
        HistoryPoint {
            mem_used_kib: Some(u64::MAX),
            ..point(edge - 2, 20)
        },
        point(edge - 1, 30),
    ];
    let avg = downsample(&mixed, NOW)[0];
    assert_eq!(avg.cpu, Some(25.0));
    assert_eq!(avg.mem_used_kib, Some(u64::MAX / 2 + 15), "no overflow");
    assert!(downsample(&[point(NOW - KEEP_FOR_MS - 1, 1)], NOW).is_empty());
    // A ten-minute bucket partly older than seven days is dropped whole.
    assert!(downsample(&[point(NOW - KEEP_FOR_MS + 1, 1)], NOW).is_empty());
    assert!(downsample(&[], NOW).is_empty());
}

#[test]
fn recorded_history_is_thinned_as_the_rule_says() {
    let store = Store::open_in_memory().unwrap();
    let ws = workspace(&store);
    let (a, b) = (HostId::new(), HostId::new());
    // A point every 30 s for 26 hours, flushed one by one (two equal
    // points in every minute, so averages of averages are exact).
    let start = (NOW - 26 * HOUR).div_euclid(MINUTE_MS) * MINUTE_MS;
    let mut raw = Vec::new();
    let mut t = start;
    while t <= NOW {
        let p = point(t, ((t - start) / MINUTE_MS) as u64);
        raw.push(p);
        store.record_history(ws, &[(a, p)], t).unwrap();
        t += 30_000;
    }
    store
        .record_history(ws, &[(b, point(NOW, 1))], NOW)
        .unwrap();
    let all = store.history(ws, a, 0, i64::MAX).unwrap();
    close(&all, &downsample(&raw, NOW));
    assert!(all.len() < 120 + 23 * 60 + 2 * 6 + 10, "{}", all.len());
    assert_eq!(store.history(ws, b, 0, i64::MAX).unwrap().len(), 1);

    // A range: from included, to excluded, oldest first.
    let last_hour = store.history(ws, a, NOW - HOUR, NOW).unwrap();
    assert!(
        last_hour
            .iter()
            .all(|p| p.at_ms >= NOW - HOUR && p.at_ms < NOW)
    );
    assert_eq!(last_hour.len(), 120);

    // The app was closed for three days: the next flush thins the rest.
    // An hour per pass and write is thinned, so a few writes settle it.
    let later = NOW + 3 * DAY;
    for _ in 0..60 {
        store
            .record_history(ws, &[(a, point(later, 5))], later)
            .unwrap();
    }
    let all = store.history(ws, a, 0, i64::MAX).unwrap();
    let mut expected = raw.clone();
    expected.push(point(later, 5));
    let expected = downsample(&expected, later);
    // The same buckets; where minute averages and raw points of the last
    // hour met in one ten-minute bucket, each row weighs the same, so the
    // figures may differ a little from averaging every raw point.
    let times = |l: &[HistoryPoint]| l.iter().map(|p| p.at_ms).collect::<Vec<_>>();
    assert_eq!(times(&all), times(&expected));
    for (got, want) in all.iter().zip(&expected) {
        let (g, w) = (got.mem_used_kib.unwrap(), want.mem_used_kib.unwrap());
        assert!(g.abs_diff(w) <= 5, "{g} {w}");
    }
    assert!(
        all[..all.len() - 1]
            .iter()
            .all(|p| p.at_ms % TEN_MINUTES_MS == 0)
    );
    // Eight days later only the newest point is left.
    let much_later = later + 8 * DAY;
    store
        .record_history(ws, &[(a, point(much_later, 6))], much_later)
        .unwrap();
    assert_eq!(
        store.history(ws, a, 0, i64::MAX).unwrap(),
        [point(much_later, 6)]
    );
    // Another host is thinned only when it records.
    assert_eq!(store.history(ws, b, 0, i64::MAX).unwrap().len(), 1);
}

#[test]
fn stored_figures_are_bounded() {
    let store = Store::open_in_memory().unwrap();
    let ws = workspace(&store);
    let h = HostId::new();
    let p = HistoryPoint {
        at_ms: NOW,
        cpu: Some(f32::INFINITY),
        mem_used_kib: Some(u64::MAX),
        ..HistoryPoint::default()
    };
    store.record_history(ws, &[(h, p)], NOW).unwrap();
    let back = store.history(ws, h, 0, i64::MAX).unwrap();
    assert_eq!(back[0].cpu, None);
    assert_eq!(back[0].mem_used_kib, Some(i64::MAX as u64));
    assert_eq!(back[0].net_in_bps, None);
    // The same time again replaces the point.
    store
        .record_history(ws, &[(h, point(NOW, 3))], NOW)
        .unwrap();
    assert_eq!(store.history(ws, h, 0, i64::MAX).unwrap(), [point(NOW, 3)]);
}

/// Stands in for `opnterm_metrics::HostDetail`, which this crate cannot see.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Detail {
    hostname: String,
}

#[test]
fn latest_detail_and_deletes() {
    let store = Store::open_in_memory().unwrap();
    let (ws, other) = (workspace(&store), workspace(&store));
    let (a, b) = (HostId::new(), HostId::new());
    assert_eq!(store.host_detail::<Detail>(ws, a).unwrap(), None);
    let d = |n: &str| Detail { hostname: n.into() };
    store.save_host_detail(ws, a, 5, &d("one")).unwrap();
    store.save_host_detail(ws, a, 9, &d("two")).unwrap();
    store.save_host_detail(ws, b, 9, &d("b")).unwrap();
    store.save_host_detail(other, a, 1, &d("o")).unwrap();
    assert_eq!(store.host_detail(ws, a).unwrap(), Some((9, d("two"))));
    // A row that does not read as the type reads as none.
    assert_eq!(store.host_detail::<Vec<u8>>(ws, a).unwrap(), None);

    for (w, h) in [(ws, a), (ws, b), (other, a)] {
        store.record_history(w, &[(h, point(NOW, 1))], NOW).unwrap();
    }
    // A deleted host: its history and detail go; others stay.
    store.delete_history_for_host(ws, a).unwrap();
    assert_eq!(store.host_detail::<Detail>(ws, a).unwrap(), None);
    assert!(store.history(ws, a, 0, i64::MAX).unwrap().is_empty());
    assert_eq!(store.history(ws, b, 0, i64::MAX).unwrap().len(), 1);
    assert_eq!(store.history(other, a, 0, i64::MAX).unwrap().len(), 1);
    assert!(store.host_detail::<Detail>(other, a).unwrap().is_some());
    // A removed workspace: all of its rows go.
    store.remove_workspace(other).unwrap();
    assert!(store.history(other, a, 0, i64::MAX).unwrap().is_empty());
    assert_eq!(store.host_detail::<Detail>(other, a).unwrap(), None);
    assert_eq!(store.history(ws, b, 0, i64::MAX).unwrap().len(), 1);
}

#[test]
fn samples_activity_and_history_in_one_write() {
    let store = Store::open_in_memory().unwrap();
    let ws = workspace(&store);
    let h = HostId::new();
    store
        .save_samples_logged_history(
            ws,
            &[(h, &"sample")],
            &[NewActivity {
                host: Some(h),
                kind: "host_up".into(),
                detail: None,
            }],
            &[(h, point(NOW, 4))],
            NOW,
        )
        .unwrap();
    assert_eq!(store.samples::<String>(ws).unwrap(), ["sample"]);
    let act = store.recent_activity(5).unwrap();
    assert_eq!((act.len(), act[0].at_ms), (1, NOW));
    assert_eq!(store.history(ws, h, 0, i64::MAX).unwrap(), [point(NOW, 4)]);
    // History alone is a write too.
    store
        .save_samples_logged_history::<String>(ws, &[], &[], &[(h, point(NOW + 1, 5))], NOW + 1)
        .unwrap();
    assert_eq!(store.history(ws, h, 0, i64::MAX).unwrap().len(), 2);
}

#[test]
fn migrates_an_older_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    {
        let store = Store::open(&path).unwrap();
        store
            .conn_for_tests()
            .execute_batch(
                "DROP TABLE metrics_history; DROP TABLE host_detail_latest;
                 DROP TABLE discovery_networks; DROP TABLE discovery_devices;
                 ALTER TABLE sync_meta DROP COLUMN skipped;
                 ALTER TABLE sync_meta DROP COLUMN rollback;
                 DROP TABLE shared_workspaces;
                 ALTER TABLE sync_state DROP COLUMN changed_by;
                 PRAGMA user_version = 3;",
            )
            .unwrap();
    }
    let store = Store::open(&path).unwrap();
    let v: u32 = store
        .conn_for_tests()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(v, 8);
    let ws = workspace(&store);
    store
        .record_history(ws, &[(HostId::new(), point(NOW, 1))], NOW)
        .unwrap();
}

/// Writes raw rows straight to the table (no thinning), as an older run
/// that stopped before compacting them would have left them.
fn seed(store: &Store, ws: WorkspaceId, host: HostId, points: &[HistoryPoint]) {
    let conn = store.conn_for_tests();
    let tx = conn.unchecked_transaction().unwrap();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO metrics_history(workspace, host, at, cpu, mem_used, mem_total)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .unwrap();
        for p in points {
            stmt.execute(rusqlite::params![
                ws.0.as_bytes().as_slice(),
                host.0.as_bytes().as_slice(),
                p.at_ms,
                p.cpu.map(f64::from),
                p.mem_used_kib.map(|v| v as i64),
                p.mem_total_kib.map(|v| v as i64),
            ])
            .unwrap();
        }
    }
    tx.commit().unwrap();
}

/// A point with only the seeded columns.
fn small(at_ms: i64, v: u64) -> HistoryPoint {
    HistoryPoint {
        at_ms,
        cpu: Some((v % 100) as f32),
        mem_used_kib: Some(v),
        mem_total_kib: Some(1000),
        ..HistoryPoint::default()
    }
}

/// Every 60 s for 26 hours before `NOW`, minute aligned.
fn day_of_points() -> Vec<HistoryPoint> {
    let start = (NOW - 26 * HOUR).div_euclid(MINUTE_MS) * MINUTE_MS;
    (0..26 * 60)
        .map(|i| small(start + i * MINUTE_MS + 7, i as u64))
        .collect()
}

#[test]
fn sweep_drops_old_rows_of_every_host() {
    let store = Store::open_in_memory().unwrap();
    let ws = workspace(&store);
    let (quiet, busy) = (HostId::new(), HostId::new());
    // A host that gets no new points (metrics off, workspace locked).
    seed(
        &store,
        ws,
        quiet,
        &[small(NOW - 8 * DAY, 1), small(NOW - DAY, 2), small(NOW, 3)],
    );
    seed(&store, ws, busy, &[small(NOW - 9 * DAY, 1)]);
    assert_eq!(store.sweep_history(NOW).unwrap(), 2);
    let left = store.history(ws, quiet, 0, i64::MAX).unwrap();
    assert_eq!(left, [small(NOW - DAY, 2), small(NOW, 3)]);
    assert!(store.history(ws, busy, 0, i64::MAX).unwrap().is_empty());
    assert_eq!(store.sweep_history(NOW).unwrap(), 0);
}

#[test]
fn a_burst_compacts_a_few_hosts_per_write() {
    use opnterm_core::metrics_history::FULL_COMPACTIONS_PER_WRITE;
    let store = Store::open_in_memory().unwrap();
    let ws = workspace(&store);
    let raw = day_of_points();
    let hosts: Vec<HostId> = (0..40).map(|_| HostId::new()).collect();
    for h in &hosts {
        seed(&store, ws, *h, &raw);
    }
    let fresh = small(NOW, 9);
    let mut expected = raw.clone();
    expected.push(fresh);
    let expected = downsample(&expected, NOW);
    let times = |l: &[HistoryPoint]| l.iter().map(|p| p.at_ms).collect::<Vec<_>>();
    let want = times(&expected);
    let mut untouched = raw.clone();
    untouched.push(fresh);
    let untouched = times(&untouched);
    let count = |store: &Store, of: &[i64], same: bool| {
        hosts
            .iter()
            .filter(|h| (times(&store.history(ws, **h, 0, i64::MAX).unwrap()) == of) == same)
            .count()
    };
    // Startup: all 40 hosts report at once; only a few are searched whole.
    let all: Vec<(HostId, HistoryPoint)> = hosts.iter().map(|h| (*h, fresh)).collect();
    store.record_history(ws, &all, NOW).unwrap();
    assert_eq!(count(&store, &untouched, false), FULL_COMPACTIONS_PER_WRITE);
    // The rest follow with the next writes, whichever hosts they carry
    // (an hour of rows per pass, about 4000 rows per write).
    let mut writes = 1;
    while count(&store, &want, true) < 40 {
        store.record_history(ws, &[(hosts[0], fresh)], NOW).unwrap();
        writes += 1;
        assert!(writes < 500, "never settles");
    }
    for h in &hosts {
        close(&store.history(ws, *h, 0, i64::MAX).unwrap(), &expected);
    }
}

/// Times a burst of 500 hosts. Run with
/// `cargo test --release -p opnterm-core --test metrics_history -- --ignored --nocapture`.
///
/// Measured on the dev container: see `COMPACTIONS_PER_WRITE`.
#[test]
#[ignore = "timing"]
fn burst_timing() {
    let store = Store::open_in_memory().unwrap();
    let ws = workspace(&store);
    let raw = day_of_points();
    // As a previous run leaves it when the app was closed 8 hours ago:
    // compacted, but its last hour still raw.
    let closed = NOW - 8 * HOUR;
    let settled = downsample(
        &raw.iter()
            .copied()
            .filter(|p| p.at_ms < closed)
            .collect::<Vec<_>>(),
        closed,
    );
    let hosts: Vec<HostId> = (0..500).map(|_| HostId::new()).collect();
    for h in &hosts[..250] {
        seed(&store, ws, *h, &settled);
    }
    // Never compacted (a crash before any write): the worst case.
    for h in &hosts[250..] {
        seed(&store, ws, *h, &raw);
    }
    let at = |t: i64| -> Vec<(HostId, HistoryPoint)> {
        hosts.iter().map(|h| (*h, small(t, 1))).collect()
    };
    let started = std::time::Instant::now();
    store.record_history(ws, &at(NOW)[..250], NOW).unwrap();
    eprintln!(
        "first write, 250 hosts closed 8 h ago: {:?}",
        started.elapsed()
    );
    let started = std::time::Instant::now();
    store.record_history(ws, &at(NOW)[250..], NOW).unwrap();
    eprintln!(
        "first write, 250 never-compacted hosts: {:?}",
        started.elapsed()
    );
    // Until nothing waits any more, then a minute later.
    let mut t = NOW;
    let mut took = Vec::new();
    for _ in 0..200 {
        t += 1000;
        let started = std::time::Instant::now();
        store.record_history(ws, &at(t), t).unwrap();
        took.push(started.elapsed());
    }
    took.sort();
    eprintln!(
        "next 200 writes, 500 hosts each: median {:?}, 95th {:?}, slowest {:?}",
        took[100], took[190], took[199]
    );
    t += MINUTE_MS;
    let started = std::time::Instant::now();
    store.record_history(ws, &at(t), t).unwrap();
    eprintln!("steady write, 500 hosts: {:?}", started.elapsed());
    let started = std::time::Instant::now();
    store
        .record_history(ws, &at(t + 5000)[..1], t + 5000)
        .unwrap();
    eprintln!("steady write, 1 host: {:?}", started.elapsed());
}

#[test]
fn a_reader_reads_history_and_detail_off_the_store_connection() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct D {
        x: u32,
    }
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db.sqlite")).unwrap();
    let ws = workspace(&store);
    let a = HostId::new();
    store
        .record_history(ws, &[(a, point(NOW, 3))], NOW)
        .unwrap();
    store.save_host_detail(ws, a, NOW, &D { x: 7 }).unwrap();
    let reader = store.history_reader().unwrap();
    // Usable from another thread.
    let (h, d) = std::thread::spawn(move || {
        (
            reader.history(ws, a, NOW - HOUR, NOW + 1).unwrap(),
            reader.host_detail::<D>(ws, a).unwrap(),
        )
    })
    .join()
    .unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].at_ms, NOW);
    assert_eq!(d, Some((NOW, D { x: 7 })));
    assert!(Store::open_in_memory().unwrap().history_reader().is_none());
}
