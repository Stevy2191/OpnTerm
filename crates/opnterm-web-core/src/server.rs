// SPDX-License-Identifier: GPL-3.0-or-later
//! Sessions the server runs (server sessions), from the browser: started
//! for hosts set to run on the server, attached to over a WebSocket,
//! listed and ended. Closing a tab leaves its session running; another
//! tab or device attaches to it again.
//!
//! The same rule as the apps (Q8): when the server can't run a session,
//! [`StartOutcome::Unavailable`] says why and the page connects as usual
//! (through the relay, encrypted from the tab) instead.

use std::cell::RefCell;
use std::rc::Rc;

use futures::StreamExt;
use futures::channel::mpsc;
use opnterm_core::ids::HostId;
use opnterm_core::inherit::MonitorScope;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::session::{CloseReason, TermSize};
use opnterm_proto::paths;
use opnterm_proto::server_sessions::{
    Control, Kind, Notice, Purpose, Running, RunningList, Size, Target, TicketRequest, close,
};
use opnterm_ssh::auth::SshError;
use opnterm_ssh::known_hosts::HostKeyStatus;
use opnterm_sync::server_run::{self, StartError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{BinaryType, CloseEvent, MessageEvent, WebSocket};

use crate::connect::ConnectPlan;
use crate::relay::{CloseNote, ws_url};
use crate::session::{Ask, Event, Input, Net, Session, SftpConn, ssh_error};
use crate::view::WorkspaceView;

/// Bytes buffered between the WebSocket and SFTP, each way.
const PIPE: usize = 256 * 1024;
/// Largest message sent.
const CHUNK: usize = 32 * 1024;

/// How a start went, besides the host refusing.
pub enum StartOutcome {
    Running(Running),
    /// The server can't run it now: connect as usual, saying why
    /// ([`server_run::fallback_note`]).
    Unavailable(String),
    /// The account (or the server) runs as many sessions as allowed: the
    /// tab lists them to end one, and doesn't connect as usual (#116).
    AtLimit(String),
}

fn size_of(s: TermSize) -> Size {
    Size {
        cols: s.cols,
        rows: s.rows,
    }
}

/// The name of the hop at `host:port` in `plan`, for questions.
fn hop_name(plan: &ConnectPlan, host: &str, port: u16) -> String {
    std::iter::once(&plan.target)
        .chain(plan.jumps.iter())
        .find(|h| h.port == port && h.address.eq_ignore_ascii_case(host))
        .map_or_else(|| host.to_string(), |h| h.name.clone())
}

/// The server sessions key this browser pinned for the account.
async fn pinned(net: &Net) -> Option<[u8; 32]> {
    let name = crate::account::sessions_pin_name(net.shared.user().id);
    crate::browser::load(&name)
        .await
        .and_then(|s| crate::account::decode_pin(&s))
}

/// The pinned key, pinning the one the server shows when this browser has
/// none yet (trust on first use, as at sign-in). A key that changed is never
/// pinned here: that still takes "Trust the new key" in Settings.
async fn pinned_or_pin(net: &Net) -> Option<[u8; 32]> {
    if let Some(key) = pinned(net).await {
        return Some(key);
    }
    // Errors only mean nothing was pinned; the start then says why.
    let _ = crate::account::check_sessions_key(net.client.as_ref(), &net.shared).await;
    pinned(net).await
}

/// What the server gets to check a host by itself.
pub struct Checks {
    host: HostId,
    target: Target,
    monitor: MonitorScope,
}

impl Checks {
    /// For `host` of `ws`, or why the server can't check it.
    pub fn of(ws: &WorkspaceView, host: HostId) -> Result<Checks, String> {
        let h = ws.host(host).ok_or("this host is no longer in the vault")?;
        Ok(Checks {
            host,
            target: crate::connect::target_of(ws, h)?,
            monitor: crate::connect::monitor_of(ws, h),
        })
    }
}

/// Keeps a host's credential on the server, so the server checks
/// the host, without opening a session.
pub async fn keep_for_checks(net: &Net, checks: Checks) -> Result<(), String> {
    let pinned = pinned_or_pin(net).await;
    server_run::keep(
        &net.client,
        &net.shared,
        pinned.as_ref(),
        net.shared.user().id,
        checks.host.0,
        &checks.target,
        true,
        checks.monitor.ignore_mounts.clone(),
        opnterm_sync::level2::extras_of(&checks.monitor),
    )
    .await
}

/// Tells the server what to alert on for a host whose credential it keeps,
/// without sending the credential again (#127). A server that keeps nothing
/// for the host answers not found: nothing to change then.
pub async fn push_scope(
    net: &Net,
    host: Uuid,
    scope: &opnterm_core::inherit::MonitorScope,
) -> Result<(), String> {
    opnterm_sync::level2::set_scope(
        &net.client,
        &net.shared,
        host,
        &opnterm_sync::level2::scope_request(scope),
    )
    .await
    .map_err(|e| e.user_message())
}

/// Starts a session of `kind` on the server for `plan`'s host, which the
/// server reads from the workspace it was handed (#131). A host key the
/// server saw for the first time is asked about here, as when connecting
/// from the tab, then saved and synced, and the start tried once more.
/// `approval`: an approved request (#110), for a host a rule holds.
pub async fn start(
    net: &Net,
    plan: &ConnectPlan,
    kind: Kind,
    size: Option<TermSize>,
    ask: &Rc<dyn Ask>,
    approval: Option<Uuid>,
) -> Result<StartOutcome, String> {
    let mut asked = false;
    loop {
        let started = server_run::start(
            &net.client,
            &net.shared,
            server_run::Start {
                host: plan.host.0,
                // A page starts none: it can't listen on a port.
                no_forwards: true,
                kind,
                size: size.map(size_of),
                command: plan.command(),
                approval,
            },
        )
        .await;
        match started {
            Ok(r) => return Ok(StartOutcome::Running(r)),
            Err(StartError::Unavailable(why)) => return Ok(StartOutcome::Unavailable(why)),
            Err(StartError::AtLimit(why)) => return Ok(StartOutcome::AtLimit(why)),
            Err(StartError::Failed(m)) => return Err(m),
            Err(StartError::HostKeyChanged {
                host,
                port,
                expected,
                got,
            }) => {
                return Err(ssh_error(
                    &hop_name(plan, &host, port),
                    SshError::HostKeyMismatch { expected, got },
                ));
            }
            Err(StartError::HostKeyUnknown {
                host,
                port,
                algorithm,
                fingerprint,
                other_key_types,
            }) => {
                let name = hop_name(plan, &host, port);
                if asked {
                    return Err(ssh_error(&name, SshError::HostKeyRejected));
                }
                asked = true;
                let status = HostKeyStatus::Unknown {
                    host: host.clone(),
                    port,
                    algorithm: algorithm.clone(),
                    fingerprint: fingerprint.clone(),
                    other_key_types,
                };
                if !ask.host_key(&name, status).await {
                    return Err(ssh_error(&name, SshError::HostKeyRejected));
                }
                let entry = KnownHostEntry {
                    host,
                    port,
                    algorithm,
                    fingerprint_sha256: fingerprint,
                };
                // The server reads the trusted keys from the workspace.
                if let Err(e) = ask.save_trusted(entry).await {
                    return Ok(StartOutcome::Unavailable(format!(
                        "the host key you trusted was not saved: {e}"
                    )));
                }
            }
        }
    }
}

enum Incoming {
    Text(String),
    Binary(Vec<u8>),
    Closed(u16, String),
}

/// What a close means, in the user's words.
fn close_text(code: u16, reason: &str) -> String {
    let reason = opnterm_sync::server_text(reason);
    match code {
        1001 => "the server is restarting".into(),
        _ if !reason.is_empty() => reason,
        close::SIGNED_OUT => "you were signed out".into(),
        _ => "the connection to the server was lost".into(),
    }
}

/// Opens an attachment's WebSocket; messages arrive on the receiver.
async fn open_ws(
    net: &Net,
    id: Uuid,
    purpose: Purpose,
    size: Option<Size>,
) -> Result<(WebSocket, mpsc::UnboundedReceiver<Incoming>, Handlers), String> {
    let t = opnterm_sync::server_session_ticket(
        &net.client,
        &net.shared,
        id,
        &TicketRequest { purpose, size },
    )
    .await
    .map_err(|e| e.user_message())?;
    let url = ws_url(&format!(
        "{}?ticket={}",
        paths::SERVER_SESSIONS_ATTACH,
        js_sys::encode_uri_component(&t.ticket)
    ))?;
    let ws = WebSocket::new(&url).map_err(|_| "the browser refused the connection".to_string())?;
    ws.set_binary_type(BinaryType::Arraybuffer);
    let (tx, rx) = mpsc::unbounded::<Incoming>();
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
    // Returned once the socket is open (or has closed, which `rx` then
    // says): a send while it is still connecting would fail, and SFTP
    // sends its first message straight away.
    let (open_tx, open_rx) = futures::channel::oneshot::channel::<()>();
    let open_tx = Rc::new(RefCell::new(Some(open_tx)));
    let opened = move |o: &Rc<RefCell<Option<futures::channel::oneshot::Sender<()>>>>| {
        if let Some(t) = o.borrow_mut().take() {
            let _ = t.send(());
        }
    };
    let on_open = {
        let o = open_tx.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |_: web_sys::Event| opened(&o))
    };
    let on_close = Closure::<dyn FnMut(CloseEvent)>::new(move |e: CloseEvent| {
        let _ = tx.unbounded_send(Incoming::Closed(e.code(), e.reason()));
        tx.close_channel();
        opened(&open_tx);
    });
    ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));
    ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
    let _ = open_rx.await;
    Ok((ws, rx, Handlers(on_open, on_message, on_close)))
}

