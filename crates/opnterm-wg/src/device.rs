// SPDX-License-Identifier: GPL-3.0-or-later
//! One running WireGuard network: a UDP socket of its own, `gotatun`'s
//! state machine for the protocol, and the TCP/IP stack behind it.
//!
//! A task per network owns the socket and the WireGuard state. It moves
//! packets both ways and drives the protocol's timers every 250 ms
//! (handshakes, keepalives, new keys). The TCP/IP stack is shared with
//! the streams behind a lock that is only held for a moment, never across
//! an `.await`.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use bytes::BytesMut;
use gotatun::noise::errors::WireGuardError;
use gotatun::noise::index_table::IndexTable;
use gotatun::noise::rate_limiter::RateLimiter;
use gotatun::noise::{Tunn, TunnResult};
use gotatun::packet::{Packet, WgKind};
use gotatun::tun::MtuWatcher;
use opnterm_core::network::{IpNet, Network, NetworkKey};
use smoltcp::socket::tcp;
use tokio::net::UdpSocket;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use zeroize::Zeroizing;

use crate::keys;
use crate::stack::{Stack, source};
use crate::stream::WgStream;
use crate::udp::WgUdp;
use crate::x25519::{PublicKey, StaticSecret};

/// How long [`Tunnel::connect`] waits for the first handshake.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a TCP connection inside the tunnel may take to open.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The protocol's timer tick, as `gotatun` expects.
const TIMER_TICK: Duration = Duration::from_millis(250);
/// Handshakes answered per second before cookies are asked for.
const HANDSHAKE_RATE_LIMIT: u64 = 100;
/// The UDP buffers asked for (the system may give less). A full TCP
/// window arrives in one burst; the default buffer drops part of it.
const UDP_BUFFER: usize = 4 * 1024 * 1024;
/// Packets handled per wakeup before the stack runs again.
const RECV_BATCH: usize = 256;

/// Everything a tunnel needs. Made from a network and this device's key
/// with [`TunnelConfig::new`].
#[derive(Clone, PartialEq, Eq)]
pub struct TunnelConfig {
    pub private_key: Zeroizing<[u8; 32]>,
    pub peer_public_key: [u8; 32],
    pub preshared_key: Option<Zeroizing<[u8; 32]>>,
    /// `host:port` of the endpoint. `None` waits to be contacted (the
    /// other side of the tests).
    pub endpoint: Option<String>,
    /// The local UDP address. `None`: any address, a port the system picks.
    pub bind: Option<SocketAddr>,
    pub addresses: Vec<IpNet>,
    pub allowed_ips: Vec<IpNet>,
    /// Name servers inside the network; empty uses the computer's own
    /// resolver (see [`crate::dns`]).
    pub dns: Vec<IpAddr>,
    pub persistent_keepalive: Option<u16>,
    pub mtu: u16,
    pub handshake_timeout: Duration,
}

impl TunnelConfig {
    pub fn new(network: &Network, key: &NetworkKey) -> Result<TunnelConfig, WgError> {
        let bad = |what: &str, e: keys::BadKey| WgError::Config(format!("{what}: {e}"));
        Ok(TunnelConfig {
            private_key: keys::decode(key.private_key.expose())
                .map_err(|e| bad("this device's key", e))?,
            peer_public_key: *keys::decode(&network.peer.public_key)
                .map_err(|e| bad("the endpoint's public key", e))?,
            preshared_key: key
                .preshared_key
                .as_ref()
                .map(|k| keys::decode(k.expose()))
                .transpose()
                .map_err(|e| bad("the preshared key", e))?,
            endpoint: Some(network.peer.endpoint.clone()),
            bind: None,
            addresses: key.addresses(network).to_vec(),
            allowed_ips: network.peer.allowed_ips.clone(),
            dns: network.dns.clone(),
            persistent_keepalive: network.peer.persistent_keepalive,
            mtu: network.mtu,
            handshake_timeout: HANDSHAKE_TIMEOUT,
        })
    }
}

/// Why a network or a connection through it failed. The messages are
/// shown to the user as they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WgError {
    /// The endpoint never answered. WireGuard is silent on purpose, so a
    /// wrong key looks the same as an endpoint that is not there.
    NoHandshake { endpoint: String, secs: u64 },
    /// The endpoint's name could not be looked up.
    Endpoint { endpoint: String, why: String },
    /// The network's settings are not usable.
    Config(String),
    /// The UDP socket could not be opened.
    Socket(String),
    /// The host refused or reset the connection.
    Refused(SocketAddr),
    /// The connection did not open in time.
    TimedOut(SocketAddr),
    /// The network stopped.
    Stopped(String),
    /// The address is not one the network reaches (its AllowedIPs).
    OutsideAllowed(IpAddr),
    /// A host name could not be looked up.
    Dns { name: String, why: String },
}

