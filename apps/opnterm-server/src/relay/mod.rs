// SPDX-License-Identifier: AGPL-3.0-or-later
//! The connection relay for the web client (protocol: `opnterm_proto::relay`).
//!
//! A browser can't open TCP connections, so it asks the server to: first a
//! ticket (an API call with the access token, which checks the target
//! against [`policy`] and resolves its name), then a WebSocket that the
//! server pipes to a TCP connection to the address it checked. The server
//! never decodes the bytes; for SSH they are encrypted end to end.
//!
//! Each connection is recorded in `relay_log` (who, from where, to where,
//! when, how many bytes: never the contents), which admins can read and
//! which backups include.

pub mod policy;

use crate::api::{AuthUser, ClientIp, State};
use crate::config::RelayConfig;
use crate::crypto::{hash_token, new_token};
use crate::{db, error::AppError, now};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State as S};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use opnterm_proto::relay::{
    CLOSE_BUSY, CLOSE_CONNECT_FAILED, CLOSE_HOST_CLOSED, CLOSE_IDLE, CLOSE_REFUSED,
    CLOSE_SIGNED_OUT, TICKET_TTL_SECS,
};
use opnterm_proto::{
    ErrorCode, RelayConnected, RelayLogEntry, RelayProtocol, RelayTicketRequest,
    RelayTicketResponse,
};
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

/// Tickets waiting to be used, per account.
const MAX_TICKETS_PER_USER: usize = 20;
/// How long a name lookup may take.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long connecting to one address may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How often an open connection checks that its session still exists.
const SESSION_CHECK: Duration = Duration::from_secs(60);
/// WebSocket pings keep proxies from closing a quiet connection.
const PING_EVERY: Duration = Duration::from_secs(30);
/// Largest host name or address accepted.
const MAX_HOST_LEN: usize = 253;
/// Entries kept in `relay_log`.
const LOG_KEEP_ROWS: i64 = 10_000;
const LOG_KEEP_SECS: i64 = 90 * 24 * 60 * 60;
/// Entries the admin endpoint returns.
const LOG_PAGE: i64 = 200;
/// Read buffer per direction.
const BUF: usize = 32 * 1024;

struct Ticket {
    uid: String,
    sid: String,
    email: String,
    client_ip: IpAddr,
    host: String,
    port: u16,
    protocol: RelayProtocol,
    /// Checked against the policy when the ticket was issued; the relay
    /// connects only to these (no second lookup that could answer
    /// differently).
    addrs: Vec<SocketAddr>,
    expires: Instant,
}

/// Open connections, per account and in all.
#[derive(Default)]
struct Counts {
    per_user: HashMap<String, usize>,
    total: usize,
}

/// A shared bytes-per-second allowance (both directions of all of one
/// account's connections).
struct Bucket {
    rate: f64,
    state: Mutex<(f64, Instant)>,
}

impl Bucket {
    fn new(rate: f64) -> Bucket {
        Bucket {
            rate,
            state: Mutex::new((rate, Instant::now())),
        }
    }

    /// Takes `n` bytes; returns how long to wait before sending them.
    fn take(&self, n: usize) -> Duration {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        let refill = now.duration_since(s.1).as_secs_f64() * self.rate;
        // A one-second burst at most.
        s.0 = (s.0 + refill).min(self.rate) - n as f64;
        s.1 = now;
        if s.0 >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-s.0 / self.rate)
        }
    }
}

pub struct Relay {
    pub(crate) config: RelayConfig,
    policy: policy::Policy,
    tickets: Mutex<HashMap<[u8; 32], Ticket>>,
    counts: Mutex<Counts>,
    buckets: Mutex<HashMap<String, Arc<Bucket>>>,
    shutdown: watch::Receiver<bool>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// One open connection's place in the counts; given back when dropped.
struct Slot {
    relay: Arc<Relay>,
    uid: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut c = lock(&self.relay.counts);
        c.total = c.total.saturating_sub(1);
        if let Some(n) = c.per_user.get_mut(&self.uid) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                c.per_user.remove(&self.uid);
            }
        }
    }
}

impl Relay {
    pub fn new(config: RelayConfig, shutdown: watch::Receiver<bool>) -> Relay {
        let own = policy::own_networks(!config.host_network);
        Relay {
            policy: policy::Policy::new(&config, own),
            config,
            tickets: Mutex::new(HashMap::new()),
            counts: Mutex::new(Counts::default()),
            buckets: Mutex::new(HashMap::new()),
            shutdown,
        }
    }

