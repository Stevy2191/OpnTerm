// SPDX-License-Identifier: GPL-3.0-or-later
//! The user-space TCP/IP stack (smoltcp) on this device's side of the
//! tunnel. Decrypted packets from WireGuard go in through [`Phy::rx`];
//! what the stack sends comes out of [`Phy::tx`] for WireGuard to encrypt.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use opnterm_core::network::IpNet;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{tcp, udp};
use smoltcp::time::Instant;
use smoltcp::wire::{HardwareAddress, IpCidr};

/// Each TCP connection's buffers, each way. Bounded, so a fast sender
/// waits for a slow receiver instead of filling memory.
pub const TCP_BUFFER: usize = 256 * 1024;
/// Packets waiting each way between WireGuard and the stack. More are
/// dropped, as a router would; TCP sends them again.
const MAX_QUEUED: usize = 1024;
/// Datagrams a UDP socket holds each way (DNS needs only a few).
const UDP_PACKETS: usize = 16;
/// How long a closed connection may wait for the other side's FIN before
/// it is dropped.
const CLOSE_GRACE: Duration = Duration::from_secs(30);

/// The stack's "network card": two packet queues.
pub(crate) struct Phy {
    pub rx: VecDeque<Vec<u8>>,
    pub tx: VecDeque<Vec<u8>>,
    mtu: usize,
}

pub(crate) struct Rx(Vec<u8>);
pub(crate) struct Tx<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let r = f(&mut packet);
        self.0.push_back(packet);
        r
    }
}