impl std::fmt::Display for WgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoHandshake { endpoint, secs } => write!(
                f,
                "No handshake with {endpoint} after {secs} s: check the endpoint and that this \
                 device's public key is on the router"
            ),
            Self::Endpoint { endpoint, why } => {
                write!(f, "Cannot find the endpoint {endpoint}: {why}")
            }
            Self::Config(why) => write!(f, "The network's settings are not usable: {why}"),
            Self::Socket(why) => write!(f, "Cannot open a UDP socket for the network: {why}"),
            Self::Refused(to) => write!(f, "{to} refused the connection"),
            Self::TimedOut(to) => write!(f, "{to} did not answer in time"),
            Self::Stopped(why) => write!(f, "The network stopped: {why}"),
            Self::OutsideAllowed(ip) => write!(
                f,
                "{ip} is not in the network's allowed addresses (AllowedIPs), so it is not \
                 reached through the network"
            ),
            Self::Dns { name, why } => write!(f, "Cannot look up {name}: {why}"),
        }
    }
}

impl std::error::Error for WgError {}

/// Where the network is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waiting for the endpoint to answer.
    Handshaking,
    /// Keys agreed with the endpoint.
    Up,
    Stopped(String),
}

/// A network's traffic, for the status bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TunnelStats {
    /// When keys were last agreed with the endpoint.
    pub last_handshake: Option<SystemTime>,
    /// Bytes inside the tunnel, received and sent.
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// What the task last read from the WireGuard state, and when.
#[derive(Clone, Copy)]
struct Snapshot {
    at: Instant,
    since_handshake: Option<Duration>,
    bytes_in: u64,
    bytes_out: u64,
}

/// What the network's task and its streams share.
pub(crate) struct Shared {
    stack: Mutex<Stack>,
    /// Pokes the task after a stream read, wrote or closed.
    pub wake: Notify,
    /// Streams and UDP sockets open now.
    open: AtomicUsize,
    /// When the last of them closed, or the network started.
    last_used: Mutex<Instant>,
    stats: Mutex<Snapshot>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding a lock leaves nothing half-written that
    // matters more than carrying on.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, Stack> {
        lock(&self.stack)
    }

    /// A stream or UDP socket was opened.
    pub fn opened(&self) {
        self.open.fetch_add(1, Ordering::SeqCst);
    }

    /// A stream or UDP socket was dropped.
    pub fn closed(&self) {
        *lock(&self.last_used) = Instant::now();
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}

enum Command {
    /// Use a new UDP socket (the computer changed networks).
    Rebind(oneshot::Sender<io::Result<SocketAddr>>),
    /// Start a handshake if none is under way.
    Handshake,
}

/// A running network. Dropping it stops the network; streams still open
/// then fail.
pub struct Tunnel {
    shared: Arc<Shared>,
    commands: mpsc::UnboundedSender<Command>,
    status: watch::Receiver<Status>,
    local_addr: SocketAddr,
    endpoint: String,
    handshake_timeout: Duration,
    allowed: Arc<[IpNet]>,
    pub(crate) dns: Vec<IpAddr>,
}

impl std::fmt::Debug for Tunnel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnel")
            .field("endpoint", &self.endpoint)
            .field("local_addr", &self.local_addr)
            .finish()
    }
}

/// A UDP socket with large buffers, on the current tokio runtime.
fn open_udp(addr: SocketAddr) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    // Best effort: a smaller buffer only means more resends.
    let _ = socket.set_recv_buffer_size(UDP_BUFFER);
    let _ = socket.set_send_buffer_size(UDP_BUFFER);
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    UdpSocket::from_std(socket.into())
}

fn bind_addr(peer: Option<SocketAddr>) -> SocketAddr {
    match peer {
        Some(SocketAddr::V6(_)) => "[::]:0".parse().expect("an address"),
        _ => "0.0.0.0:0".parse().expect("an address"),
    }
}

