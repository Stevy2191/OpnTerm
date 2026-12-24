// SPDX-License-Identifier: GPL-3.0-or-later
//! Attaching to a session running on the server, from the apps
//! (`opnterm_proto::server_sessions`): a ticket, then a WebSocket on the
//! app's own HTTPS client ([`HttpTransport::websocket`]).
//!
//! A terminal comes back as a [`SessionHandle`], like a direct connection.
//! Closing it leaves the session running on the server (detach); a
//! session that ended there reports [`CloseReason::Exited`] after a line
//! saying why, and a lost connection to the server [`CloseReason::Error`],
//! which the apps treat as a dropped connection (and attach again).

use futures_util::{SinkExt, StreamExt};
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput};
use opnterm_proto::paths;
use opnterm_proto::server_sessions::{
    Control, Notice, Purpose, Running, Size, TicketRequest, close,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::server_run::ended_line;
use crate::{HttpTransport, ServerClient, SharedSession, SyncError};

type Ws = WebSocketStream<reqwest::Upgraded>;

/// Why the WebSocket did not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsRefused {
    Network(String),
    /// The server answered with this HTTP status instead.
    Status(u16),
}

impl From<WsRefused> for SyncError {
    fn from(e: WsRefused) -> SyncError {
        match e {
            WsRefused::Network(m) => SyncError::Network(m),
            WsRefused::Status(s) => {
                SyncError::Protocol(format!("the server refused to attach (HTTP {s})"))
            }
        }
    }
}

/// Bytes buffered between the WebSocket and SFTP, each way.
const PIPE: usize = 256 * 1024;
/// Largest message sent.
const CHUNK: usize = 32 * 1024;

/// An attached terminal.
pub struct Attached {
    pub session: Running,
    pub handle: SessionHandle,
}

async fn open(
    client: &ServerClient<HttpTransport>,
    shared: &SharedSession,
    id: Uuid,
    purpose: Purpose,
    size: Option<Size>,
) -> Result<Ws, SyncError> {
    let t =
        crate::server_session_ticket(client, shared, id, &TicketRequest { purpose, size }).await?;
    let ticket: String = url::form_urlencoded::byte_serialize(t.ticket.as_bytes()).collect();
    Ok(client
        .transport()
        .websocket(&format!(
            "{}?ticket={ticket}",
            paths::SERVER_SESSIONS_ATTACH
        ))
        .await?)
}

/// A close's reason, in the user's words.
fn close_text(code: u16, reason: &str) -> String {
    let reason = crate::server_text(reason);
    match code {
        1001 => "the server is restarting".into(),
        _ if !reason.is_empty() => reason,
        close::SIGNED_OUT => "you were signed out of the server".into(),
        _ => "the connection to the server was lost".into(),
    }
}

/// Attaches to the terminal of session `id`, at `size`.
pub async fn attach_terminal(
    client: &ServerClient<HttpTransport>,
    shared: &SharedSession,
    id: Uuid,
    size: Size,
) -> Result<Attached, SyncError> {
    let mut ws = open(client, shared, id, Purpose::Terminal, Some(size)).await?;
    let session = loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) => match serde_json::from_str::<Notice>(&t) {
                Ok(Notice::Attached { session }) => break session,
                _ => {
                    return Err(SyncError::Protocol(
                        "the server sent something unexpected".into(),
                    ));
                }
            },
            Some(Ok(Message::Close(f))) => {
                let (code, reason) = f
                    .map(|f| (u16::from(f.code), f.reason.to_string()))
                    .unwrap_or((1005, String::new()));
                return Err(SyncError::Network(close_text(code, &reason)));
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(_)) => {
                return Err(SyncError::Protocol(
                    "the server sent something unexpected".into(),
                ));
            }
            Some(Err(e)) => return Err(SyncError::Network(e.to_string())),
            None => {
                return Err(SyncError::Network(
                    "the server closed the connection".into(),
                ));
            }
        }
    };
    let (event_tx, event_rx) = mpsc::channel(256);
    let (input_tx, input_rx) = mpsc::channel(64);
    tokio::spawn(pump(ws, event_tx, input_rx));
    Ok(Attached {
        session,
        handle: SessionHandle {
            events: event_rx,
            input: input_tx,
        },
    })
}

