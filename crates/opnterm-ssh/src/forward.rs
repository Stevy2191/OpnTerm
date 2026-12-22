// SPDX-License-Identifier: GPL-3.0-or-later
//! Port forwarding over an SSH connection (like `ssh -L`, `ssh -D` and
//! `ssh -R`) that is already signed in: listeners on this computer whose
//! connections become `direct-tcpip` channels, and ports opened on the
//! server whose connections come back as channels and are passed on from
//! this computer.
//!
//! [`Forwards`] runs until it is dropped (or [`Forwards::stop`] is called),
//! and reports each forward's state through a watch channel.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use futures::future::BoxFuture;
use opnterm_core::forward::{ForwardKind, ForwardState, ForwardStatus, NOT_APPROVED, PortForward};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

use crate::socks;

/// A byte stream to the destination (an SSH channel, or a plain socket in
/// tests).
pub trait ForwardIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> ForwardIo for T {}
pub type ForwardStream = Box<dyn ForwardIo>;

/// Why the server would not open a channel to the destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenFailure {
    /// The server could not connect (refused, unreachable, unknown name).
    ConnectFailed,
    /// The server does not allow forwarding (`AllowTcpForwarding no`).
    Prohibited,
    /// The SSH connection is gone.
    Disconnected,
    Other(String),
}

impl OpenFailure {
    fn socks_reply(&self) -> u8 {
        match self {
            OpenFailure::ConnectFailed => socks::reply::CONNECTION_REFUSED,
            OpenFailure::Prohibited => socks::reply::NOT_ALLOWED,
            OpenFailure::Disconnected | OpenFailure::Other(_) => socks::reply::GENERAL_FAILURE,
        }
    }

    /// Why `host:port` could not be reached, in words.
    pub fn describe(&self, host: &str, port: u16) -> String {
        match self {
            OpenFailure::ConnectFailed => {
                format!("the server could not connect to {host}:{port}")
            }
            OpenFailure::Prohibited => "the server does not allow port forwarding".into(),
            OpenFailure::Disconnected => "the SSH connection is closed".into(),
            OpenFailure::Other(e) => format!("could not reach {host}:{port}: {e}"),
        }
    }
}

/// What a connection needs from the SSH connection under it.
pub trait ChannelOpener: Send + Sync + 'static {
    /// Opens a channel to `host:port` as seen from the server. `origin` is
    /// the local client, reported to the server as the originator.
    fn open_direct(
        self: Arc<Self>,
        host: String,
        port: u16,
        origin: SocketAddr,
    ) -> BoxFuture<'static, Result<ForwardStream, OpenFailure>>;

    /// Asks the server to listen on `port` (on every address when
    /// `for_others`, else its loopback) and passes on each connection made
    /// there. The error says why, in words.
    fn listen_remote(
        self: Arc<Self>,
        port: u16,
        for_others: bool,
    ) -> BoxFuture<'static, Result<RemoteListener, String>>;
}

/// A port the server listens on for a remote forward. Dropping it closes
/// the port on the server.
pub struct RemoteListener {
    /// Each connection made to the port. Ends when the SSH connection does.
    pub incoming: mpsc::Receiver<ForwardStream>,
    /// Closes the port on the server when dropped.
    pub guard: Box<dyn Send>,
}

/// Why the server would not open a port for a remote forward.
pub fn remote_refused(port: u16) -> String {
    format!(
        "the server refused to open port {port} (it is in use there, needs administrator rights, or remote forwarding is turned off)"
    )
}

/// How long a remote forward waits to reach its destination.
const REMOTE_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The running forwards of one connection. Dropping it stops them and
/// closes their connections.
pub struct Forwards {
    status: Arc<watch::Sender<Vec<ForwardStatus>>>,
    stop: watch::Sender<bool>,
}

impl Forwards {
    /// Opens a listener for each forward. One that cannot start (port in
    /// use, not allowed, invalid) is reported as failed; the others still
    /// start.
    pub async fn start(opener: Arc<dyn ChannelOpener>, forwards: &[PortForward]) -> Forwards {
        Self::start_except(opener, forwards, &[]).await
    }

