// SPDX-License-Identifier: GPL-3.0-or-later
//! Output coalescing for the terminal view: everything queued on a session's
//! event channel is drained into one batch per frame, so a flood of small
//! chunks costs one model update and one redraw instead of thousands.

use std::time::Duration;

use opnterm_core::session::{CloseReason, SessionEvent};
use tokio::sync::mpsc::{self, error::TryRecvError};

/// Upper bound of output fed to the model per frame. Larger bursts are split
/// over several frames so input and rendering stay responsive.
pub const BATCH_BUDGET: usize = 512 * 1024;

/// Minimum time between two redraw notifications from the pump (~120 Hz).
pub const FRAME_INTERVAL: Duration = Duration::from_millis(8);

/// Output collected for one frame.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pub data: Vec<u8>,
    /// Set when the session ended; no events follow.
    pub closed: Option<CloseReason>,
}

/// Reason used when the event channel ends without a `Closed` event.
pub fn channel_ended() -> CloseReason {
    CloseReason::Error("session ended".into())
}

/// Starts a batch with `first` (already received) and appends whatever is
/// queued, without waiting, until the queue is empty, `budget` bytes are
/// collected, or the session closes. Data is never split or dropped.
pub fn drain_batch(
    first: SessionEvent,
    rx: &mut mpsc::Receiver<SessionEvent>,
    budget: usize,
) -> Batch {
    let mut batch = Batch::default();
    let mut next = Some(first);
    while let Some(ev) = next.take() {
        match ev {
            SessionEvent::Data(d) => batch.data.extend_from_slice(&d),
            SessionEvent::Closed { reason } => {
                batch.closed = Some(reason);
                return batch;
            }
        }
        if batch.data.len() >= budget {
            return batch;
        }
        next = match rx.try_recv() {
            Ok(ev) => Some(ev),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                batch.closed = Some(channel_ended());
                None
            }
        };
    }
    batch
}

/// The banner text for a closed session.
pub fn close_reason_text(r: &CloseReason) -> String {
    match r {
        CloseReason::Exited(Some(0)) | CloseReason::Exited(None) => "Process exited".into(),
        CloseReason::Exited(Some(code)) => format!("Process exited with code {code}"),
        CloseReason::RemoteClosed => "Connection closed".into(),
        CloseReason::Timeout => "Connection timed out".into(),
        CloseReason::Error(e) => e.clone(),
    }
}