impl Tunnel {
    /// Starts the network on the current tokio runtime and sends the first
    /// handshake. It does not wait for the answer: [`Tunnel::connect`] does.
    pub async fn start(config: TunnelConfig) -> Result<Tunnel, WgError> {
        let endpoint = config.endpoint.clone().unwrap_or_default();
        let peer = match &config.endpoint {
            None => None,
            Some(e) => Some(
                tokio::net::lookup_host(e.as_str())
                    .await
                    .map_err(|err| WgError::Endpoint {
                        endpoint: e.clone(),
                        why: err.to_string(),
                    })?
                    .next()
                    .ok_or_else(|| WgError::Endpoint {
                        endpoint: e.clone(),
                        why: "no address".into(),
                    })?,
            ),
        };
        let udp = open_udp(config.bind.unwrap_or_else(|| bind_addr(peer)))
            .map_err(|e| WgError::Socket(e.to_string()))?;
        let local_addr = udp
            .local_addr()
            .map_err(|e| WgError::Socket(e.to_string()))?;

        let secret = StaticSecret::from(*config.private_key);
        let ours = PublicKey::from(&secret);
        let tunn = Tunn::new(
            secret,
            PublicKey::from(config.peer_public_key),
            config.preshared_key.as_deref().copied(),
            config.persistent_keepalive,
            IndexTable::from_os_rng(),
            Arc::new(RateLimiter::new(&ours, HANDSHAKE_RATE_LIMIT)),
        );
        let shared = Arc::new(Shared {
            stack: Mutex::new(Stack::new(&config.addresses, config.mtu)),
            wake: Notify::new(),
            open: AtomicUsize::new(0),
            last_used: Mutex::new(Instant::now()),
            stats: Mutex::new(Snapshot {
                at: Instant::now(),
                since_handshake: None,
                bytes_in: 0,
                bytes_out: 0,
            }),
        });
        let (commands, command_rx) = mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(Status::Handshaking);
        let allowed: Arc<[IpNet]> = config.allowed_ips.into();
        let task = Task {
            shared: shared.clone(),
            tunn,
            udp,
            peer,
            allowed_ips: allowed.clone(),
            mtu: MtuWatcher::new(config.mtu),
            status: status_tx,
        };
        tokio::spawn(task.run(command_rx));
        if peer.is_some() {
            let _ = commands.send(Command::Handshake);
        }
        Ok(Tunnel {
            shared,
            commands,
            status,
            local_addr,
            endpoint,
            handshake_timeout: config.handshake_timeout,
            allowed,
            dns: config.dns,
        })
    }

    /// Whether `ip` is reached through this network (its AllowedIPs).
    pub fn allows(&self, ip: IpAddr) -> bool {
        self.allowed.iter().any(|n| n.contains(&ip))
    }

    /// A UDP socket inside the network, on `port` or a free one.
    pub fn bind_udp(&self, port: Option<u16>) -> Result<WgUdp, WgError> {
        let mut st = self.shared.lock();
        if let Some(why) = &st.stopped {
            return Err(WgError::Stopped(why.clone()));
        }
        let handle = st.bind_udp(port).map_err(WgError::Config)?;
        Ok(WgUdp::new(
            self.shared.clone(),
            handle,
            self.allowed.clone(),
        ))
    }

    /// How long nothing has used the network: no stream or UDP socket
    /// open. `None` while one is.
    pub fn idle_for(&self) -> Option<Duration> {
        let since = *lock(&self.shared.last_used);
        (self.shared.open.load(Ordering::SeqCst) == 0).then(|| since.elapsed())
    }

    /// Traffic and the last handshake, as of the last timer tick (250 ms).
    pub fn stats(&self) -> TunnelStats {
        let s = *lock(&self.shared.stats);
        TunnelStats {
            last_handshake: s
                .since_handshake
                .and_then(|d| SystemTime::now().checked_sub(s.at.elapsed() + d)),
            bytes_in: s.bytes_in,
            bytes_out: s.bytes_out,
        }
    }

    /// Starts a new handshake on a new UDP socket, without waiting: after
    /// a wake or a change of the computer's network.
    pub fn nudge(&self) {
        let (tx, _) = oneshot::channel();
        let _ = self.commands.send(Command::Rebind(tx));
    }

    /// The network's status, updated as it changes.
    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    /// The local UDP address (the test peer's endpoint).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Waits for keys to be agreed with the endpoint, starting a handshake
    /// if none is under way.
    pub async fn wait_up(&self) -> Result<(), WgError> {
        let _ = self.commands.send(Command::Handshake);
        let mut status = self.status.clone();
        let waited = tokio::time::timeout(
            self.handshake_timeout,
            status.wait_for(|s| *s != Status::Handshaking),
        )
        .await;
        match waited {
            Err(_) => Err(WgError::NoHandshake {
                endpoint: self.endpoint.clone(),
                secs: self.handshake_timeout.as_secs().max(1),
            }),
            Ok(Err(_)) => Err(WgError::Stopped("the network's task ended".into())),
            Ok(Ok(s)) => match &*s {
                Status::Stopped(why) => Err(WgError::Stopped(why.clone())),
                _ => Ok(()),
            },
        }
    }