    /// Why the relay would not connect to `ip`, if it would not
    /// (discovery scans only what the relay may reach).
    pub(crate) fn refuses(&self, ip: std::net::IpAddr) -> Option<String> {
        self.policy.refuses(ip)
    }

    /// Turns true when the server starts stopping.
    pub(crate) fn stopping(&self) -> watch::Receiver<bool> {
        self.shutdown.clone()
    }

    fn busy_for(&self, uid: &str) -> Option<&'static str> {
        let c = lock(&self.counts);
        if c.total >= self.config.max_total {
            Some("the server has as many relayed connections open as it allows")
        } else if c.per_user.get(uid).copied().unwrap_or(0) >= self.config.max_per_user {
            Some("you have as many connections open as this server allows")
        } else {
            None
        }
    }

    fn acquire(self: &Arc<Self>, uid: &str) -> Result<Slot, &'static str> {
        let mut c = lock(&self.counts);
        let mine = c.per_user.get(uid).copied().unwrap_or(0);
        if c.total >= self.config.max_total {
            return Err("the server has as many relayed connections open as it allows");
        }
        if mine >= self.config.max_per_user {
            return Err("you have as many connections open as this server allows");
        }
        c.total += 1;
        c.per_user.insert(uid.to_string(), mine + 1);
        Ok(Slot {
            relay: self.clone(),
            uid: uid.to_string(),
        })
    }

    fn bucket(&self, uid: &str) -> Option<Arc<Bucket>> {
        if self.config.rate_kib == 0 {
            return None;
        }
        let mut b = lock(&self.buckets);
        // Forget accounts with no open connection.
        let open = lock(&self.counts);
        b.retain(|k, _| open.per_user.contains_key(k));
        drop(open);
        Some(
            b.entry(uid.to_string())
                .or_insert_with(|| Arc::new(Bucket::new(self.config.rate_kib as f64 * 1024.0)))
                .clone(),
        )
    }

    fn take_ticket(&self, token: &str) -> Option<Ticket> {
        let mut t = lock(&self.tickets);
        let now = Instant::now();
        t.retain(|_, v| v.expires > now);
        t.remove(&hash_token(token))
    }
}

/// `host` as given, if it is a plausible host name or IP address.
pub(crate) fn clean_host(host: &str) -> Option<&str> {
    let h = host.trim();
    let h = h
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(h);
    let ok = !h.is_empty()
        && h.len() <= MAX_HOST_LEN
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._:%".contains(&b));
    ok.then_some(h)
}

/// The addresses `host:port` resolves to that the policy allows, or why
/// there are none.
pub(crate) async fn resolve(
    relay: &Relay,
    host: &str,
    port: u16,
) -> Result<Vec<SocketAddr>, AppError> {
    let refused = |m: String| AppError::Told(ErrorCode::RelayRefused, m);
    let found: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => {
            match tokio::time::timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host((host, port))).await
            {
                Ok(Ok(a)) => a.collect(),
                Ok(Err(_)) | Err(_) => {
                    return Err(refused(format!(
                        "the server could not find the address of {host}"
                    )));
                }
            }
        }
    };
    let mut first_refusal = None;
    let mut ok = Vec::new();
    for a in found {
        match relay.policy.refuses(a.ip()) {
            None => {
                if !ok.contains(&a) {
                    ok.push(a);
                }
            }
            Some(why) => {
                first_refusal.get_or_insert(why);
            }
        }
    }
    if ok.is_empty() {
        return Err(refused(first_refusal.unwrap_or_else(|| {
            format!("the server could not find the address of {host}")
        })));
    }
    Ok(ok)
}