/// Keeps the WebSocket's handlers alive for as long as it is used.
struct Handlers(
    #[allow(dead_code)] Closure<dyn FnMut(web_sys::Event)>,
    #[allow(dead_code)] Closure<dyn FnMut(MessageEvent)>,
    #[allow(dead_code)] Closure<dyn FnMut(CloseEvent)>,
);

/// Attaches to the terminal of session `id`. Output goes to `events`; a
/// close of the returned [`Session`] detaches (the session keeps running).
pub async fn attach(
    net: &Net,
    id: Uuid,
    size: TermSize,
    events: Rc<dyn Fn(Event)>,
) -> Result<(Session, Running), String> {
    let (ws, mut rx, handlers) = open_ws(net, id, Purpose::Terminal, Some(size_of(size))).await?;
    let running = match rx.next().await {
        Some(Incoming::Text(t)) => match serde_json::from_str::<Notice>(&t) {
            Ok(Notice::Attached { session }) => session,
            _ => {
                let _ = ws.close();
                return Err("the server sent something unexpected".into());
            }
        },
        Some(Incoming::Closed(code, reason)) => return Err(close_text(code, &reason)),
        Some(Incoming::Binary(_)) | None => {
            let _ = ws.close();
            return Err("the server sent something unexpected".into());
        }
    };
    let (input_tx, mut input_rx) = mpsc::unbounded::<Input>();
    let detached = Rc::new(RefCell::new(false));
    // Page -> server.
    let sock = ws.clone();
    let by_page = detached.clone();
    wasm_bindgen_futures::spawn_local(async move {
        while let Some(i) = input_rx.next().await {
            let sent = match i {
                Input::Data(d) => sock.send_with_u8_array(&d),
                Input::Resize(s) => {
                    let c = Control::Resize {
                        cols: s.cols,
                        rows: s.rows,
                    };
                    sock.send_with_str(&serde_json::to_string(&c).unwrap_or_default())
                }
                Input::Close => break,
            };
            if sent.is_err() {
                break;
            }
        }
        *by_page.borrow_mut() = true;
        let _ = sock.close();
    });
    // Server -> page.
    wasm_bindgen_futures::spawn_local(async move {
        let _handlers = handlers;
        let mut ended: Option<String> = None;
        let (why, reason) = loop {
            match rx.next().await {
                Some(Incoming::Binary(b)) => events(Event::Data(b)),
                Some(Incoming::Text(t)) => {
                    if let Ok(Notice::Ended { reason }) = serde_json::from_str(&t) {
                        ended = Some(reason);
                    }
                }
                Some(Incoming::Closed(code, reason)) => {
                    break if *detached.borrow() {
                        (
                            "Detached. The session keeps running on the server.".to_string(),
                            CloseReason::RemoteClosed,
                        )
                    } else if code == close::ENDED {
                        // The server says why, not with what status.
                        let r = ended.take().unwrap_or(reason);
                        (
                            format!(
                                "The session on the server ended: {}.",
                                r.trim_end_matches('.')
                            ),
                            CloseReason::RemoteClosed,
                        )
                    } else {
                        let text = close_text(code, &reason);
                        (
                            format!(
                                "Lost the connection to the server ({text}). The session may \
                                 still be running there: Reconnect to attach again."
                            ),
                            CloseReason::Error(text),
                        )
                    };
                }
                None => {
                    break (
                        "Lost the connection to the server.".to_string(),
                        CloseReason::Error("the connection closed".into()),
                    );
                }
            }
        };
        events(Event::Closed(why, reason));
    });
    let session = Session::new(input_tx).on_server(net.clone(), running.id);
    Ok((session, running))
}

