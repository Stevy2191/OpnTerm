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
    /// Down because the host refused the connection: it answered, so the
    /// network works (the offline rule counts this as an answer). Missing
    /// in older samples: `false`.
    #[serde(default)]
    pub refused: bool,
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

/// Why a check or a metrics probe did not produce a sample. Carries no
/// text: nothing from the host (output, prompts, addresses) ends up here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProbeError {
    /// Signing in needs the user: a password or keyboard-interactive
    /// answer, an unknown host key, a proxy command not approved yet.
    NeedsSignIn,
    /// The host presented a different key than the one trusted.
    HostKeyChanged,
    /// The host (or a jump host) could not be reached.
    Unreachable,
    /// Anything else: the command timed out, no common algorithm, …
    Failed,
}

impl ProbeError {
    /// The status to show for this failure, when it says something about
    /// the host (a network failure is left to the up/down check).
    pub fn status(self) -> Option<HostStatus> {
        match self {
            Self::NeedsSignIn => Some(HostStatus::NeedsSignIn),
            Self::HostKeyChanged => Some(HostStatus::HostKeyChanged),
            Self::Unreachable | Self::Failed => None,
        }
    }
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NeedsSignIn => "needs sign-in once",
            Self::HostKeyChanged => "host key changed",
            Self::Unreachable => "unreachable",
            Self::Failed => "the probe failed",
        })
    }
}

impl std::error::Error for ProbeError {}