/// `POST /v1/relay/ticket`.
pub async fn ticket(
    S(state): S<State>,
    user: AuthUser,
    ClientIp(client_ip): ClientIp,
    crate::api::ApiJson(req): crate::api::ApiJson<RelayTicketRequest>,
) -> Result<axum::Json<RelayTicketResponse>, AppError> {
    let relay = state.relay.clone();
    if state.web_dir.is_none() || !state.db.call(|c| db::get_setting(c, "web_client")).await? {
        return Err(AppError::Api(
            ErrorCode::RelayRefused,
            "browser terminals are turned off on this server",
        ));
    }
    let host = clean_host(&req.host)
        .ok_or(AppError::bad_request("that is not a host name or address"))?
        .to_string();
    let refusal = if !relay.config.port_allowed(req.port) {
        Some(format!(
            "the server's admin does not allow connections to port {}",
            req.port
        ))
    } else {
        match req.protocol {
            RelayProtocol::Ssh => None,
            RelayProtocol::Telnet if relay.config.telnet => None,
            RelayProtocol::Telnet => {
                Some("the server's admin does not allow Telnet from the browser".into())
            }
            RelayProtocol::Unknown => Some("this server does not relay that protocol".into()),
        }
    };
    let addrs = match refusal {
        Some(m) => Err(AppError::Told(ErrorCode::RelayRefused, m)),
        None => resolve(&relay, &host, req.port).await,
    };
    let addrs = match addrs {
        Ok(a) => a,
        Err(e) => {
            // Refusals are recorded too: an admin should see someone probing.
            let outcome = match &e {
                AppError::Told(_, m) => format!("refused: {m}"),
                _ => "refused".into(),
            };
            log_refused(
                &state,
                &user,
                client_ip,
                &host,
                req.port,
                req.protocol,
                outcome,
            )
            .await;
            return Err(e);
        }
    };
    if let Some(why) = relay.busy_for(&user.uid) {
        return Err(AppError::Api(ErrorCode::RelayBusy, why));
    }
    let token = new_token();
    {
        let mut t = lock(&relay.tickets);
        let now = Instant::now();
        t.retain(|_, v| v.expires > now);
        if t.values().filter(|v| v.uid == user.uid).count() >= MAX_TICKETS_PER_USER {
            return Err(AppError::Api(
                ErrorCode::RelayBusy,
                "too many connections are starting at once",
            ));
        }
        t.insert(
            hash_token(&token),
            Ticket {
                uid: user.uid,
                sid: user.sid,
                email: user.email,
                client_ip,
                host,
                port: req.port,
                protocol: req.protocol,
                addrs,
                expires: now + Duration::from_secs(TICKET_TTL_SECS),
            },
        );
    }
    Ok(axum::Json(RelayTicketResponse {
        ticket: token,
        expires_in: TICKET_TTL_SECS,
    }))
}

#[derive(serde::Deserialize)]
pub struct TicketQuery {
    ticket: String,
}

/// The origin (`scheme://host[:port]`) of the public URL.
pub(crate) fn origin_of(url: &str) -> &str {
    let after = url.find("://").map_or(0, |i| i + 3);
    match url[after..].find('/') {
        Some(i) => &url[..after + i],
        None => url,
    }
}