/// Starts a Files session for `plan`'s host on the server and opens SFTP
/// on it. `Ok(None)`: the server can't run it (why in the string), so the
/// tab connects as usual. `approval`: an approved request (#110), for a
/// host a rule holds.
pub async fn open_sftp(
    net: &Net,
    plan: &ConnectPlan,
    ask: Rc<dyn Ask>,
    approval: Option<Uuid>,
) -> Result<Result<SftpConn, String>, String> {
    let running = match start(net, plan, Kind::Files, None, &ask, approval).await? {
        StartOutcome::Running(r) => r,
        // Files connect as usual, even at the limit.
        StartOutcome::Unavailable(why) | StartOutcome::AtLimit(why) => return Ok(Err(why)),
    };
    let end = |net: &Net| {
        let net = net.clone();
        async move {
            let _ = opnterm_sync::end_server_session(&net.client, &net.shared, running.id).await;
        }
    };
    let (ws, mut rx, handlers) = match open_ws(net, running.id, Purpose::Sftp, None).await {
        Ok(w) => w,
        Err(e) => {
            end(net).await;
            return Err(e);
        }
    };
    let note: CloseNote = Rc::new(RefCell::new(None));
    let (ours, theirs) = tokio::io::duplex(PIPE);
    let (mut rd, mut wr) = tokio::io::split(ours);
    let n = note.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let _handlers = handlers;
        while let Some(msg) = rx.next().await {
            match msg {
                Incoming::Binary(b) => {
                    if wr.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Incoming::Closed(code, reason) => {
                    n.borrow_mut().get_or_insert(close_text(code, &reason));
                    break;
                }
                Incoming::Text(_) => {}
            }
        }
        n.borrow_mut()
            .get_or_insert("the connection to the server was lost".into());
        let _ = wr.shutdown().await;
    });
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
    let remote = match opnterm_ssh::sftp::Remote::new(theirs).await {
        Ok(r) => r,
        Err(e) => {
            let _ = ws.close();
            end(net).await;
            return Err(format!("{}: {e}", plan.target.name));
        }
    };
    Ok(Ok(SftpConn::on_server(
        remote,
        net.clone(),
        running.id,
        note,
        plan.target.name.clone(),
    )))
}

