// SPDX-License-Identifier: GPL-3.0-or-later
//! Bytes in and out of a session per second, for the status-bar gauges and
//! the Cursed heartbeat.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Keeps per-second totals for the last couple of minutes.
#[derive(Debug, Clone)]
pub struct ThroughputMeter {
    window: Duration,
    origin: Option<Instant>,
    /// `(second since origin, bytes in, bytes out)`, oldest first.
    buckets: VecDeque<(u64, u64, u64)>,
}

/// How many seconds of history are kept.
const KEEP_SECONDS: u64 = 120;

impl ThroughputMeter {
    pub fn new(window: Duration) -> ThroughputMeter {
        ThroughputMeter {
            window: window.max(Duration::from_secs(1)),
            origin: None,
            buckets: VecDeque::new(),
        }
    }

    fn second(&mut self, now: Instant) -> u64 {
        let origin = *self.origin.get_or_insert(now);
        now.saturating_duration_since(origin).as_secs()
    }

    fn second_of(&self, now: Instant) -> u64 {
        self.origin
            .map_or(0, |o| now.saturating_duration_since(o).as_secs())
    }

    pub fn record(&mut self, now: Instant, bytes_in: usize, bytes_out: usize) {
        let sec = self.second(now);
        match self.buckets.back_mut() {
            Some(b) if b.0 == sec => {
                b.1 += bytes_in as u64;
                b.2 += bytes_out as u64;
            }
            _ => self
                .buckets
                .push_back((sec, bytes_in as u64, bytes_out as u64)),
        }
        while self
            .buckets
            .front()
            .is_some_and(|b| b.0 + KEEP_SECONDS < sec)
        {
            self.buckets.pop_front();
        }
    }

    /// Bytes per second `(in, out)` averaged over the window.
    pub fn rates(&self, now: Instant) -> (f64, f64) {
        let sec = self.second_of(now);
        let span = self.window.as_secs().max(1);
        let (i, o) = self
            .buckets
            .iter()
            .filter(|b| b.0 + span > sec && b.0 <= sec)
            .fold((0u64, 0u64), |(i, o), b| (i + b.1, o + b.2));
        (i as f64 / span as f64, o as f64 / span as f64)
    }

    /// Bytes per second (in plus out) for each of the last `buckets`
    /// seconds, oldest first; the last entry is the current second.
    pub fn history(&self, now: Instant, buckets: usize) -> Vec<f64> {
        let sec = self.second_of(now);
        (0..buckets as u64)
            .rev()
            .map(|back| {
                let want = sec.checked_sub(back);
                want.and_then(|w| self.buckets.iter().find(|b| b.0 == w))
                    .map_or(0.0, |b| (b.1 + b.2) as f64)
            })
            .collect()
    }

    /// Like [`ThroughputMeter::history`] but per direction: `(in, out)`
    /// bytes per second for each of the last `buckets` seconds.
    pub fn history_split(&self, now: Instant, buckets: usize) -> Vec<(f64, f64)> {
        let sec = self.second_of(now);
        (0..buckets as u64)
            .rev()
            .map(|back| {
                let want = sec.checked_sub(back);
                want.and_then(|w| self.buckets.iter().find(|b| b.0 == w))
                    .map_or((0.0, 0.0), |b| (b.1 as f64, b.2 as f64))
            })
            .collect()
    }
}

/// The top of the gauge scale: 10 MB/s.
const GAUGE_MAX: f64 = 10.0 * 1024.0 * 1024.0;

/// Where a gauge needle points for `rate` bytes/s: 0.0 for nothing, 1.0 at
/// 10 MB/s, on a log scale so a few bytes still move it.
pub fn gauge_fraction(rate: f64) -> f32 {
    if rate.is_nan() || rate <= 0.0 {
        return 0.0;
    }
    ((1.0 + rate).log10() / (1.0 + GAUGE_MAX).log10()).clamp(0.0, 1.0) as f32
}

/// "0 B/s", "2.1 KB/s", "48 MB/s".
pub fn rate_label(rate: f64) -> String {
    let rate = rate.max(0.0);
    let units = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut v = rate;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < units.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{} {}", v.round() as u64, units[0])
    } else if v < 10.0 {
        format!("{v:.1} {}", units[u])
    } else {
        format!("{} {}", v.round() as u64, units[u])
    }
}
