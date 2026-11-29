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