/// This account's sessions on the server.
pub async fn running(net: &Net) -> Result<RunningList, String> {
    opnterm_sync::running_server_sessions(&net.client, &net.shared)
        .await
        .map_err(|e| e.user_message())
}

/// Ends sessions `ids` on the server as the page closes: the requests are
/// sent at once, with the access token as it is, and outlive the page.
pub fn end_on_unload(net: &Net, ids: &[Uuid]) {
    if ids.is_empty() || net.shared.is_signed_out() {
        return;
    }
    let access = net.shared.session().access_token;
    for id in ids {
        crate::fetch::send_on_unload(
            opnterm_sync::Method::Delete,
            &paths::server_session(*id),
            access.expose(),
        );
    }
}

/// Ends session `id` on the server.
pub async fn end(net: &Net, id: Uuid) -> Result<(), String> {
    opnterm_sync::end_server_session(&net.client, &net.shared, id)
        .await
        .map_err(|e| e.user_message())
}

// ----- Level 2: what the server keeps -----

/// What the server keeps for this account: credentials, tunnels and
/// scheduled snippets.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub stored: opnterm_proto::level2::StoredList,
    pub tunnels: opnterm_proto::level2::TunnelList,
    pub schedules: opnterm_proto::level2::ScheduleList,
}

pub async fn kept(net: &Net) -> Result<Kept, String> {
    use opnterm_sync::level2 as l2;
    let (c, s) = (&net.client, &net.shared);
    let msg = |e: opnterm_sync::SyncError| e.user_message();
    Ok(Kept {
        stored: l2::stored_credentials(c, s).await.map_err(msg)?,
        tunnels: l2::tunnels(c, s).await.map_err(msg)?,
        schedules: l2::schedules(c, s).await.map_err(msg)?,
    })
}

