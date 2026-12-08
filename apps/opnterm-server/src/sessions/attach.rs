// SPDX-License-Identifier: AGPL-3.0-or-later
//! Attaching to a session running on the server, from the browser or the
//! apps: a one-time ticket (an API call with the access token), then a
//! WebSocket, as for the relay.
//!
//! A terminal viewer first gets [`Notice::Attached`], then the screen as it
//! is now (with the viewer's size applied), then the output as it comes;
//! what it sends is typed into the session, and [`Control::Resize`] resizes
//! it (the last viewer to resize wins). Several devices can watch and type
//! at once. Leaving does not end the session.
//!
//! An SFTP attachment carries an `sftp` channel on the session's SSH
//! connection, so the device runs SFTP itself over it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State as S};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use opnterm_core::session::SessionInput;
use opnterm_proto::ErrorCode;
use opnterm_proto::relay::CLOSE_REFUSED;
use opnterm_proto::server_sessions::{
    Control, EXEC_COMMAND_MAX, ExecRequest, ExecResponse, Notice, Purpose, Size, TICKET_TTL_SECS,
    TicketRequest, TicketResponse, close,
};
use rusqlite::OptionalExtension;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use super::live::{Running, Viewer};
use crate::api::{ApiJson, AuthUser, State};
use crate::crypto::{hash_token, new_token};
use crate::error::AppError;
use crate::relay::origin_of;

/// Tickets waiting to be used, per account.
const MAX_TICKETS_PER_USER: usize = 20;
/// Pings keep proxies from closing a quiet connection.
const PING_EVERY: Duration = Duration::from_secs(30);
/// How often an attachment checks that its sign-in still exists.
const SIGN_IN_CHECK: Duration = Duration::from_secs(60);
/// Largest message sent to a viewer.
const CHUNK: usize = 32 * 1024;
/// Largest message a viewer may send.
const MAX_MESSAGE: usize = 256 * 1024;

pub struct Ticket {
    uid: String,
    sid: String,
    session: Uuid,
    purpose: Purpose,
    size: Option<Size>,
    expires: Instant,
}

/// Attach tickets, in memory only.
#[derive(Default)]
pub struct Tickets {
    map: Mutex<HashMap<[u8; 32], Ticket>>,
}

impl Tickets {
    fn insert(&self, token: &str, t: Ticket) -> Result<(), AppError> {
        let mut m = self.map.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        m.retain(|_, v| v.expires > now);
        if m.values().filter(|v| v.uid == t.uid).count() >= MAX_TICKETS_PER_USER {
            return Err(AppError::Api(
                ErrorCode::ServerSessionsBusy,
                "too many attachments are starting at once",
            ));
        }
        m.insert(hash_token(token), t);
        Ok(())
    }

    fn take(&self, token: &str) -> Option<Ticket> {
        let mut m = self.map.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        m.retain(|_, v| v.expires > now);
        m.remove(&hash_token(token))
    }
}

/// `POST /v1/server-sessions/running/{id}/ticket`.
pub async fn ticket(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<TicketRequest>,
) -> Result<Json<TicketResponse>, AppError> {
    let id = Uuid::parse_str(&id).map_err(|_| AppError::code(ErrorCode::NotFound))?;
    let r = state
        .live
        .get(&user.uid, id)
        .ok_or(AppError::code(ErrorCode::NotFound))?;
    match req.purpose {
        Purpose::Terminal if r.terminal.is_none() => {
            return Err(AppError::bad_request("this session has no terminal"));
        }
        Purpose::Sftp if r.ssh.is_none() => {
            return Err(AppError::bad_request("Files need an SSH host (SFTP)"));
        }
        _ => {}
    }
    if !r.has_room() {
        return Err(AppError::Api(
            ErrorCode::ServerSessionsBusy,
            "this session has as many devices attached as the server allows",
        ));
    }
    let token = new_token();
    state.tickets.insert(
        &token,
        Ticket {
            uid: user.uid,
            sid: user.sid,
            session: id,
            purpose: req.purpose,
            size: req.size.map(Size::clamped),
            expires: Instant::now() + Duration::from_secs(TICKET_TTL_SECS),
        },
    )?;
    Ok(Json(TicketResponse {
        ticket: token,
        expires_in: TICKET_TTL_SECS,
    }))
}