    /// Opens a TCP connection to `to` inside the network.
    /// An address outside the network's allowed addresses is refused
    /// before anything is sent.
    pub async fn connect(&self, to: SocketAddr) -> Result<WgStream, WgError> {
        if !self.allows(to.ip()) {
            return Err(WgError::OutsideAllowed(to.ip()));
        }
        self.wait_up().await?;
        let handle = self.shared.lock().connect(to).map_err(WgError::Config)?;
        self.shared.wake.notify_one();
        let opened = tokio::time::timeout(CONNECT_TIMEOUT, self.opened(handle)).await;
        match opened {
            Ok(Ok(())) => Ok(WgStream::new(self.shared.clone(), handle, to)),
            Ok(Err(e)) => {
                self.shared.lock().discard(handle);
                self.shared.wake.notify_one();
                Err(match e {
                    Opened::Refused => WgError::Refused(to),
                    Opened::Stopped(why) => WgError::Stopped(why),
                })
            }
            Err(_) => {
                self.shared.lock().discard(handle);
                self.shared.wake.notify_one();
                Err(WgError::TimedOut(to))
            }
        }
    }

    /// Accepts one TCP connection on `port` (the other side of the tests).
    pub async fn accept(&self, port: u16) -> Result<WgStream, WgError> {
        let handle = self.shared.lock().listen(port).map_err(WgError::Config)?;
        loop {
            match self.opened(handle).await {
                Ok(()) => {
                    let peer = self
                        .shared
                        .lock()
                        .sockets
                        .get::<tcp::Socket>(handle)
                        .remote_endpoint()
                        .map(|e| SocketAddr::new(e.addr.into(), e.port));
                    if let Some(peer) = peer {
                        return Ok(WgStream::new(self.shared.clone(), handle, peer));
                    }
                }
                Err(Opened::Stopped(why)) => return Err(WgError::Stopped(why)),
                // A half-open attempt was reset: listen again.
                Err(Opened::Refused) => {
                    let mut st = self.shared.lock();
                    let s = st.sockets.get_mut::<tcp::Socket>(handle);
                    s.abort();
                    let _ = s.listen(port);
                }
            }
        }
    }

    /// Waits until the connection is open.
    async fn opened(&self, handle: smoltcp::iface::SocketHandle) -> Result<(), Opened> {
        std::future::poll_fn(|cx| {
            let mut st = self.shared.lock();
            if let Some(why) = &st.stopped {
                return std::task::Poll::Ready(Err(Opened::Stopped(why.clone())));
            }
            let s = st.sockets.get_mut::<tcp::Socket>(handle);
            match s.state() {
                tcp::State::Listen | tcp::State::SynSent | tcp::State::SynReceived => {
                    s.register_send_waker(cx.waker());
                    std::task::Poll::Pending
                }
                tcp::State::Closed => std::task::Poll::Ready(Err(Opened::Refused)),
                _ => std::task::Poll::Ready(Ok(())),
            }
        })
        .await
    }

    /// Moves the network to a new UDP socket, as after the computer
    /// changes Wi-Fi or wakes up, and starts a new handshake. Open
    /// connections carry on. Returns the new local address.
    pub async fn rebind(&self) -> io::Result<SocketAddr> {
        let (tx, rx) = oneshot::channel();
        self.commands
            .send(Command::Rebind(tx))
            .map_err(|_| io::Error::other("the network stopped"))?;
        rx.await
            .map_err(|_| io::Error::other("the network stopped"))?
    }
}

enum Opened {
    Refused,
    Stopped(String),
}

/// The network's task: the only owner of the socket and WireGuard state.
struct Task {
    shared: Arc<Shared>,
    tunn: Tunn,
    udp: UdpSocket,
    /// Where the endpoint is: set from the configuration, then from where
    /// its authenticated packets come from (it may move too).
    peer: Option<SocketAddr>,
    allowed_ips: Arc<[IpNet]>,
    mtu: MtuWatcher,
    status: watch::Sender<Status>,
}

