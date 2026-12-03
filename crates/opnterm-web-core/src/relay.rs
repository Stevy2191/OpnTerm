// SPDX-License-Identifier: GPL-3.0-or-later
//! A TCP connection through the server's relay (`opnterm_proto::relay`),
//! as a byte stream russh can use.
//!
//! Browser objects are not `Send` and russh wants a `Send` stream, so the
//! WebSocket is bridged to an in-memory pipe by two small tasks (measured
//! in phase W0: it costs little).

use std::cell::RefCell;
use std::rc::Rc;

use futures::StreamExt;
use futures::channel::mpsc;
use opnterm_proto::{RelayConnected, RelayProtocol, RelayTicketRequest, paths, relay};
use opnterm_sync::{ServerClient, SharedSession, SyncError, relay_ticket};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{BinaryType, CloseEvent, MessageEvent, WebSocket};

use crate::FetchTransport;

/// Bytes buffered between the WebSocket and russh, each way.
const PIPE: usize = 256 * 1024;
/// Largest message sent to the relay.
const CHUNK: usize = 32 * 1024;

/// Why the relay closed, once it has (shared with the session, which says
/// so when the connection ends).
pub type CloseNote = Rc<RefCell<Option<String>>>;

pub struct RelayStream {
    pub stream: DuplexStream,
    /// `ip:port` the server connected to.
    pub address: String,
    pub closed: CloseNote,
}

enum Incoming {
    Text(String),
    Binary(Vec<u8>),
    Closed(u16, String),
}

/// What the relay's close code means, in the user's words.
pub fn close_text(code: u16, reason: &str) -> String {
    let reason = opnterm_sync::server_text(reason);
    match code {
        1000 | 1005 => "the connection was closed".into(),
        1001 => "the server is restarting".into(),
        relay::CLOSE_CONNECT_FAILED
        | relay::CLOSE_REFUSED
        | relay::CLOSE_BUSY
        | relay::CLOSE_IDLE
        | relay::CLOSE_SIGNED_OUT
        | relay::CLOSE_HOST_CLOSED
            if !reason.is_empty() =>
        {
            reason
        }
        _ => "the connection to the server was lost".into(),
    }
}

/// The `ws(s)://` URL of `path` on the page's own server.
pub(crate) fn ws_url(path: &str) -> Result<String, String> {
    let loc = web_sys::window().ok_or("no window")?.location();
    let proto = loc.protocol().map_err(|_| "no location")?;
    let host = loc.host().map_err(|_| "no location")?;
    let scheme = if proto == "https:" { "wss" } else { "ws" };
    Ok(format!("{scheme}://{host}{path}"))
}

fn ticket_error(e: SyncError) -> String {
    e.user_message()
}

/// Asks the server to connect to `host:port` and returns the connection.
pub async fn open(
    client: &ServerClient<FetchTransport>,
    shared: &SharedSession,
    host: &str,
    port: u16,
    protocol: RelayProtocol,
) -> Result<RelayStream, String> {
    let req = RelayTicketRequest {
        host: host.to_string(),
        port,
        protocol,
    };
    let ticket = relay_ticket(client, shared, &req)
        .await
        .map_err(ticket_error)?;
    let url = ws_url(&format!(
        "{}?ticket={}",
        paths::RELAY,
        js_sys::encode_uri_component(&ticket.ticket)
    ))?;
    let ws = WebSocket::new(&url).map_err(|_| "the browser refused the connection".to_string())?;
    ws.set_binary_type(BinaryType::Arraybuffer);

    let (tx, mut rx) = mpsc::unbounded::<Incoming>();
    let on_message = {
        let tx = tx.clone();
        Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            let data = e.data();
            let msg = if let Ok(buf) = data.clone().dyn_into::<js_sys::ArrayBuffer>() {
                Incoming::Binary(js_sys::Uint8Array::new(&buf).to_vec())
            } else if let Some(s) = data.as_string() {
                Incoming::Text(s)
            } else {
                return;
            };
            let _ = tx.unbounded_send(msg);
        })
    };
    let on_close = Closure::<dyn FnMut(CloseEvent)>::new(move |e: CloseEvent| {
        let _ = tx.unbounded_send(Incoming::Closed(e.code(), e.reason()));
        tx.close_channel();
    });
    ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));

    // The first message says the server connected; a close says why not.
    let address = match rx.next().await {
        Some(Incoming::Text(t)) => serde_json::from_str::<RelayConnected>(&t)
            .map(|c| c.address)
            .map_err(|_| "the server sent something unexpected".to_string())?,
        Some(Incoming::Closed(code, reason)) => return Err(close_text(code, &reason)),
        Some(Incoming::Binary(_)) | None => {
            let _ = ws.close();
            return Err("the server sent something unexpected".into());
        }
    };

    let closed: CloseNote = Rc::new(RefCell::new(None));
    let (ours, theirs) = tokio::io::duplex(PIPE);
    let (mut rd, mut wr) = tokio::io::split(ours);
    // Relay -> russh. Owns the event handlers, so they live as long as the
    // connection does.
    let note = closed.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let _handlers = (on_message, on_close);
        while let Some(msg) = rx.next().await {
            match msg {
                Incoming::Binary(b) => {
                    if wr.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Incoming::Closed(code, reason) => {
                    note.borrow_mut().get_or_insert(close_text(code, &reason));
                    break;
                }
                Incoming::Text(_) => {}
            }
        }
        let _ = wr.shutdown().await;
    });
    // russh -> relay.
    let sock = ws.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let mut buf = vec![0u8; CHUNK];
        loop {
            match rd.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if sock.send_with_u8_array(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sock.close();
    });
    Ok(RelayStream {
        stream: theirs,
        address,
        closed,
    })
}