/// A host's tunnels on the server, for its Forwarding tab: whether the
/// server keeps its credential (a tunnel needs it), and the tunnels.
pub async fn host_tunnels(
    net: &Net,
    host: Uuid,
) -> Result<(bool, Vec<opnterm_proto::level2::Tunnel>), String> {
    use opnterm_sync::level2 as l2;
    let (c, s) = (&net.client, &net.shared);
    let msg = |e: opnterm_sync::SyncError| e.user_message();
    let kept = l2::stored_credentials(c, s)
        .await
        .map_err(msg)?
        .credentials
        .iter()
        .any(|k| k.host == host);
    let mut tunnels = l2::tunnels(c, s).await.map_err(msg)?.tunnels;
    tunnels.retain(|t| t.host == host);
    Ok((kept, tunnels))
}

/// Deletes the credential kept for `host`, with everything using it.
pub async fn forget(net: &Net, host: Uuid) -> Result<(), String> {
    opnterm_sync::level2::forget_credential(&net.client, &net.shared, host)
        .await
        .map_err(|e| e.user_message())
}

/// Sets `host`'s tunnels on the server; `approval`: an approved request
/// (#110), for a host a rule holds.
pub async fn set_tunnels(
    net: &Net,
    host: Uuid,
    forwards: Vec<opnterm_proto::level2::TunnelForward>,
    approval: Option<Uuid>,
) -> Result<(), String> {
    let req = opnterm_proto::level2::TunnelRequest { forwards, approval };
    opnterm_sync::level2::set_tunnels(&net.client, &net.shared, host, &req)
        .await
        .map(|_| ())
        .map_err(|e| e.user_message())
}

