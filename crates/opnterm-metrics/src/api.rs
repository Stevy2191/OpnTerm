// SPDX-License-Identifier: GPL-3.0-or-later
//! What the server serves about the hosts it monitors (level 2 of server
//! sessions): `GET /v1/metrics` and `GET /v1/metrics/{host}?since=`.
//!
//! The server collects with the same probe and rules as the apps, so an
//! app shows, per host, whichever sample is newer ([`crate::newer`]): the
//! server's when away from the host's network, its own when offline.
//! Alerts are the same "needs attention" rules, shown in the apps
//! (sending them by webhook or email is for a later release).

use serde::{Deserialize, Serialize};

use crate::{Attention, HostSample};

/// How long the server keeps samples.
pub const HISTORY_SECS: i64 = 30 * 24 * 60 * 60;

/// One host's latest sample and what needs attention now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostMetrics {
    pub latest: HostSample,
    pub attention: Vec<Attention>,
    /// Since when (Unix ms) it has needed attention, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert_since_ms: Option<i64>,
}

/// `GET /v1/metrics`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerMetrics {
    pub hosts: Vec<HostMetrics>,
}

/// `GET /v1/metrics/{host}?since=`, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricsHistory {
    pub samples: Vec<HostSample>,
}