    /// [`Self::start`], except that the forwards whose index is `true` in
    /// `refused` (they were not approved) fail without opening anything.
    pub async fn start_except(
        opener: Arc<dyn ChannelOpener>,
        forwards: &[PortForward],
        refused: &[bool],
    ) -> Forwards {
        let (status, _) = watch::channel(
            forwards
                .iter()
                .cloned()
                .map(ForwardStatus::new)
                .collect::<Vec<_>>(),
        );
        let status = Arc::new(status);
        let (stop, stop_rx) = watch::channel(false);
        for (i, f) in forwards.iter().enumerate() {
            let slot = Slot {
                index: i,
                forward: f.clone(),
                status: status.clone(),
            };
            let state = match f.validate() {
                _ if refused.get(i).copied().unwrap_or(false) => {
                    ForwardState::Failed(NOT_APPROVED.to_string())
                }
                Err(e) => ForwardState::Failed(e.to_string()),
                Ok(()) if f.is_remote() => {
                    match opener
                        .clone()
                        .listen_remote(f.listen_port, f.listens_for_others())
                        .await
                    {
                        Err(msg) => ForwardState::Failed(msg),
                        Ok(listener) => {
                            tokio::spawn(remote_accept_loop(slot, listener, stop_rx.clone()));
                            ForwardState::Listening
                        }
                    }
                }
                Ok(()) => match bind(f).await {
                    Err(msg) => ForwardState::Failed(msg),
                    Ok(listeners) => {
                        for l in listeners {
                            tokio::spawn(accept_loop(
                                slot.clone(),
                                l,
                                opener.clone(),
                                stop_rx.clone(),
                            ));
                        }
                        ForwardState::Listening
                    }
                },
            };
            status.send_modify(|s| s[i].state = state);
        }
        Forwards { status, stop }
    }

    /// Follows the forwards' states. The channel closes after they stop.
    pub fn subscribe(&self) -> watch::Receiver<Vec<ForwardStatus>> {
        self.status.subscribe()
    }

    /// The states now.
    pub fn snapshot(&self) -> Vec<ForwardStatus> {
        self.status.borrow().clone()
    }

    /// Closes the listeners and every forwarded connection.
    pub fn stop(&self) {
        let _ = self.stop.send(true);
        self.status.send_if_modified(|all| {
            let mut changed = false;
            for s in all.iter_mut() {
                if matches!(s.state, ForwardState::Starting | ForwardState::Listening) {
                    s.state = ForwardState::Stopped;
                    changed = true;
                }
                if s.connections != 0 {
                    s.connections = 0;
                    changed = true;
                }
            }
            changed
        });
    }
}

impl Drop for Forwards {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Where a task reports to.
#[derive(Clone)]
struct Slot {
    index: usize,
    forward: PortForward,
    status: Arc<watch::Sender<Vec<ForwardStatus>>>,
}

impl Slot {
    fn update(&self, f: impl FnOnce(&mut ForwardStatus)) {
        self.status.send_modify(|all| {
            if let Some(s) = all.get_mut(self.index) {
                f(s);
            }
        });
    }

    fn stopped(&self) -> bool {
        self.status
            .borrow()
            .get(self.index)
            .is_none_or(|s| s.state == ForwardState::Stopped)
    }
}

/// Binds the forward's port: 127.0.0.1 (and ::1 when it is free too), or
/// every IPv4 address when the user allowed other computers.
async fn bind(f: &PortForward) -> Result<Vec<TcpListener>, String> {
    let port = f.listen_port;
    if f.listens_for_others() {
        let l = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            .await
            .map_err(|e| bind_error(port, &e))?;
        return Ok(vec![l]);
    }
    let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|e| bind_error(port, &e))?;
    let mut out = vec![v4];
    // "localhost" may resolve to ::1 first. Without IPv6 (or with the port
    // taken there) IPv4 still works.
    if let Ok(v6) = TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await {
        out.push(v6);
    }
    Ok(out)
}