/// `GET /v1/relay?ticket=` (WebSocket).
pub async fn connect(
    S(state): S<State>,
    headers: HeaderMap,
    Query(q): Query<TicketQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    // A browser always says which page opened the WebSocket; only this
    // server's own pages may (other sites can't get a ticket anyway).
    if let Some(origin) = headers.get(header::ORIGIN) {
        let ok = origin
            .to_str()
            .is_ok_and(|o| o.eq_ignore_ascii_case(origin_of(&state.public_url)));
        if !ok {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let ticket = state.relay.take_ticket(&q.ticket);
    ws.max_message_size(256 * 1024)
        .on_upgrade(move |socket| run(state, socket, ticket))
}

async fn close(mut socket: WebSocket, code: u16, reason: &str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn run(state: State, socket: WebSocket, ticket: Option<Ticket>) {
    let Some(t) = ticket else {
        return close(
            socket,
            CLOSE_REFUSED,
            "the connection ticket is not valid or has expired",
        )
        .await;
    };
    let relay = state.relay.clone();
    let slot = match relay.acquire(&t.uid) {
        Ok(s) => s,
        Err(why) => return close(socket, CLOSE_BUSY, why).await,
    };
    let log_id = match log_start(&state, &t).await {
        Ok(id) => id,
        Err(e) => {
            tracing::error!("relay log: {e}");
            return close(
                socket,
                CLOSE_CONNECT_FAILED,
                "the server had an internal error",
            )
            .await;
        }
    };
    let mut last_err = String::from("no address to connect to");
    let mut tcp = None;
    for a in &t.addrs {
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(a)).await {
            Ok(Ok(s)) => {
                tcp = Some((s, *a));
                break;
            }
            Ok(Err(e)) => last_err = connect_error(&e),
            Err(_) => last_err = "the host did not answer in time".into(),
        }
    }
    let Some((tcp, addr)) = tcp else {
        let reason = format!("could not connect to {}: {last_err}", t.host);
        log_end(&state, log_id, None, 0, 0, &reason).await;
        return close(socket, CLOSE_CONNECT_FAILED, &reason).await;
    };
    let _ = tcp.set_nodelay(true);
    let (outcome, up, down) = pipe(&state, &t, socket, tcp, addr).await;
    drop(slot);
    log_end(&state, log_id, Some(addr), up, down, &outcome).await;
}

pub(crate) fn connect_error(e: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::ConnectionRefused => "the connection was refused".into(),
        K::TimedOut => "the host did not answer in time".into(),
        K::HostUnreachable | K::NetworkUnreachable => "the host can't be reached".into(),
        _ => "the connection failed".into(),
    }
}

/// Moves bytes until either side ends; returns how it ended and the bytes
/// moved each way.
async fn pipe(
    state: &State,
    t: &Ticket,
    mut socket: WebSocket,
    tcp: TcpStream,
    addr: SocketAddr,
) -> (String, u64, u64) {
    let relay = state.relay.clone();
    let hello = serde_json::to_string(&RelayConnected {
        address: addr.to_string(),
    })
    .unwrap_or_default();
    if socket.send(Message::Text(hello.into())).await.is_err() {
        return ("the browser went away".into(), 0, 0);
    }
    let (mut rd, mut wr) = tcp.into_split();
    let bucket = relay.bucket(&t.uid);
    let mut shutdown = relay.shutdown.clone();
    let idle = Duration::from_secs(relay.config.idle_secs);
    let mut last = Instant::now();
    let (mut up, mut down) = (0u64, 0u64);
    let mut buf = vec![0u8; BUF];
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut check = tokio::time::interval(SESSION_CHECK);
    check.tick().await;
    let throttle = |n: usize| {
        let wait = bucket.as_ref().map_or(Duration::ZERO, |b| b.take(n));
        async move {
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
    };
    let (code, outcome): (u16, String) = loop {
        tokio::select! {
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(b))) => {
                    throttle(b.len()).await;
                    if wr.write_all(&b).await.is_err() {
                        break (CLOSE_HOST_CLOSED, "the host closed the connection".into());
                    }
                    up += b.len() as u64;
                    last = Instant::now();
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                    let _ = wr.shutdown().await;
                    return ("closed by the browser".into(), up, down);
                }
                // Text is not part of the protocol; pings are answered by axum.
                Some(Ok(_)) => {}
            },
            n = rd.read(&mut buf) => match n {
                Ok(0) | Err(_) => break (CLOSE_HOST_CLOSED, "the host closed the connection".into()),
                Ok(n) => {
                    throttle(n).await;
                    if socket.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                        return ("the browser went away".into(), up, down);
                    }
                    down += n as u64;
                    last = Instant::now();
                }
            },
            _ = ping.tick() => {
                if last.elapsed() >= idle {
                    break (CLOSE_IDLE, "nothing was sent for too long".into());
                }
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return ("the browser went away".into(), up, down);
                }
            }
            _ = check.tick() => {
                if !session_alive(state, &t.uid, &t.sid).await {
                    break (CLOSE_SIGNED_OUT, "the session ended (signed out, account disabled or web client turned off)".into());
                }
            }
            _ = shutdown.changed() => {
                break (1001, "the server is shutting down".into());
            }
        }
    };
    close(socket, code, &outcome).await;
    (outcome, up, down)
}

/// The session still exists, its account is enabled and the web client on.
async fn session_alive(state: &State, uid: &str, sid: &str) -> bool {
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
            Ok(disabled == Some(false) && db::get_setting(c, "web_client")?)
        })
        .await
        .unwrap_or(true)
}

fn trim_log(c: &rusqlite::Connection, now: i64) -> rusqlite::Result<()> {
    c.execute(
        "DELETE FROM relay_log WHERE started < ?1",
        [now - LOG_KEEP_SECS],
    )?;
    c.execute(
        "DELETE FROM relay_log WHERE id <= (SELECT id FROM relay_log ORDER BY id DESC
         LIMIT 1 OFFSET ?1)",
        [LOG_KEEP_ROWS],
    )?;
    Ok(())
}

