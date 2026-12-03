// SPDX-License-Identifier: GPL-3.0-or-later
//! [`WgStream`]: one TCP connection through a WireGuard network, as an
//! ordinary async byte stream. SSH, Telnet and SFTP use it like a socket.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use smoltcp::iface::SocketHandle;
use smoltcp::socket::tcp;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::device::Shared;

/// A TCP connection inside the tunnel. Reads wait for data and writes
/// wait for room in the connection's bounded buffer, so a slow side holds
/// the other back instead of filling memory. Dropping it closes the
/// connection cleanly.
pub struct WgStream {
    shared: Arc<Shared>,
    handle: SocketHandle,
    peer: SocketAddr,
}

impl std::fmt::Debug for WgStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgStream")
            .field("peer", &self.peer)
            .finish()
    }
}

fn stopped(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, why.to_string())
}

impl WgStream {
    pub(crate) fn new(shared: Arc<Shared>, handle: SocketHandle, peer: SocketAddr) -> Self {
        shared.opened();
        Self {
            shared,
            handle,
            peer,
        }
    }

    /// The address at the other end, inside the network.
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }
}

impl AsyncRead for WgStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let mut st = self.shared.lock();
        if let Some(why) = &st.stopped {
            return Poll::Ready(Err(stopped(why)));
        }
        let s = st.sockets.get_mut::<tcp::Socket>(self.handle);
        if s.can_recv() {
            let n = s
                .recv_slice(buf.initialize_unfilled())
                .map_err(|e| io::Error::other(e.to_string()))?;
            buf.advance(n);
            drop(st);
            // Room in the window: let the other side know.
            self.shared.wake.notify_one();
            return Poll::Ready(Ok(()));
        }
        if !s.may_recv() {
            // The other side finished sending (or the connection ended).
            return Poll::Ready(Ok(()));
        }
        s.register_recv_waker(cx.waker());
        Poll::Pending
    }
}

impl AsyncWrite for WgStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut st = self.shared.lock();
        if let Some(why) = &st.stopped {
            return Poll::Ready(Err(stopped(why)));
        }
        let s = st.sockets.get_mut::<tcp::Socket>(self.handle);
        if !s.may_send() {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        if s.can_send() {
            let n = s
                .send_slice(data)
                .map_err(|e| io::Error::other(e.to_string()))?;
            drop(st);
            self.shared.wake.notify_one();
            return Poll::Ready(Ok(n));
        }
        s.register_send_waker(cx.waker());
        Poll::Pending
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Written data is already queued for sending.
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut st = self.shared.lock();
        if st.stopped.is_none() {
            st.sockets.get_mut::<tcp::Socket>(self.handle).close();
        }
        drop(st);
        self.shared.wake.notify_one();
        Poll::Ready(Ok(()))
    }
}

impl Drop for WgStream {
    fn drop(&mut self) {
        self.shared.lock().release(self.handle);
        self.shared.closed();
        self.shared.wake.notify_one();
    }
}
