// SPDX-License-Identifier: GPL-3.0-or-later
//! Transport-agnostic session types shared by local PTY, SSH and Telnet.

use bytes::Bytes;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
    pub px_width: u16,
    pub px_height: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    Exited(Option<i32>),
    RemoteClosed,
    Timeout,
    Error(String),
}

impl CloseReason {
    /// Why a session on the server ended, from what the server says: as if
    /// this device had been connected itself, so "When the shell exits" and
    /// "When the connection drops" do the same for it.
    pub fn on_server(why: &str, status: Option<i32>, lost: bool) -> CloseReason {
        match status {
            Some(n) => CloseReason::Exited(Some(n)),
            None if lost => CloseReason::Error(why.to_string()),
            None => CloseReason::Exited(None),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    Data(Bytes),
    Closed { reason: CloseReason },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionInput {
    Data(Bytes),
    Resize(TermSize),
    Close,
}

#[derive(Debug)]
pub struct SessionHandle {
    pub events: mpsc::Receiver<SessionEvent>,
    pub input: mpsc::Sender<SessionInput>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::OnExit;
    use crate::terminal_behaviour::{ExitOutcome, KeepTab, connection_lost};

    /// "When the shell exits" and "When the connection drops" do for a
    /// session on the server what they do for the device's own.
    #[test]
    fn a_session_on_the_server_ends_like_the_devices_own() {
        let clean = CloseReason::on_server("the shell exited (status 0)", Some(0), false);
        assert_eq!(
            KeepTab::default().on_exit(OnExit::CloseTab, &clean),
            ExitOutcome::Close
        );
        let failed = CloseReason::on_server("the shell exited (status 3)", Some(3), false);
        assert_eq!(
            KeepTab::default().on_exit(OnExit::CloseTab, &failed),
            ExitOutcome::Keep
        );
        assert!(!connection_lost(&clean) && !connection_lost(&failed));
        assert!(connection_lost(&CloseReason::on_server(
            "the host stopped answering",
            None,
            true
        )));
        // An older server says neither: the tab stays, as before.
        let old = CloseReason::on_server("the shell exited", None, false);
        assert!(!connection_lost(&old));
        assert_eq!(
            KeepTab::default().on_exit(OnExit::CloseTab, &old),
            ExitOutcome::Keep
        );
    }
}
