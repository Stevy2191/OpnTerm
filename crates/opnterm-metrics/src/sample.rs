// SPDX-License-Identifier: GPL-3.0-or-later
//! One observation of a host, and the rule for picking between two of them.

use opnterm_core::ids::HostId;
use serde::{Deserialize, Serialize};

use crate::probe::ProbeResult;

/// Who took a sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SampleSource {
    App,
    Server,
}

/// Reachability of a host as last seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HostStatus {
    Up,
    Down,
    /// The saved credential needs typing (password, keyboard-interactive, unknown host key).
    NeedsSignIn,
    HostKeyChanged,
    /// Reachable, but metrics cannot be collected (not SSH, not Linux).
    NotSupported,
    Unknown,
}

/// The latest known state of one host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostSample {
    pub host: HostId,
    /// Unix time in milliseconds when the sample was taken.
    pub at_ms: i64,
    pub source: SampleSource,
    pub status: HostStatus,
    pub rtt_ms: Option<u32>,
    pub probe: Option<ProbeResult>,
}

/// Picks the sample to show: the later one wins; on a tie the app's own sample wins.
pub fn newer<'a>(a: &'a HostSample, b: &'a HostSample) -> &'a HostSample {
    match a.at_ms.cmp(&b.at_ms) {
        std::cmp::Ordering::Greater => a,
        std::cmp::Ordering::Less => b,
        std::cmp::Ordering::Equal => {
            if a.source != SampleSource::App && b.source == SampleSource::App {
                b
            } else {
                a
            }
        }
    }
}