async fn pump(
    mut ws: Ws,
    events: mpsc::Sender<SessionEvent>,
    mut input: mpsc::Receiver<SessionInput>,
) {
    let mut ended: Option<String> = None;
    let mut how = CloseReason::Exited(None);
    let reason = loop {
        tokio::select! {
            m = ws.next() => match m {
                Some(Ok(Message::Binary(b))) => {
                    if events.send(SessionEvent::Data(b)).await.is_err() {
                        let _ = ws.close(None).await;
                        return;
                    }
                }
                Some(Ok(Message::Text(t))) => {
                    if let Ok(Notice::Ended {
                        reason,
                        status,
                        lost,
                    }) = serde_json::from_str(&t)
                    {
                        how = CloseReason::on_server(&reason, status, lost);
                        ended = Some(reason);
                    }
                }
                Some(Ok(Message::Close(f))) => {
                    let (code, why) = f
                        .map(|f| (u16::from(f.code), f.reason.to_string()))
                        .unwrap_or((1005, String::new()));
                    if code == close::ENDED {
                        break Ended::OnServer(ended.take().unwrap_or(why));
                    }
                    break Ended::Lost(close_text(code, &why));
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break Ended::Lost("the connection to the server was lost".into()),
            },
            i = input.recv() => match i {
                Some(SessionInput::Data(d)) => {
                    if ws.send(Message::Binary(d)).await.is_err() {
                        break Ended::Lost("the connection to the server was lost".into());
                    }
                }
                Some(SessionInput::Resize(s)) => {
                    let c = Control::Resize { cols: s.cols, rows: s.rows };
                    let text = serde_json::to_string(&c).unwrap_or_default();
                    if ws.send(Message::Text(text.into())).await.is_err() {
                        break Ended::Lost("the connection to the server was lost".into());
                    }
                }
                // Detach: the session keeps running on the server.
                Some(SessionInput::Close) | None => {
                    let _ = ws.close(None).await;
                    break Ended::Detached;
                }
            },
        }
    };
    let reason = match reason {
        Ended::OnServer(why) => {
            let _ = events
                .send(SessionEvent::Data(ended_line(&why).into_bytes().into()))
                .await;
            how
        }
        Ended::Detached => CloseReason::Exited(None),
        Ended::Lost(why) => CloseReason::Error(why),
    };
    let _ = events.send(SessionEvent::Closed { reason }).await;
}

enum Ended {
    OnServer(String),
    Detached,
    Lost(String),
}

/// Opens SFTP on session `id`'s connection, as a byte stream for
/// `opnterm_ssh::sftp::Remote::new`.
pub async fn attach_sftp(
    client: &ServerClient<HttpTransport>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<DuplexStream, SyncError> {
    let ws = open(client, shared, id, Purpose::Sftp, None).await?;
    let (ours, theirs) = tokio::io::duplex(PIPE);
    tokio::spawn(bridge(ws, ours));
    Ok(theirs)
}

/// Moves bytes between the WebSocket and the pipe until either ends.
async fn bridge(mut ws: Ws, pipe: DuplexStream) {
    let (mut rd, mut wr) = tokio::io::split(pipe);
    let mut buf = vec![0u8; CHUNK];
    loop {
        tokio::select! {
            m = ws.next() => match m {
                Some(Ok(Message::Binary(b))) => {
                    if wr.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            n = rd.read(&mut buf) => match n {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if ws.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                        break;
                    }
                }
            },
        }
    }
    let _ = wr.shutdown().await;
    let _ = ws.close(None).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_texts() {
        assert_eq!(close_text(1001, ""), "the server is restarting");
        assert_eq!(
            close_text(close::SIGNED_OUT, ""),
            "you were signed out of the server"
        );
        assert_eq!(close_text(4999, "too slow"), "too slow");
        assert_eq!(
            close_text(1006, ""),
            "the connection to the server was lost"
        );
    }
}
