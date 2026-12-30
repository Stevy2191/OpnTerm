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
    /// Why there are no metrics although the host answers (with status
    /// [`HostStatus::NotSupported`]). Missing in older samples: `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<MetricsIssue>,
}

impl HostSample {
    /// Why there are no metrics: [`HostSample::issue`], else what the probe
    /// itself says. The server stores a probe without figures as it is and
    /// sets no `issue` (an older app could not read a reason it does not
    /// know), so its samples are judged here.
    pub fn metrics_issue(&self) -> Option<MetricsIssue> {
        self.issue.or_else(|| {
            let p = self.probe.as_ref()?;
            (!p.found_anything()).then(|| no_figures(p.os.as_deref()))
        })
    }
}

/// Why a command that ran gave no figures, by what `uname -sr` printed: a
/// switch or router command line has no `uname`; macOS and BSD do.
pub fn no_figures(uname: Option<&str>) -> MetricsIssue {
    match uname {
        Some(os) if !os.starts_with("Linux") => MetricsIssue::NotLinux,
        _ => MetricsIssue::NoUnixShell,
    }
}

/// Why a reachable host gives no metrics. Carries no text from the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MetricsIssue {
    /// The command ran but printed none of the probe's sections: SSH opens
    /// a vendor command-line interface (a switch, a router), not a Unix
    /// shell.
    NoUnixShell,
    /// A Unix shell, but not Linux (macOS, BSD): the figures are read from
    /// Linux's `/proc`, which it does not have.
    NotLinux,
    /// The host refused to run a command over SSH, or closed the command
    /// at once without any output.
    CommandRefused,
    /// Signed in, but the command did not finish in time.
    TimedOut,
    /// No SSH algorithm in common: legacy SSH support may help.
    NoCommonAlgorithm,
    /// The proxy command cannot be used or could not start.
    ProxyCommand,
    /// The jump hosts cannot be worked out (deleted, not SSH, a loop).
    BrokenRoute,
    /// Anything else.
    Other,
}

impl MetricsIssue {
    /// Whether trying again soon would only repeat it (the host or its
    /// settings must change first): see [`ProbeError::lasting`].
    pub fn lasting(self) -> bool {
        !matches!(self, Self::BrokenRoute | Self::Other)
    }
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
    /// Signed in, but the command printed nothing we recognise (a vendor
    /// command-line interface rather than a Unix shell).
    NoUnixShell,
    /// Signed in to a Unix shell that is not Linux (macOS, BSD).
    NotLinux,
    /// Signed in, but the host refused to run the command (or closed it at
    /// once with no output) on a connection that is still alive.
    CommandRefused,
    /// Signed in, but the command did not finish in time.
    TimedOut,
    /// No SSH algorithm in common with the host.
    NoCommonAlgorithm,
    /// The proxy command cannot be used or could not start.
    ProxyCommand,
    /// Anything else.
    Failed,
}

impl ProbeError {
    /// The status to show for this failure, when it says something about
    /// the host (a network failure is left to the up/down check).
    pub fn status(self) -> Option<HostStatus> {
        match self {
            Self::NeedsSignIn => Some(HostStatus::NeedsSignIn),
            Self::HostKeyChanged => Some(HostStatus::HostKeyChanged),
            Self::Unreachable => None,
            Self::NoUnixShell
            | Self::NotLinux
            | Self::CommandRefused
            | Self::TimedOut
            | Self::NoCommonAlgorithm
            | Self::ProxyCommand
            | Self::Failed => Some(HostStatus::NotSupported),
        }
    }

    /// Why there are no metrics, for a failure that is neither the network
    /// nor a sign-in problem.
    pub fn issue(self) -> Option<MetricsIssue> {
        match self {
            Self::NeedsSignIn | Self::HostKeyChanged | Self::Unreachable => None,
            Self::NoUnixShell => Some(MetricsIssue::NoUnixShell),
            Self::NotLinux => Some(MetricsIssue::NotLinux),
            Self::CommandRefused => Some(MetricsIssue::CommandRefused),
            Self::TimedOut => Some(MetricsIssue::TimedOut),
            Self::NoCommonAlgorithm => Some(MetricsIssue::NoCommonAlgorithm),
            Self::ProxyCommand => Some(MetricsIssue::ProxyCommand),
            Self::Failed => Some(MetricsIssue::Other),
        }
    }

    /// Whether the host itself answered (the network works): the sign-in
    /// got far enough to talk SSH with it.
    pub fn host_answered(self) -> bool {
        matches!(
            self,
            Self::NoUnixShell
                | Self::NotLinux
                | Self::CommandRefused
                | Self::TimedOut
                | Self::NoCommonAlgorithm
        )
    }

    /// Whether retrying soon would only repeat the same failure (the host
    /// or its settings must change first): metrics are then retried rarely.
    pub fn lasting(self) -> bool {
        matches!(
            self,
            Self::NoUnixShell
                | Self::NotLinux
                | Self::CommandRefused
                | Self::TimedOut
                | Self::NoCommonAlgorithm
                | Self::ProxyCommand
        )
    }
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NeedsSignIn => "needs sign-in once",
            Self::HostKeyChanged => "host key changed",
            Self::Unreachable => "unreachable",
            Self::NoUnixShell => "no Unix shell",
            Self::NotLinux => "not a Linux host",
            Self::CommandRefused => "the command was refused",
            Self::TimedOut => "the command timed out",
            Self::NoCommonAlgorithm => "no common SSH algorithm",
            Self::ProxyCommand => "the proxy command failed",
            Self::Failed => "the probe failed",
        })
    }
}

impl std::error::Error for ProbeError {}