/// Adds a scheduled snippet, or changes `id`.
pub async fn save_schedule(
    net: &Net,
    id: Option<Uuid>,
    req: opnterm_proto::level2::ScheduleRequest,
) -> Result<(), String> {
    use opnterm_sync::level2 as l2;
    match id {
        Some(id) => l2::update_schedule(&net.client, &net.shared, id, &req).await,
        None => l2::add_schedule(&net.client, &net.shared, &req).await,
    }
    .map(|_| ())
    .map_err(|e| e.user_message())
}

pub async fn remove_schedule(net: &Net, id: Uuid) -> Result<(), String> {
    opnterm_sync::level2::remove_schedule(&net.client, &net.shared, id)
        .await
        .map_err(|e| e.user_message())
}

pub async fn run_schedule(net: &Net, id: Uuid) -> Result<(), String> {
    opnterm_sync::level2::run_schedule_now(&net.client, &net.shared, id)
        .await
        .map_err(|e| e.user_message())
}

pub async fn schedule_runs(net: &Net, id: Uuid) -> Result<opnterm_proto::level2::RunList, String> {
    opnterm_sync::level2::schedule_runs(&net.client, &net.shared, id)
        .await
        .map_err(|e| e.user_message())
}

// ----- Level 2: monitoring -----

/// Each monitored host's latest sample and what needs attention.
pub async fn metrics(net: &Net) -> Result<opnterm_metrics::api::ServerMetrics, String> {
    let v = opnterm_sync::level2::server_metrics(&net.client, &net.shared)
        .await
        .map_err(|e| e.user_message())?;
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// `host`'s samples since `since_ms`, oldest first.
pub async fn metrics_history(
    net: &Net,
    host: Uuid,
    since_ms: i64,
) -> Result<Vec<opnterm_metrics::HostSample>, String> {
    let v = opnterm_sync::level2::server_metrics_history(&net.client, &net.shared, host, since_ms)
        .await
        .map_err(|e| e.user_message())?;
    serde_json::from_value::<opnterm_metrics::api::MetricsHistory>(v)
        .map(|h| h.samples)
        .map_err(|e| e.to_string())
}

// ----- Network discovery -----

pub mod discovery {
    //! The server's network discovery, for the Discovery tab
    //! ([`crate::discovery`] has what the page makes of it).

    use opnterm_proto::discovery::{
        Device, DeviceEdit, LogEntry, Network, NetworkDevices, ScanEvents, ScanInfo, ScanRequest,
        ScanStarted, Schedule, ScheduleRequest, Status, Switch, SwitchRequest, Topology,
    };
    use opnterm_sync::discovery as d;
    use uuid::Uuid;

    use crate::session::Net;

    fn text(e: opnterm_sync::SyncError) -> String {
        e.user_message()
    }

    pub async fn status(net: &Net) -> Result<Status, String> {
        d::status(&net.client, &net.shared).await.map_err(text)
    }

    pub async fn start(net: &Net, req: &ScanRequest) -> Result<ScanStarted, String> {
        d::start_scan(&net.client, &net.shared, req)
            .await
            .map_err(text)
    }

    pub async fn scans(net: &Net) -> Result<Vec<ScanInfo>, String> {
        d::scans(&net.client, &net.shared)
            .await
            .map(|l| l.scans)
            .map_err(text)
    }

    pub async fn events(net: &Net, id: Uuid, after: u64) -> Result<ScanEvents, String> {
        d::scan_events(&net.client, &net.shared, id, after)
            .await
            .map_err(text)
    }

    pub async fn stop(net: &Net, id: Uuid) -> Result<(), String> {
        d::stop_scan(&net.client, &net.shared, id)
            .await
            .map_err(text)
    }

    /// Asks the finished scan's devices and router over SNMP; the scan runs
    /// again until done. The community is used once, never kept.
    pub async fn ask_snmp(net: &Net, id: Uuid, community: &str) -> Result<(), String> {
        d::ask_snmp(&net.client, &net.shared, id, community)
            .await
            .map_err(text)
    }

    pub async fn networks(net: &Net) -> Result<Vec<Network>, String> {
        d::networks(&net.client, &net.shared)
            .await
            .map(|l| l.networks)
            .map_err(text)
    }

    pub async fn network(net: &Net, id: i64) -> Result<NetworkDevices, String> {
        d::network(&net.client, &net.shared, id).await.map_err(text)
    }

    pub async fn rename_network(
        net: &Net,
        id: i64,
        name: Option<String>,
    ) -> Result<Network, String> {
        d::rename_network(&net.client, &net.shared, id, name)
            .await
            .map_err(text)
    }

    pub async fn forget_network(net: &Net, id: i64) -> Result<(), String> {
        d::forget_network(&net.client, &net.shared, id)
            .await
            .map_err(text)
    }

    pub async fn edit_device(
        net: &Net,
        network: i64,
        key: &str,
        edit: &DeviceEdit,
    ) -> Result<Device, String> {
        d::edit_device(&net.client, &net.shared, network, key, edit)
            .await
            .map_err(text)
    }

    pub async fn forget_device(net: &Net, network: i64, key: &str) -> Result<(), String> {
        d::forget_device(&net.client, &net.shared, network, key)
            .await
            .map_err(text)
    }

    pub async fn wake(net: &Net, network: i64, key: &str) -> Result<(), String> {
        d::wake_device(&net.client, &net.shared, network, key)
            .await
            .map_err(text)
    }

    pub async fn schedules(net: &Net) -> Result<Vec<Schedule>, String> {
        d::schedules(&net.client, &net.shared)
            .await
            .map(|l| l.schedules)
            .map_err(text)
    }

    pub async fn add_schedule(net: &Net, req: &ScheduleRequest) -> Result<Schedule, String> {
        d::add_schedule(&net.client, &net.shared, req)
            .await
            .map_err(text)
    }

    pub async fn update_schedule(
        net: &Net,
        id: Uuid,
        req: &ScheduleRequest,
    ) -> Result<Schedule, String> {
        d::update_schedule(&net.client, &net.shared, id, req)
            .await
            .map_err(text)
    }

    pub async fn remove_schedule(net: &Net, id: Uuid) -> Result<(), String> {
        d::remove_schedule(&net.client, &net.shared, id)
            .await
            .map_err(text)
    }

    /// Admins: allows (or not) an account to use discovery.
    pub async fn set_allowed(net: &Net, user: Uuid, allowed: bool) -> Result<(), String> {
        d::admin_set_allowed(&net.client, &net.shared, user, allowed)
            .await
            .map_err(text)
    }

    /// Admins: the newest scans, newest first.
    pub async fn log(net: &Net) -> Result<Vec<LogEntry>, String> {
        d::admin_log(&net.client, &net.shared)
            .await
            .map(|l| l.entries)
            .map_err(text)
    }

    pub async fn switches(net: &Net) -> Result<Vec<Switch>, String> {
        d::switches(&net.client, &net.shared)
            .await
            .map(|l| l.switches)
            .map_err(text)
    }

    /// Admins: a new switch, or a change to switch `id`.
    pub async fn save_switch(
        net: &Net,
        id: Option<Uuid>,
        req: &SwitchRequest,
    ) -> Result<Switch, String> {
        match id {
            Some(id) => d::update_switch(&net.client, &net.shared, id, req).await,
            None => d::add_switch(&net.client, &net.shared, req).await,
        }
        .map_err(text)
    }

    pub async fn remove_switch(net: &Net, id: Uuid) -> Result<(), String> {
        d::remove_switch(&net.client, &net.shared, id)
            .await
            .map_err(text)
    }

    pub async fn poll_switch(net: &Net, id: Uuid) -> Result<Switch, String> {
        d::poll_switch(&net.client, &net.shared, id)
            .await
            .map_err(text)
    }

    pub async fn topology(net: &Net) -> Result<Topology, String> {
        d::topology(&net.client, &net.shared).await.map_err(text)
    }
}