/// How long [`exec`] waits for a command (the SSH client's own limit is
/// shorter).
const EXEC_WAIT: Duration = Duration::from_secs(30);

/// `POST /v1/server-sessions/running/{id}/exec`: runs one command on the
/// session's SSH connection, as the session's own user, and returns its
/// output. It counts as the session being used (a Files session stays up
/// while a tmux browser on it refreshes), except the status line's host
/// figures, asked for every few seconds: they would keep an idle session
/// up forever (#115).
pub async fn exec(
    S(state): S<State>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<ExecRequest>,
) -> Result<Json<ExecResponse>, AppError> {
    let id = Uuid::parse_str(&id).map_err(|_| AppError::code(ErrorCode::NotFound))?;
    if req.command.is_empty() || req.command.len() > EXEC_COMMAND_MAX {
        return Err(AppError::bad_request("the command is empty or too long"));
    }
    let r = state
        .live
        .get(&user.uid, id)
        .ok_or(AppError::code(ErrorCode::NotFound))?;
    let Some(ssh) = r.ssh.clone() else {
        return Err(AppError::bad_request("commands need an SSH host"));
    };
    let used = req.command != opnterm_metrics::BAR_COMMAND;
    if used {
        r.touch();
    }
    let out = tokio::time::timeout(EXEC_WAIT, ssh.exec_output(&req.command))
        .await
        .map_err(|_| AppError::bad_request("the command did not finish"))?
        .map_err(|e| AppError::Told(ErrorCode::BadRequest, format!("the command failed: {e}")))?;
    if used {
        r.touch();
    }
    Ok(Json(ExecResponse {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        status: out.status,
    }))
}

#[derive(serde::Deserialize)]
pub struct TicketQuery {
    ticket: String,
}

/// `GET /v1/server-sessions/attach?ticket=` (WebSocket).
pub async fn connect(
    S(state): S<State>,
    headers: HeaderMap,
    Query(q): Query<TicketQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    // Browsers say which page opened the WebSocket: only this server's own
    // (the apps send no Origin).
    if let Some(origin) = headers.get(header::ORIGIN) {
        let ok = origin
            .to_str()
            .is_ok_and(|o| o.eq_ignore_ascii_case(origin_of(&state.public_url)));
        if !ok {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let ticket = state.tickets.take(&q.ticket);
    ws.max_message_size(MAX_MESSAGE)
        .on_upgrade(move |socket| run(state, socket, ticket))
}

async fn close_with(mut socket: WebSocket, code: u16, reason: &str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: truncate(reason).into(),
        })))
        .await;
}