impl Task {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let mut timer = tokio::time::interval(TIMER_TICK);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut buf = vec![0u8; 65536];
        let why = loop {
            let delay = self.pump().await;
            tokio::select! {
                biased;
                c = commands.recv() => match c {
                    None => break "the network was stopped".to_string(),
                    Some(Command::Handshake) => {
                        if let Some(p) = self.tunn.format_handshake_initiation(false) {
                            self.send(p.into()).await;
                        }
                    }
                    Some(Command::Rebind(reply)) => {
                        let new = open_udp(bind_addr(self.peer));
                        let result = match new {
                            Ok(udp) => {
                                let addr = udp.local_addr();
                                self.udp = udp;
                                if let Some(p) = self.tunn.format_handshake_initiation(true) {
                                    self.send(p.into()).await;
                                }
                                addr
                            }
                            Err(e) => Err(e),
                        };
                        let _ = reply.send(result);
                    }
                },
                r = self.udp.recv_from(&mut buf) => match r {
                    Ok((n, from)) => {
                        self.incoming(&buf[..n], from).await;
                        // Take what else has arrived before the stack
                        // runs again, so a burst does not overflow the
                        // socket's buffer.
                        for _ in 0..RECV_BATCH {
                            match self.udp.try_recv_from(&mut buf) {
                                Ok((n, from)) => self.incoming(&buf[..n], from).await,
                                Err(_) => break,
                            }
                        }
                    }
                    // Errors such as an ICMP "port unreachable" are not
                    // the network's end: the timers keep trying.
                    Err(_) => tokio::time::sleep(TIMER_TICK).await,
                },
                _ = timer.tick() => match self.tick() {
                    Ok(Some(p)) => self.send(p).await,
                    Ok(None) => {}
                    Err(WireGuardError::ConnectionExpired) => {
                        self.status.send_if_modified(|s| {
                            let changed = *s == Status::Up;
                            *s = Status::Handshaking;
                            changed
                        });
                    }
                    Err(_) => {}
                },
                _ = self.shared.wake.notified() => {}
                _ = tokio::time::sleep(delay) => {}
            }
        };
        self.shared.lock().stop(why.clone());
        let _ = self.status.send(Status::Stopped(why));
    }

    /// Drives the protocol's timers and notes the traffic.
    fn tick(&mut self) -> Result<Option<WgKind>, WireGuardError> {
        let (since_handshake, tx, rx, _, _) = self.tunn.stats();
        *lock(&self.shared.stats) = Snapshot {
            at: Instant::now(),
            since_handshake,
            bytes_in: rx as u64,
            bytes_out: tx as u64,
        };
        self.tunn.update_timers()
    }

    /// Runs the TCP/IP stack and encrypts what it sends. Returns how long
    /// the stack may wait.
    async fn pump(&mut self) -> Duration {
        let (out, delay) = {
            let mut st = self.shared.lock();
            st.poll();
            let out: Vec<Vec<u8>> = st.phy.tx.drain(..).collect();
            (out, st.poll_delay())
        };
        for ip in out {
            let packet = Packet::from_bytes(BytesMut::from(&ip[..]));
            // No session yet: it is queued and a handshake starts.
            if let Some(wg) = self.tunn.handle_outgoing_packet(packet, None) {
                self.send(wg).await;
            }
        }
        delay
            .unwrap_or(Duration::from_secs(1))
            .min(Duration::from_secs(1))
    }

    async fn send(&self, wg: WgKind) {
        if let Some(peer) = self.peer {
            let p: Packet = wg.into();
            // A lost packet is sent again by TCP or the timers.
            let _ = self.udp.send_to(&p, peer).await;
        }
    }

    async fn incoming(&mut self, data: &[u8], from: SocketAddr) {
        let Ok(wg) = Packet::from_bytes(BytesMut::from(data)).try_into_wg() else {
            return;
        };
        match self.tunn.handle_incoming_packet(wg) {
            TunnResult::Done | TunnResult::Err(_) => {}
            TunnResult::WriteToNetwork(p) => {
                self.peer = Some(from);
                self.send(p).await;
                // Packets that waited for the handshake.
                let queued: Vec<WgKind> = self.tunn.get_queued_packets(&mut self.mtu).collect();
                for p in queued {
                    self.send(p).await;
                }
            }
            TunnResult::WriteToTunnel(p) => {
                self.peer = Some(from);
                // Empty: a keepalive. Otherwise only from addresses the
                // endpoint may send for, as WireGuard requires.
                let allowed =
                    source(&p).is_some_and(|a| self.allowed_ips.iter().any(|n| n.contains(&a)));
                if !p.is_empty() && allowed {
                    self.shared.lock().phy.push_rx(p.to_vec());
                }
            }
        }
        if self.tunn.stats().0.is_some() {
            self.status.send_if_modified(|s| {
                let changed = *s == Status::Handshaking;
                if changed {
                    *s = Status::Up;
                }
                changed
            });
        }
    }
}