impl Device for Phy {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        let packet = self.rx.pop_front()?;
        Some((Rx(packet), Tx(&mut self.tx)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        (self.tx.len() < MAX_QUEUED).then_some(Tx(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = self.mtu;
        caps
    }
}

impl Phy {
    /// A decrypted packet from the tunnel.
    pub fn push_rx(&mut self, packet: Vec<u8>) {
        if self.rx.len() < MAX_QUEUED {
            self.rx.push_back(packet);
        }
    }
}

struct Closing {
    handle: SocketHandle,
    /// When to stop waiting for the other side and reset.
    deadline: std::time::Instant,
    aborted: bool,
}

pub(crate) struct Stack {
    pub iface: Interface,
    pub sockets: SocketSet<'static>,
    pub phy: Phy,
    start: std::time::Instant,
    next_port: u16,
    /// Connections whose stream was dropped.
    closing: Vec<Closing>,
    /// Set when the network stops; every stream then fails with it.
    pub stopped: Option<String>,
}

/// A random number for the stack's seed and first port.
fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    // A failing system generator only makes ports predictable.
    let _ = getrandom::fill(&mut b);
    u64::from_le_bytes(b)
}

impl Stack {
    /// `addresses`: this device's addresses in the tunnel. The stack holds
    /// one IPv4 and one IPv6 address (the first of each).
    pub fn new(addresses: &[IpNet], mtu: u16) -> Stack {
        let mut phy = Phy {
            rx: VecDeque::new(),
            tx: VecDeque::new(),
            mtu: mtu.into(),
        };
        let start = std::time::Instant::now();
        let mut config = Config::new(HardwareAddress::Ip);
        config.random_seed = random_u64();
        let mut iface = Interface::new(config, &mut phy, Instant::from_millis(0));
        let v4 = addresses.iter().find(|a| a.addr().is_ipv4());
        let v6 = addresses.iter().find(|a| a.addr().is_ipv6());
        iface.update_ip_addrs(|ips| {
            for a in [v4, v6].into_iter().flatten() {
                let _ = ips.push(IpCidr::new(a.addr().into(), a.prefix_len()));
            }
        });
        // Everything goes into the tunnel; with no link layer the
        // "gateway" is only a placeholder.
        let routes = iface.routes_mut();
        if let Some(IpNet::V4(a)) = v4 {
            let _ = routes.add_default_ipv4_route(a.addr());
        }
        if let Some(IpNet::V6(a)) = v6 {
            let _ = routes.add_default_ipv6_route(a.addr());
        }
        Stack {
            iface,
            sockets: SocketSet::new(Vec::new()),
            phy,
            start,
            next_port: 49152 + (random_u64() % 16384) as u16,
            closing: Vec::new(),
            stopped: None,
        }
    }

    fn now(&self) -> Instant {
        Instant::from_millis(self.start.elapsed().as_millis() as i64)
    }

    /// Moves packets and timers along, and lets go of connections whose
    /// stream was dropped once they have closed.
    pub fn poll(&mut self) {
        let now = self.now();
        self.iface.poll(now, &mut self.phy, &mut self.sockets);
        let wall = std::time::Instant::now();
        let Stack {
            sockets, closing, ..
        } = self;
        closing.retain_mut(|c| {
            let s = sockets.get_mut::<tcp::Socket>(c.handle);
            // An aborted one has sent its reset in the poll above.
            if c.aborted || matches!(s.state(), tcp::State::Closed | tcp::State::TimeWait) {
                sockets.remove(c.handle);
                return false;
            }
            if wall >= c.deadline {
                s.abort();
                c.aborted = true;
            }
            true
        });
    }

    /// When the stack next needs [`Stack::poll`] if nothing arrives.
    pub fn poll_delay(&mut self) -> Option<Duration> {
        let now = self.now();
        self.iface
            .poll_delay(now, &self.sockets)
            .map(|d| Duration::from_micros(d.total_micros()))
    }

    fn new_socket(&mut self) -> tcp::Socket<'static> {
        let mut s = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; TCP_BUFFER]),
            tcp::SocketBuffer::new(vec![0; TCP_BUFFER]),
        );
        s.set_nagle_enabled(false);
        // Acknowledge at once: a delayed ACK also delays the window update
        // a full receiver sends once it has room, and the sender then waits
        // for its retransmit timer (seconds) instead of milliseconds.
        s.set_ack_delay(None);
        s
    }

    /// Starts a connection to `to`.
    pub fn connect(&mut self, to: SocketAddr) -> Result<SocketHandle, String> {
        let mut s = self.new_socket();
        let port = self.next_port;
        self.next_port = if port == u16::MAX { 49152 } else { port + 1 };
        s.connect(self.iface.context(), to, port)
            .map_err(|e| format!("cannot connect to {to}: {e}"))?;
        Ok(self.sockets.add(s))
    }

    /// Waits for one connection on `port` (the test peer's side).
    pub fn listen(&mut self, port: u16) -> Result<SocketHandle, String> {
        let mut s = self.new_socket();
        s.listen(port)
            .map_err(|e| format!("cannot listen on {port}: {e}"))?;
        Ok(self.sockets.add(s))
    }

    /// A UDP socket on `port`, or on a free port for `None` (DNS queries).
    pub fn bind_udp(&mut self, port: Option<u16>) -> Result<SocketHandle, String> {
        let buffer = || {
            udp::PacketBuffer::new(
                vec![udp::PacketMetadata::EMPTY; UDP_PACKETS],
                vec![0; UDP_PACKETS * 1500],
            )
        };
        let mut s = udp::Socket::new(buffer(), buffer());
        let port = port.unwrap_or_else(|| {
            let p = self.next_port;
            self.next_port = if p == u16::MAX { 49152 } else { p + 1 };
            p
        });
        s.bind(port)
            .map_err(|e| format!("cannot use UDP port {port}: {e}"))?;
        Ok(self.sockets.add(s))
    }

    /// A UDP socket was dropped; it holds no connection, so it goes now.
    pub fn remove_udp(&mut self, h: SocketHandle) {
        self.sockets.remove(h);
    }

    /// A stream was dropped: close its connection, and let it go once
    /// closed.
    pub fn release(&mut self, h: SocketHandle) {
        self.sockets.get_mut::<tcp::Socket>(h).close();
        self.closing.push(Closing {
            handle: h,
            deadline: std::time::Instant::now() + CLOSE_GRACE,
            aborted: false,
        });
    }

    /// Drops a connection now (a failed connect).
    pub fn discard(&mut self, h: SocketHandle) {
        self.sockets.get_mut::<tcp::Socket>(h).abort();
        self.closing.push(Closing {
            handle: h,
            deadline: std::time::Instant::now(),
            aborted: true,
        });
    }

    /// The network stopped: every connection fails with `why`.
    pub fn stop(&mut self, why: String) {
        self.stopped = Some(why);
        for (_, s) in self.sockets.iter_mut() {
            if let smoltcp::socket::Socket::Tcp(t) = s {
                t.abort();
            }
        }
    }
}

/// The source address of an IP packet, if it is one.
pub(crate) fn source(packet: &[u8]) -> Option<IpAddr> {
    match packet.first()? >> 4 {
        4 if packet.len() >= 20 => {
            let b: [u8; 4] = packet[12..16].try_into().ok()?;
            Some(IpAddr::from(b))
        }
        6 if packet.len() >= 40 => {
            let b: [u8; 16] = packet[8..24].try_into().ok()?;
            Some(IpAddr::from(b))
        }
        _ => None,
    }
}