/// A close reason fits in 123 bytes.
fn truncate(s: &str) -> &str {
    if s.len() <= 120 {
        return s;
    }
    let mut end = 120;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

async fn run(state: State, socket: WebSocket, ticket: Option<Ticket>) {
    let Some(t) = ticket else {
        return close_with(
            socket,
            CLOSE_REFUSED,
            "the attach ticket is not valid or has expired",
        )
        .await;
    };
    let Some(r) = state.live.get(&t.uid, t.session) else {
        return close_with(socket, close::ENDED, "the session has ended").await;
    };
    let Some(viewer) = r.viewer() else {
        return close_with(
            socket,
            close::FULL,
            "this session has as many devices attached as the server allows",
        )
        .await;
    };
    match t.purpose {
        Purpose::Terminal => terminal(state, socket, t, r, viewer).await,
        Purpose::Sftp => sftp(state, socket, t, r, viewer).await,
    }
}

/// How an attachment ended.
enum Out {
    /// The viewer left (or went away): nothing more to send.
    Left,
    Close(u16, String),
}

/// Sends `bytes` in chunks of at most [`CHUNK`].
async fn send_chunks(socket: &mut WebSocket, bytes: &[u8]) -> bool {
    for c in bytes.chunks(CHUNK) {
        if socket
            .send(Message::Binary(Bytes::copy_from_slice(c)))
            .await
            .is_err()
        {
            return false;
        }
    }
    true
}

fn notice(n: &Notice) -> Message {
    Message::Text(serde_json::to_string(n).unwrap_or_default().into())
}

async fn terminal(
    state: State,
    mut socket: WebSocket,
    t: Ticket,
    r: Arc<Running>,
    _viewer: Viewer,
) {
    let term = r
        .terminal
        .as_ref()
        .expect("checked when the ticket was issued");
    let mut ended = r.ended();
    let already = ended.borrow().clone();
    if let Some(why) = already {
        return close_with(socket, close::ENDED, &why).await;
    }
    let resized = match t.size {
        Some(size) => term.resize(size).await,
        None => false,
    };
    let (snapshot, mut output, alternate) = {
        let s = term.screen.lock().unwrap_or_else(|p| p.into_inner());
        (s.snapshot(), term.output.subscribe(), s.alternate())
    };
    if !resized && alternate {
        term.nudge().await;
    }
    if socket
        .send(notice(&Notice::Attached { session: r.info() }))
        .await
        .is_err()
        || !send_chunks(&mut socket, &snapshot).await
    {
        return;
    }
    drop(snapshot);
    let mut shutdown = state.relay.stopping();
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut check = tokio::time::interval(SIGN_IN_CHECK);
    check.tick().await;
    let out = loop {
        tokio::select! {
            m = output.recv() => match m {
                Ok(b) => {
                    if socket.send(Message::Binary(b)).await.is_err() {
                        break Out::Left;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    // Too far behind: the screen as it is now, instead of
                    // what was missed.
                    let snap = {
                        let s = term.screen.lock().unwrap_or_else(|p| p.into_inner());
                        output = term.output.subscribe();
                        s.snapshot()
                    };
                    if !send_chunks(&mut socket, &snap).await {
                        break Out::Left;
                    }
                }
                // The session's task is gone: its end follows.
                Err(RecvError::Closed) => {
                    let _ = ended.changed().await;
                    let why = ended.borrow().clone().unwrap_or_else(|| "the session ended".into());
                    break Out::Close(close::ENDED, why);
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(b))) => {
                    r.touch();
                    if term.input.send(SessionInput::Data(b)).await.is_err() {
                        break Out::Close(close::ENDED, "the session ended".into());
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    if let Ok(Control::Resize { cols, rows }) = serde_json::from_str(&text) {
                        term.resize(Size { cols, rows }).await;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break Out::Left,
                // Pings are answered by axum.
                Some(Ok(_)) => {}
            },
            _ = ended.changed() => {
                let why = ended.borrow().clone().unwrap_or_else(|| "the session ended".into());
                break Out::Close(close::ENDED, why);
            }
            _ = ping.tick() => {
                if socket.send(Message::Ping(Bytes::new())).await.is_err() {
                    break Out::Left;
                }
            }
            _ = check.tick() => {
                if !signed_in(&state, &t.uid, &t.sid).await {
                    break Out::Close(close::SIGNED_OUT, "you were signed out on this device".into());
                }
            }
            _ = shutdown.changed() => break Out::Close(1001, "the server is stopping".into()),
        }
    };
    if let Out::Close(code, why) = out {
        if code == close::ENDED {
            let _ = socket
                .send(notice(&Notice::Ended {
                    reason: why.clone(),
                }))
                .await;
        }
        close_with(socket, code, &why).await;
    }
}

async fn sftp(state: State, mut socket: WebSocket, t: Ticket, r: Arc<Running>, _viewer: Viewer) {
    let ssh = r.ssh.clone().expect("checked when the ticket was issued");
    let mut ended = r.ended();
    let channel = match ssh.open_subsystem("sftp").await {
        Ok(c) => c,
        Err(e) => {
            return close_with(
                socket,
                opnterm_proto::relay::CLOSE_CONNECT_FAILED,
                &format!("SFTP is not available: {e}"),
            )
            .await;
        }
    };
    let (mut rd, mut wr) = tokio::io::split(channel);
    let mut shutdown = state.relay.stopping();
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut check = tokio::time::interval(SIGN_IN_CHECK);
    check.tick().await;
    let mut buf = vec![0u8; CHUNK];
    let out = loop {
        tokio::select! {
            n = rd.read(&mut buf) => match n {
                Ok(0) | Err(_) => break Out::Close(
                    opnterm_proto::relay::CLOSE_HOST_CLOSED,
                    "the host ended SFTP".into(),
                ),
                Ok(n) => {
                    if socket.send(Message::Binary(Bytes::copy_from_slice(&buf[..n]))).await.is_err() {
                        break Out::Left;
                    }
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(b))) => {
                    r.touch();
                    if wr.write_all(&b).await.is_err() {
                        break Out::Close(
                            opnterm_proto::relay::CLOSE_HOST_CLOSED,
                            "the host ended SFTP".into(),
                        );
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break Out::Left,
                Some(Ok(_)) => {}
            },
            _ = ended.changed() => {
                let why = ended.borrow().clone().unwrap_or_else(|| "the session ended".into());
                break Out::Close(close::ENDED, why);
            }
            _ = ping.tick() => {
                if socket.send(Message::Ping(Bytes::new())).await.is_err() {
                    break Out::Left;
                }
            }
            _ = check.tick() => {
                if !signed_in(&state, &t.uid, &t.sid).await {
                    break Out::Close(close::SIGNED_OUT, "you were signed out on this device".into());
                }
            }
            _ = shutdown.changed() => break Out::Close(1001, "the server is stopping".into()),
        }
    };
    let _ = wr.shutdown().await;
    if let Out::Close(code, why) = out {
        close_with(socket, code, &why).await;
    }
}

/// The sign-in that attached still exists and its account is enabled.
async fn signed_in(state: &State, uid: &str, sid: &str) -> bool {
    let (uid, sid) = (uid.to_string(), sid.to_string());
    state
        .db
        .call(move |c| {
            let disabled: Option<bool> = c
                .query_row(
                    "SELECT u.disabled FROM sessions s JOIN users u ON u.id = s.user_id
                     WHERE s.id = ?1 AND s.user_id = ?2",
                    [&sid, &uid],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(disabled == Some(false))
        })
        .await
        // A database hiccup is not a sign-out.
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket(uid: &str, secs: u64) -> Ticket {
        Ticket {
            uid: uid.into(),
            sid: "s".into(),
            session: Uuid::new_v4(),
            purpose: Purpose::Terminal,
            size: None,
            expires: Instant::now() + Duration::from_secs(secs),
        }
    }

    #[test]
    fn tickets_are_single_use_and_capped() {
        let t = Tickets::default();
        t.insert("one", ticket("a", 30)).unwrap();
        assert!(t.take("two").is_none());
        assert!(t.take("one").is_some());
        assert!(t.take("one").is_none(), "used up");
        for i in 0..MAX_TICKETS_PER_USER {
            t.insert(&format!("k{i}"), ticket("a", 30)).unwrap();
        }
        assert!(t.insert("more", ticket("a", 30)).is_err());
        assert!(t.insert("other", ticket("b", 30)).is_ok());
        // Expired ones are not taken.
        t.insert("old", ticket("c", 0)).unwrap();
        assert!(t.take("old").is_none());
    }

    #[test]
    fn close_reasons_fit() {
        assert_eq!(truncate("short"), "short");
        let long = "é".repeat(100);
        assert!(truncate(&long).len() <= 120);
        assert!(long.starts_with(truncate(&long)));
    }
}