/// The reason shown in the status bar.
pub fn bind_error(port: u16, e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::AddrInUse => format!("port {port} is already in use"),
        std::io::ErrorKind::PermissionDenied if port < 1024 => {
            format!("port {port} is not allowed (ports below 1024 need administrator rights)")
        }
        std::io::ErrorKind::PermissionDenied => format!("port {port} is not allowed"),
        std::io::ErrorKind::AddrNotAvailable => {
            format!("port {port}: the address is not available")
        }
        _ => format!("port {port} could not be opened: {e}"),
    }
}

/// Resolves once the forwards stop (or their owner is gone).
async fn stopping(stop: &mut watch::Receiver<bool>) {
    // Drop the borrow at once: it must not be held across an await.
    let _ = stop.wait_for(|s| *s).await.map(|_| ());
}

async fn accept_loop(
    slot: Slot,
    listener: TcpListener,
    opener: Arc<dyn ChannelOpener>,
    mut stop: watch::Receiver<bool>,
) {
    let for_connections = stop.clone();
    loop {
        tokio::select! {
            r = listener.accept() => match r {
                Ok((conn, peer)) => {
                    let _ = conn.set_nodelay(true);
                    tokio::spawn(serve(
                        slot.clone(),
                        conn,
                        peer,
                        opener.clone(),
                        for_connections.clone(),
                    ));
                }
                // Out of file descriptors and the like: keep listening.
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
            },
            () = stopping(&mut stop) => return,
        }
    }
}

/// Takes the connections the server passes on for a remote forward.
async fn remote_accept_loop(
    slot: Slot,
    mut listener: RemoteListener,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            conn = listener.incoming.recv() => match conn {
                Some(channel) => {
                    tokio::spawn(serve_remote(slot.clone(), channel, stop.clone()));
                }
                // The SSH connection is gone.
                None => return,
            },
            () = stopping(&mut stop) => return,
        }
    }
}

/// Passes one connection made on the server to the forward's destination,
/// as this computer reaches it.
async fn serve_remote(slot: Slot, mut channel: ForwardStream, mut stop: watch::Receiver<bool>) {
    let _open = Open::new(&slot);
    let ForwardKind::Remote { host, port } = &slot.forward.kind else {
        return;
    };
    let run = async {
        let connect = TcpStream::connect((host.as_str(), *port));
        let mut conn = match tokio::time::timeout(REMOTE_CONNECT_TIMEOUT, connect).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                return Err(format!(
                    "this computer could not connect to {host}:{port}: {e}"
                ));
            }
            Err(_) => {
                return Err(format!(
                    "this computer could not connect to {host}:{port}: timed out"
                ));
            }
        };
        let _ = conn.set_nodelay(true);
        let _ = tokio::io::copy_bidirectional(&mut conn, &mut channel).await;
        Ok(())
    };
    let result = tokio::select! {
        r = run => r,
        () = stopping(&mut stop) => Ok(()),
    };
    if let Err(e) = result
        && !slot.stopped()
    {
        slot.update(|s| s.last_error = Some(e));
    }
}

/// Counts a connection while it is open.
struct Open<'a>(&'a Slot);

impl<'a> Open<'a> {
    fn new(slot: &'a Slot) -> Self {
        // A connection accepted just as the forwards stop is not counted.
        if !slot.stopped() {
            slot.update(|s| s.connections += 1);
        }
        Open(slot)
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        if !self.0.stopped() {
            self.0
                .update(|s| s.connections = s.connections.saturating_sub(1));
        }
    }
}

async fn serve(
    slot: Slot,
    conn: TcpStream,
    peer: SocketAddr,
    opener: Arc<dyn ChannelOpener>,
    mut stop: watch::Receiver<bool>,
) {
    let _open = Open::new(&slot);
    let result = tokio::select! {
        r = forward_one(&slot.forward, conn, peer, opener) => r,
        () = stopping(&mut stop) => Ok(()),
    };
    if let Err(e) = result
        && !slot.stopped()
    {
        slot.update(|s| s.last_error = Some(e));
    }
}

