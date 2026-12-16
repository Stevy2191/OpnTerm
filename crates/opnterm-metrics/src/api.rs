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

use crate::{AlertScope, Attention, HostSample, mount_ignored};
use opnterm_core::ids::HostId;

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

impl HostMetrics {
    /// What the server flagged, kept to what the host's own settings allow
    /// (#127): with metrics off only up/down and sign-in problems stay, and
    /// a disk alert on an ignored mount goes, and container alerts go when
    /// Container alerts is off. The server's verdict is not
    /// recomputed, so rules that need minutes of readings (CPU high) hold.
    pub fn attention_in_scope(&self, scope: &AlertScope) -> Vec<Attention> {
        self.attention
            .iter()
            .filter(|a| match a {
                Attention::Down | Attention::HostKeyChanged | Attention::NeedsSignIn => true,
                Attention::DiskHigh { mount, .. } => {
                    let fs_type = self
                        .latest
                        .probe
                        .as_ref()
                        .and_then(|p| p.disks.iter().chain(&p.watched).find(|d| d.mount == *mount))
                        .and_then(|d| d.fs_type.as_deref());
                    scope.probe && !mount_ignored(mount, fs_type, scope.ignore_mounts)
                }
                Attention::CpuHigh | Attention::MemHigh => scope.probe,
                Attention::Container { .. } => scope.probe && scope.containers,
                Attention::Job { .. } => scope.probe && scope.jobs,
            })
            .cloned()
            .collect()
    }
}

/// Why the server checks none of an account's hosts (#73).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotChecking {
    /// The server has no sessions key (`OPNTERM_SESSIONS_KEY`).
    NoSessionsKey,
    /// The admin has not turned on credentials kept on the server.
    KeptOff,
    /// The admin has not allowed this account server sessions.
    NotAllowed,
}

/// A host the server is to check (its credential is kept, with Collect
/// metrics on) that has no sample yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    pub host: HostId,
    /// Why the server won't connect to it (its network rules refuse the
    /// address, say); `None`: the first check has not run yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// `GET /v1/metrics`. The fields after `hosts` are new in 0.4.3; an older
/// server leaves them out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerMetrics {
    pub hosts: Vec<HostMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_checking: Option<NotChecking>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Waiting>,
    /// An admin turned monitoring off on this server (#83; new in 0.4.5).
    /// A field of its own rather than a [`NotChecking`] reason, so older
    /// apps still read the answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub monitoring_off: bool,
}

/// `GET /v1/metrics/{host}?since=`, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricsHistory {
    pub samples: Vec<HostSample>,
}
