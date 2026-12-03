// SPDX-License-Identifier: GPL-3.0-or-later
//! [`WgUdp`]: a UDP socket inside a WireGuard network, for DNS queries to
//! the network's own name servers (and the test peer's name server).

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::task::Poll;

use smoltcp::iface::SocketHandle;
use smoltcp::socket::udp;

use crate::device::Shared;

/// A UDP socket inside the tunnel. Datagrams to addresses outside the
/// network's allowed addresses are refused before anything is sent.
pub struct WgUdp {
    shared: Arc<Shared>,
    handle: SocketHandle,
    allowed: Arc<[opnterm_core::network::IpNet]>,
}

impl std::fmt::Debug for WgUdp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgUdp").finish_non_exhaustive()
    }
}

fn stopped(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, why.to_string())
}

impl WgUdp {
    pub(crate) fn new(
        shared: Arc<Shared>,
        handle: SocketHandle,
        allowed: Arc<[opnterm_core::network::IpNet]>,
    ) -> Self {
        shared.opened();
        Self {
            shared,
            handle,
            allowed,
        }
    }

    /// Sends one datagram, waiting for room if the socket's queue is full.
    pub async fn send_to(&self, data: &[u8], to: SocketAddr) -> io::Result<()> {
        if !self.allowed.iter().any(|n| n.contains(&to.ip())) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not in the network's allowed addresses", to.ip()),
            ));
        }
        std::future::poll_fn(|cx| {
            let mut st = self.shared.lock();
            if let Some(why) = &st.stopped {
                return Poll::Ready(Err(stopped(why)));
            }
            let s = st.sockets.get_mut::<udp::Socket>(self.handle);
            if !s.can_send() {
                s.register_send_waker(cx.waker());
                return Poll::Pending;
            }
            let sent = s
                .send_slice(data, smoltcp::wire::IpEndpoint::from(to))
                .map_err(|e| io::Error::other(e.to_string()));
            drop(st);
            self.shared.wake.notify_one();
            Poll::Ready(sent)
        })
        .await
    }

    /// Waits for one datagram; returns its length and where it came from.
    /// A datagram longer than `buf` is cut short.
    pub async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        std::future::poll_fn(|cx| {
            let mut st = self.shared.lock();
            if let Some(why) = &st.stopped {
                return Poll::Ready(Err(stopped(why)));
            }
            let s = st.sockets.get_mut::<udp::Socket>(self.handle);
            match s.recv() {
                Ok((data, meta)) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    let from = SocketAddr::new(meta.endpoint.addr.into(), meta.endpoint.port);
                    Poll::Ready(Ok((n, from)))
                }
                Err(_) => {
                    s.register_recv_waker(cx.waker());
                    Poll::Pending
                }
            }
        })
        .await
    }
}

impl Drop for WgUdp {
    fn drop(&mut self) {
        self.shared.lock().remove_udp(self.handle);
        self.shared.closed();
    }
}
