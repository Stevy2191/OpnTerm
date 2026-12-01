// SPDX-License-Identifier: GPL-3.0-or-later
//! What a terminal tab does when its session ends: a program or shell that
//! exited (or a server that closed the session) shows "Reconnect" and
//! "Close"; a connection that was lost (the network, keepalives) is tried
//! again by itself, waiting a little longer each time, until the user stops
//! it.

use std::time::Duration;

use opnterm_core::session::CloseReason;

/// How a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEnd {
    /// The shell or program exited, or the server closed the session (a
    /// switch after `exit` often closes without an exit code). `error` when
    /// it exited with a code other than 0.
    Ended { error: bool },
    /// The connection was lost: worth trying again by itself.
    Lost,
}

pub fn session_end(r: &CloseReason) -> SessionEnd {
    match r {
        CloseReason::Exited(Some(0)) | CloseReason::Exited(None) | CloseReason::RemoteClosed => {
            SessionEnd::Ended { error: false }
        }
        CloseReason::Exited(Some(_)) => SessionEnd::Ended { error: true },
        CloseReason::Timeout | CloseReason::Error(_) => SessionEnd::Lost,
    }
}

/// The wait before automatic try number `attempt` (0 is the first): 1, 2,
/// 5 and 10 seconds, then 30 seconds for as long as it keeps trying.
pub fn reconnect_delay(attempt: u32) -> Duration {
    const STEPS: [u64; 4] = [1, 2, 5, 10];
    Duration::from_secs(STEPS.get(attempt as usize).copied().unwrap_or(30))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends() {
        assert_eq!(
            session_end(&CloseReason::Exited(Some(0))),
            SessionEnd::Ended { error: false }
        );
        assert_eq!(
            session_end(&CloseReason::Exited(None)),
            SessionEnd::Ended { error: false }
        );
        assert_eq!(
            session_end(&CloseReason::RemoteClosed),
            SessionEnd::Ended { error: false }
        );
        assert_eq!(
            session_end(&CloseReason::Exited(Some(1))),
            SessionEnd::Ended { error: true }
        );
        assert_eq!(session_end(&CloseReason::Timeout), SessionEnd::Lost);
        assert_eq!(
            session_end(&CloseReason::Error("reset".into())),
            SessionEnd::Lost
        );
    }

    #[test]
    fn waits_grow_then_repeat() {
        let secs: Vec<u64> = (0..7).map(|a| reconnect_delay(a).as_secs()).collect();
        assert_eq!(secs, [1, 2, 5, 10, 30, 30, 30]);
        assert_eq!(reconnect_delay(u32::MAX).as_secs(), 30);
    }
}