async fn forward_one(
    f: &PortForward,
    mut conn: TcpStream,
    peer: SocketAddr,
    opener: Arc<dyn ChannelOpener>,
) -> Result<(), String> {
    let mut channel = match &f.kind {
        ForwardKind::Local { host, port } => opener
            .open_direct(host.clone(), *port, peer)
            .await
            .map_err(|e| e.describe(host, *port))?,
        ForwardKind::Socks => {
            let (host, port) = socks::accept(&mut conn).await.map_err(|e| e.to_string())?;
            match opener.open_direct(host.clone(), port, peer).await {
                Ok(ch) => {
                    socks::send_reply(&mut conn, socks::reply::SUCCEEDED)
                        .await
                        .map_err(|e| e.to_string())?;
                    ch
                }
                Err(e) => {
                    let _ = socks::send_reply(&mut conn, e.socks_reply()).await;
                    return Err(e.describe(&host, port));
                }
            }
        }
        // Remote forwards never get here: the server listens for them.
        ForwardKind::Remote { .. } => return Ok(()),
    };
    // Either side closing ends the connection; errors after the start
    // (a reset, say) are normal endings, not worth reporting.
    let _ = tokio::io::copy_bidirectional(&mut conn, &mut channel).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Connects straight from this computer, standing in for the server.
    struct DirectOpener;

    impl ChannelOpener for DirectOpener {
        fn open_direct(
            self: Arc<Self>,
            host: String,
            port: u16,
            _origin: SocketAddr,
        ) -> BoxFuture<'static, Result<ForwardStream, OpenFailure>> {
            Box::pin(async move {
                if host == "forbidden" {
                    return Err(OpenFailure::Prohibited);
                }
                TcpStream::connect((host.as_str(), port))
                    .await
                    .map(|s| Box::new(s) as ForwardStream)
                    .map_err(|_| OpenFailure::ConnectFailed)
            })
        }

        /// The "server" listens on this computer's loopback.
        fn listen_remote(
            self: Arc<Self>,
            port: u16,
            _for_others: bool,
        ) -> BoxFuture<'static, Result<RemoteListener, String>> {
            Box::pin(async move {
                let l = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                    .await
                    .map_err(|_| remote_refused(port))?;
                let (tx, rx) = mpsc::channel(8);
                let task = tokio::spawn(async move {
                    while let Ok((c, _)) = l.accept().await {
                        if tx.send(Box::new(c) as ForwardStream).await.is_err() {
                            return;
                        }
                    }
                });
                Ok(RemoteListener {
                    incoming: rx,
                    guard: Box::new(AbortOnDrop(task)),
                })
            })
        }
    }

    struct AbortOnDrop(tokio::task::JoinHandle<()>);

    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    /// Echoes every connection; returns its port.
    async fn echo_server() -> u16 {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                tokio::spawn(async move {
                    let (mut r, mut w) = c.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        port
    }

    /// A port nothing listens on. Each call gives another one, from below
    /// where the system picks its own: a port the system just freed may go
    /// to a server of a test that runs at the same time.
    fn free_port() -> u16 {
        use std::sync::atomic::{AtomicU16, Ordering};
        static NEXT: AtomicU16 = AtomicU16::new(21_000);
        loop {
            let port = NEXT.fetch_add(1, Ordering::Relaxed);
            if std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
                return port;
            }
        }
    }

    async fn wait_until(
        rx: &mut watch::Receiver<Vec<ForwardStatus>>,
        f: impl Fn(&[ForwardStatus]) -> bool,
    ) {
        tokio::time::timeout(Duration::from_secs(5), rx.wait_for(|s| f(s)))
            .await
            .expect("state not reached")
            .expect("sender gone");
    }

    async fn echo_through(port: u16, msg: &[u8]) -> Vec<u8> {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        c.write_all(msg).await.unwrap();
        let mut buf = vec![0u8; msg.len()];
        c.read_exact(&mut buf).await.unwrap();
        buf
    }

    async fn socks_connect(port: u16, host: &str, dest: u16) -> (TcpStream, u8) {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        c.write_all(&[5, 1, 0]).await.unwrap();
        let mut m = [0u8; 2];
        c.read_exact(&mut m).await.unwrap();
        assert_eq!(m, [5, 0]);
        let mut req = vec![5, 1, 0, 3, host.len() as u8];
        req.extend_from_slice(host.as_bytes());
        req.extend_from_slice(&dest.to_be_bytes());
        c.write_all(&req).await.unwrap();
        let mut rep = [0u8; 10];
        c.read_exact(&mut rep).await.unwrap();
        (c, rep[1])
    }

    #[tokio::test]
    async fn local_forward_carries_data_and_counts_connections() {
        let echo = echo_server().await;
        let port = free_port();
        let fw = Forwards::start(
            Arc::new(DirectOpener),
            &[PortForward::local(port, "127.0.0.1", echo)],
        )
        .await;
        assert_eq!(fw.snapshot()[0].state, ForwardState::Listening);
        let mut rx = fw.subscribe();

        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        wait_until(&mut rx, |s| s[0].connections == 1).await;
        c.write_all(b"hello").await.unwrap();
        let mut buf = [0u8; 5];
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hello");
        drop(c);
        wait_until(&mut rx, |s| s[0].connections == 0).await;
        assert_eq!(echo_through(port, b"again").await, b"again");
    }

    #[tokio::test]
    async fn socks_forward_connects_by_name() {
        let echo = echo_server().await;
        let port = free_port();
        let fw = Forwards::start(Arc::new(DirectOpener), &[PortForward::socks(port)]).await;
        assert_eq!(fw.snapshot()[0].state, ForwardState::Listening);
        let (mut c, code) = socks_connect(port, "localhost", echo).await;
        assert_eq!(code, socks::reply::SUCCEEDED);
        c.write_all(b"via socks").await.unwrap();
        let mut buf = [0u8; 9];
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"via socks");
    }

    #[tokio::test]
    async fn refused_destinations_are_reported() {
        let port = free_port();
        let closed = free_port();
        let fw = Forwards::start(Arc::new(DirectOpener), &[PortForward::socks(port)]).await;
        let mut rx = fw.subscribe();
        let (_c, code) = socks_connect(port, "127.0.0.1", closed).await;
        assert_eq!(code, socks::reply::CONNECTION_REFUSED);
        let want = format!("the server could not connect to 127.0.0.1:{closed}");
        wait_until(&mut rx, |s| s[0].last_error.as_deref() == Some(&want)).await;
        let (_c, code) = socks_connect(port, "forbidden", 80).await;
        assert_eq!(code, socks::reply::NOT_ALLOWED);
        wait_until(&mut rx, |s| {
            s[0].last_error.as_deref() == Some("the server does not allow port forwarding")
        })
        .await;
        // The listener is still fine.
        assert_eq!(fw.snapshot()[0].state, ForwardState::Listening);
    }

    #[tokio::test]
    async fn a_port_in_use_fails_only_that_forward() {
        let echo = echo_server().await;
        let taken = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let taken_port = taken.local_addr().unwrap().port();
        let good = free_port();
        let fw = Forwards::start(
            Arc::new(DirectOpener),
            &[
                PortForward::local(taken_port, "127.0.0.1", echo),
                PortForward::local(good, "127.0.0.1", echo),
                PortForward::local(free_port(), "", echo),
            ],
        )
        .await;
        let s = fw.snapshot();
        assert_eq!(
            s[0].state,
            ForwardState::Failed(format!("port {taken_port} is already in use"))
        );
        assert_eq!(s[1].state, ForwardState::Listening);
        assert_eq!(
            s[2].state,
            ForwardState::Failed("Enter the destination host.".into())
        );
        assert_eq!(echo_through(good, b"ok").await, b"ok");
    }

    #[tokio::test]
    async fn dropping_frees_the_port_and_closes_connections() {
        let echo = echo_server().await;
        let port = free_port();
        let fw = Forwards::start(
            Arc::new(DirectOpener),
            &[PortForward::local(port, "127.0.0.1", echo)],
        )
        .await;
        let mut rx = fw.subscribe();
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        wait_until(&mut rx, |s| s[0].connections == 1).await;
        drop(fw);
        assert_eq!(rx.borrow()[0].state, ForwardState::Stopped);
        assert_eq!(rx.borrow()[0].connections, 0);
        // The forwarded connection is closed...
        let mut buf = [0u8; 1];
        let n = tokio::time::timeout(Duration::from_secs(5), c.read(&mut buf))
            .await
            .unwrap()
            .unwrap_or(0);
        assert_eq!(n, 0);
        // ...and the port can be opened again.
        let mut rebound = None;
        for _ in 0..50 {
            if let Ok(l) = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
                rebound = Some(l);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(rebound.is_some(), "port {port} still taken");
    }

    #[tokio::test]
    async fn remote_forward_reaches_the_destination_from_here() {
        let echo = echo_server().await;
        let server_port = free_port();
        let closed = free_port();
        let taken = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let taken_port = taken.local_addr().unwrap().port();
        let fw = Forwards::start(
            Arc::new(DirectOpener),
            &[
                PortForward::remote(server_port, "127.0.0.1", echo),
                PortForward::remote(taken_port, "127.0.0.1", echo),
                PortForward::remote(free_port(), "127.0.0.1", closed),
            ],
        )
        .await;
        let s = fw.snapshot();
        assert_eq!(s[0].state, ForwardState::Listening);
        assert_eq!(s[1].state, ForwardState::Failed(remote_refused(taken_port)));
        assert_eq!(s[2].state, ForwardState::Listening);
        let mut rx = fw.subscribe();

        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, server_port))
            .await
            .unwrap();
        wait_until(&mut rx, |s| s[0].connections == 1).await;
        c.write_all(b"back home").await.unwrap();
        let mut buf = [0u8; 9];
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"back home");

        // A destination that refuses is reported on that forward.
        let third = fw.snapshot()[2].forward.listen_port;
        let _c = TcpStream::connect((Ipv4Addr::LOCALHOST, third))
            .await
            .unwrap();
        wait_until(&mut rx, |s| {
            s[2].last_error.as_deref().is_some_and(|e| {
                e.starts_with(&format!(
                    "this computer could not connect to 127.0.0.1:{closed}"
                ))
            })
        })
        .await;

        // Stopping closes the port on the "server".
        drop(fw);
        let mut rebound = false;
        for _ in 0..50 {
            if std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, server_port)).is_ok() {
                rebound = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(rebound, "server port {server_port} still taken");
    }

    #[tokio::test]
    async fn refused_forwards_open_nothing() {
        let echo = echo_server().await;
        let (refused, allowed) = (free_port(), free_port());
        let fw = Forwards::start_except(
            Arc::new(DirectOpener),
            &[
                PortForward::remote(refused, "127.0.0.1", echo),
                PortForward::local(allowed, "127.0.0.1", echo),
            ],
            &[true, false],
        )
        .await;
        let s = fw.snapshot();
        assert_eq!(s[0].state, ForwardState::Failed(NOT_APPROVED.into()));
        assert_eq!(s[1].state, ForwardState::Listening);
        // Nothing listens on the refused one's port.
        assert!(std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, refused)).is_ok());
    }

    #[test]
    fn bind_error_texts() {
        use std::io::{Error, ErrorKind};
        assert_eq!(
            bind_error(8080, &Error::from(ErrorKind::AddrInUse)),
            "port 8080 is already in use"
        );
        assert_eq!(
            bind_error(80, &Error::from(ErrorKind::PermissionDenied)),
            "port 80 is not allowed (ports below 1024 need administrator rights)"
        );
        assert_eq!(
            bind_error(8080, &Error::from(ErrorKind::PermissionDenied)),
            "port 8080 is not allowed"
        );
    }
}