async fn log_start(state: &State, t: &Ticket) -> Result<i64, AppError> {
    let row = (
        t.uid.clone(),
        t.email.clone(),
        t.client_ip.to_string(),
        t.host.clone(),
        t.port,
        t.protocol.as_str(),
    );
    state
        .db
        .call(move |c| {
            let now = now();
            trim_log(c, now)?;
            c.execute(
                "INSERT INTO relay_log (user_id, email, client_ip, host, port, protocol, started)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![row.0, row.1, row.2, row.3, row.4, row.5, now],
            )?;
            Ok(c.last_insert_rowid())
        })
        .await
}

async fn log_end(
    state: &State,
    id: i64,
    addr: Option<SocketAddr>,
    up: u64,
    down: u64,
    outcome: &str,
) {
    let outcome = outcome.to_string();
    let addr = addr.map(|a| a.ip().to_string()).unwrap_or_default();
    let r = state
        .db
        .call(move |c| {
            c.execute(
                "UPDATE relay_log SET ended = ?2, address = ?3, bytes_up = ?4, bytes_down = ?5,
                 outcome = ?6 WHERE id = ?1",
                params![id, now(), addr, up as i64, down as i64, outcome],
            )?;
            Ok(())
        })
        .await;
    if let Err(e) = r {
        tracing::error!("relay log: {e}");
    }
}

async fn log_refused(
    state: &State,
    user: &AuthUser,
    client_ip: IpAddr,
    host: &str,
    port: u16,
    protocol: RelayProtocol,
    outcome: String,
) {
    let row = (
        user.uid.clone(),
        user.email.clone(),
        client_ip.to_string(),
        host.to_string(),
    );
    let r =
        state
            .db
            .call(move |c| {
                let now = now();
                trim_log(c, now)?;
                c.execute(
                "INSERT INTO relay_log (user_id, email, client_ip, host, port, protocol, started,
                 ended, outcome) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)",
                params![row.0, row.1, row.2, row.3, port, protocol.as_str(), now, outcome],
            )?;
                Ok(())
            })
            .await;
    if let Err(e) = r {
        tracing::error!("relay log: {e}");
    }
}

/// At startup: connections still marked open ended when the server stopped.
pub fn close_leftovers(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE relay_log SET ended = started, outcome = 'the server stopped'
         WHERE ended IS NULL",
        [],
    )?;
    Ok(())
}

/// The newest entries of `relay_log`.
pub fn read_log(c: &rusqlite::Connection) -> Result<Vec<RelayLogEntry>, AppError> {
    let mut st = c.prepare(
        "SELECT email, client_ip, host, address, port, protocol, started, ended, bytes_up,
         bytes_down, outcome FROM relay_log ORDER BY id DESC LIMIT ?1",
    )?;
    let rows = st.query_map([LOG_PAGE], |r| {
        let protocol: String = r.get(5)?;
        Ok(RelayLogEntry {
            email: r.get(0)?,
            client_ip: r.get(1)?,
            host: r.get(2)?,
            address: r.get(3)?,
            port: r.get(4)?,
            protocol: match protocol.as_str() {
                "ssh" => RelayProtocol::Ssh,
                "telnet" => RelayProtocol::Telnet,
                _ => RelayProtocol::Unknown,
            },
            started_at: r.get(6)?,
            ended_at: r.get(7)?,
            bytes_up: r.get::<_, i64>(8)?.max(0) as u64,
            bytes_down: r.get::<_, i64>(9)?.max(0) as u64,
            outcome: r.get(10)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(clean_host(" router.lan "), Some("router.lan"));
        assert_eq!(clean_host("[fe80::1%eth0]"), Some("fe80::1%eth0"));
        assert_eq!(clean_host("10.0.0.1"), Some("10.0.0.1"));
        for bad in ["", "a b", "a/b", "x\ny", "h\u{e9}te", &"a".repeat(254)] {
            assert_eq!(clean_host(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn origins() {
        assert_eq!(origin_of("https://ex.net"), "https://ex.net");
        assert_eq!(
            origin_of("https://ex.net:8443/opnterm"),
            "https://ex.net:8443"
        );
        assert_eq!(origin_of("http://localhost"), "http://localhost");
    }

    #[test]
    fn bucket_waits_when_empty() {
        let b = Bucket::new(1000.0);
        assert_eq!(b.take(500), Duration::ZERO);
        assert_eq!(b.take(500), Duration::ZERO);
        let w = b.take(500);
        assert!(
            w > Duration::from_millis(400) && w <= Duration::from_millis(500),
            "{w:?}"
        );
    }
}
