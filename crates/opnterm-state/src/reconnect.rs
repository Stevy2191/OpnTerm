// SPDX-License-Identifier: GPL-3.0-or-later
//! What a terminal tab does when its session ends: a program or shell that
//! exited (or a server that closed the session) shows "Reconnect" and
//! "Close"; a connection that was lost (the network, keepalives) is tried
//! again by itself when the host is set to (see
//! `opnterm_core::terminal_behaviour::reconnect_delays` for the waits).
//! Whether a tab closes by itself ("Close the tab") is decided by
//! `opnterm_core::terminal_behaviour::KeepTab::on_exit`: only a clean exit
//! (status 0) does.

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
    if opnterm_core::terminal_behaviour::connection_lost(r) {
        return SessionEnd::Lost;
    }
    match r {
        CloseReason::Exited(Some(0)) | CloseReason::Exited(None) | CloseReason::RemoteClosed => {
            SessionEnd::Ended { error: false }
        }
        CloseReason::Exited(Some(_)) => SessionEnd::Ended { error: true },
        CloseReason::Timeout | CloseReason::Error(_) => SessionEnd::Lost,
    }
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
}
