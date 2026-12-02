// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::{Duration, Instant};

use opnterm_state::*;

#[test]
fn rates_over_window() {
    let t0 = Instant::now();
    let mut m = ThroughputMeter::new(Duration::from_secs(5));
    assert_eq!(m.rates(t0), (0.0, 0.0));
    m.record(t0, 5000, 50);
    m.record(t0 + Duration::from_millis(500), 5000, 50);
    m.record(t0 + Duration::from_secs(2), 5000, 0);
    let (i, o) = m.rates(t0 + Duration::from_secs(2));
    assert_eq!((i, o), (3000.0, 20.0));
    // Ten seconds later nothing is in the window.
    assert_eq!(m.rates(t0 + Duration::from_secs(12)), (0.0, 0.0));
}

#[test]
fn history_buckets_oldest_first() {
    let t0 = Instant::now();
    let mut m = ThroughputMeter::new(Duration::from_secs(5));
    m.record(t0, 10, 0);
    m.record(t0 + Duration::from_secs(2), 30, 2);
    let h = m.history(t0 + Duration::from_secs(3), 5);
    assert_eq!(h, [0.0, 10.0, 0.0, 32.0, 0.0]);
    assert_eq!(m.history(t0, 60).len(), 60);
}

#[test]
fn split_history_keeps_directions_apart() {
    let t0 = Instant::now();
    let mut m = ThroughputMeter::new(Duration::from_secs(5));
    m.record(t0, 10, 0);
    m.record(t0 + Duration::from_secs(2), 30, 2);
    let h = m.history_split(t0 + Duration::from_secs(3), 5);
    assert_eq!(
        h,
        [(0.0, 0.0), (10.0, 0.0), (0.0, 0.0), (30.0, 2.0), (0.0, 0.0)]
    );
    let total: Vec<f64> = h.iter().map(|(i, o)| i + o).collect();
    assert_eq!(total, m.history(t0 + Duration::from_secs(3), 5));
}

#[test]
fn gauge_fraction_log_scale() {
    assert_eq!(gauge_fraction(0.0), 0.0);
    assert_eq!(gauge_fraction(-5.0), 0.0);
    assert!((gauge_fraction(10.0 * 1024.0 * 1024.0) - 1.0).abs() < 1e-6);
    assert_eq!(gauge_fraction(1e12), 1.0);
    let mut last = 0.0;
    for r in [1.0, 100.0, 10_000.0, 1e6, 5e6] {
        let f = gauge_fraction(r);
        assert!(f > last, "{r}");
        last = f;
    }
}

#[test]
fn rate_labels() {
    assert_eq!(rate_label(0.0), "0 B/s");
    assert_eq!(rate_label(512.0), "512 B/s");
    assert_eq!(rate_label(2150.0), "2.1 KB/s");
    assert_eq!(rate_label(48.0 * 1024.0 * 1024.0), "48 MB/s");
}
