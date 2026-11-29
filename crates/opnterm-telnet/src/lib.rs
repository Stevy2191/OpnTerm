// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Telnet support for OpnTerm.

mod negotiate;

use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use bytes::Bytes;
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput, TermSize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

pub use negotiate::Negotiator;

const TERM_TYPE: &str = "xterm-256color";

fn lock(n: &Mutex<Negotiator>) -> MutexGuard<'_, Negotiator> {
    n.lock().unwrap_or_else(|p| p.into_inner())
}

/// Connects over TCP and starts a telnet session.
pub async fn connect_tcp(host: &str, port: u16, size: TermSize) -> io::Result<SessionHandle> {
    let stream = tokio::net::TcpStream::connect((host, port)).await?;
    let _ = stream.set_nodelay(true);
    Ok(start(stream, size).await)
}

/// Runs a telnet session over any byte stream.
pub async fn start<S>(stream: S, size: TermSize) -> SessionHandle
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (event_tx, event_rx) = mpsc::channel(256);
    let (input_tx, input_rx) = mpsc::channel(64);
    let neg = Arc::new(Mutex::new(Negotiator::new(TERM_TYPE, size)));
    tokio::spawn(supervise(stream, neg, event_tx, input_rx));
    SessionHandle {
        events: event_rx,
        input: input_tx,
    }
}

async fn supervise<S>(
    stream: S,
    neg: Arc<Mutex<Negotiator>>,
    events: mpsc::Sender<SessionEvent>,
    input: mpsc::Receiver<SessionInput>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (rd, wr) = tokio::io::split(stream);
    let (reply_tx, reply_rx) = mpsc::channel::<Vec<u8>>(64);
    let mut reader = tokio::spawn(read_loop(rd, neg.clone(), events.clone(), reply_tx));
    let mut writer = tokio::spawn(write_loop(wr, neg, input, reply_rx));

    // Whichever side finishes first decides the reason; exactly one Closed.
    let reason = tokio::select! {
        r = &mut reader => {
            writer.abort();
            r.unwrap_or(CloseReason::Error("telnet reader failed".into()))
        }
        w = &mut writer => {
            reader.abort();
            w.unwrap_or(CloseReason::Error("telnet writer failed".into()))
        }
    };
    let _ = events.send(SessionEvent::Closed { reason }).await;
}

async fn read_loop<R: AsyncRead + Unpin>(
    mut rd: R,
    neg: Arc<Mutex<Negotiator>>,
    events: mpsc::Sender<SessionEvent>,
    replies: mpsc::Sender<Vec<u8>>,
) -> CloseReason {
    let mut buf = vec![0u8; 8192];
    loop {
        match rd.read(&mut buf).await {
            Ok(0) => return CloseReason::RemoteClosed,
            Ok(n) => {
                let (term, reply) = lock(&neg).on_bytes(&buf[..n]);
                if !reply.is_empty() && replies.send(reply).await.is_err() {
                    return CloseReason::RemoteClosed;
                }
                if !term.is_empty()
                    && events
                        .send(SessionEvent::Data(Bytes::from(term)))
                        .await
                        .is_err()
                {
                    // Nobody is listening any more.
                    return CloseReason::Exited(None);
                }
            }
            Err(e) => return CloseReason::Error(e.to_string()),
        }
    }
}

async fn write_loop<W: AsyncWrite + Unpin>(
    mut wr: W,
    neg: Arc<Mutex<Negotiator>>,
    mut input: mpsc::Receiver<SessionInput>,
    mut replies: mpsc::Receiver<Vec<u8>>,
) -> CloseReason {
    loop {
        let out = tokio::select! {
            r = replies.recv() => match r {
                Some(r) => r,
                None => return CloseReason::RemoteClosed,
            },
            i = input.recv() => match i {
                Some(SessionInput::Data(d)) => lock(&neg).encode_input(&d),
                Some(SessionInput::Resize(s)) => lock(&neg).resize(s),
                Some(SessionInput::Close) | None => {
                    let _ = wr.shutdown().await;
                    return CloseReason::Exited(None);
                }
            },
        };
        if out.is_empty() {
            continue;
        }
        if let Err(e) = wr.write_all(&out).await {
            return CloseReason::Error(e.to_string());
        }
        if let Err(e) = wr.flush().await {
            return CloseReason::Error(e.to_string());
        }
    }
}
