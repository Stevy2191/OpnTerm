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
use opnterm_core::scheduled_jobs::FailedJob;

/// How long the server keeps samples.
pub const HISTORY_SECS: i64 = 30 * 24 * 60 * 60;

/// One host's latest sample and what needs attention now.
///
/// On the wire the failed scheduled jobs travel in a field of their own
/// (`failed_jobs`) and not as `attention` entries: an app from before
/// scheduled jobs reads the `attention` list into an enum that has no job
/// variant, and one unknown entry would fail the whole response. Older apps
/// ignore the extra field (they read it as unknown, and there is no
/// `deny_unknown_fields` on this struct). Here, in memory, a failed job is
/// an [`Attention::Job`] as ever.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "HostMetricsWire", into = "HostMetricsWire")]
pub struct HostMetrics {
    pub latest: HostSample,
    pub attention: Vec<Attention>,
    /// Since when (Unix ms) it has needed attention, if it does.
    pub alert_since_ms: Option<i64>,
}

/// [`HostMetrics`] as it is written and read.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct HostMetricsWire {
    latest: HostSample,
    /// Never holds a [`Attention::Job`] when written.
    attention: Vec<Attention>,
    /// New in 0.6.0: the failed scheduled jobs (what older apps skip).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    failed_jobs: Vec<FailedJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alert_since_ms: Option<i64>,
}

impl From<HostMetrics> for HostMetricsWire {
    fn from(m: HostMetrics) -> Self {
        let mut attention = Vec::with_capacity(m.attention.len());
        let mut failed_jobs = Vec::new();
        for a in m.attention {
            match a {
                Attention::Job { name, exit } => failed_jobs.push(FailedJob { name, exit }),
                other => attention.push(other),
            }
        }
        HostMetricsWire {
            latest: m.latest,
            attention,
            failed_jobs,
            alert_since_ms: m.alert_since_ms,
        }
    }
}

impl From<HostMetricsWire> for HostMetrics {
    fn from(w: HostMetricsWire) -> Self {
        let mut attention = w.attention;
        attention.extend(w.failed_jobs.into_iter().map(|j| Attention::Job {
            name: j.name,
            exit: j.exit,
        }));
        HostMetrics {
            latest: w.latest,
            attention,
            alert_since_ms: w.alert_since_ms,
        }
    }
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
    /// The server can't read the account's workspaces: it has not handed
    /// them over, or the server lost its key to them.
    NotMoved,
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
