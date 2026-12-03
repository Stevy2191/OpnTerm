// SPDX-License-Identifier: GPL-3.0-or-later
//! One point of a host's metrics history. Kept apart from
//! [`crate::metrics_history`], which needs the `sqlite` feature, so the
//! server and the web client (built without it) can use the type too.

use serde::Serialize;

/// Whole-host figures at one moment. Every figure is optional: a 60 s
/// Dashboard probe has no network or disk throughput, and any source may
/// be unreadable on a host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct HistoryPoint {
    /// Unix time in milliseconds (a bucket's start for an average).
    pub at_ms: i64,
    /// Busy CPU share, 0–100.
    pub cpu: Option<f32>,
    pub mem_used_kib: Option<u64>,
    pub mem_total_kib: Option<u64>,
    /// Summed over the host's filesystems (as the Dashboard's disk total).
    pub disk_used_kib: Option<u64>,
    pub disk_total_kib: Option<u64>,
    /// Network throughput in bytes per second.
    pub net_in_bps: Option<u64>,
    pub net_out_bps: Option<u64>,
    /// Disk throughput in bytes per second.
    pub disk_read_bps: Option<u64>,
    pub disk_write_bps: Option<u64>,
}

impl HistoryPoint {
    /// The point with any non-finite or out-of-range CPU figure removed,
    /// so nothing that cannot be stored or drawn gets through.
    pub fn sanitized(mut self) -> Self {
        self.cpu = self
            .cpu
            .filter(|c| c.is_finite())
            .map(|c| c.clamp(0.0, 100.0));
        self
    }
}
