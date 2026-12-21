// SPDX-License-Identifier: GPL-3.0-or-later
//! Ping sweep over an unprivileged ICMP datagram socket.
//!
//! macOS hands such sockets the whole IP packet; Linux hands over just the
//! ICMP message (and rewrites the identifier). Replies are therefore matched
//! by their source address and type only, and the TTL a reply arrived with
//! is known only where the IP header comes along (macOS).

use std::time::Duration;

// Windows has no unprivileged ICMP datagram socket: it pings through the
// system's echo function instead (see `icmp_windows`).
#[cfg(windows)]
pub use crate::icmp_windows::{ping_once, sweep};
#[cfg(not(windows))]
pub use unix::{ping_once, sweep};

/// A device's first ping reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub rtt: Duration,
    /// The TTL it arrived with, where the system tells.
    pub ttl: Option<u8>,
}

/// Everything that is for the datagram socket. One gate for the whole
/// module, so no item can be left un-gated on Windows.
#[cfg(not(windows))]
mod unix {
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use socket2::{Domain, Protocol, Socket, Type};
    use tokio::net::UdpSocket;

    use super::Reply;

    const ECHO_REQUEST: u8 = 8;
    const ECHO_REPLY: u8 = 0;

    /// Pings every address, adding those that reply to `replied` with their
    /// first reply. Returns false when ping is not available here (the socket
    /// could not be made).
    pub async fn sweep(
        targets: Vec<Ipv4Addr>,
        interval: Duration,
        wait: Duration,
        replied: Arc<Mutex<HashMap<Ipv4Addr, Reply>>>,
    ) -> bool {
        let Ok(sock) = socket() else {
            return false;
        };
        let sock = Arc::new(sock);
        // When each request went out, for the round-trip time.
        let sent: Arc<Mutex<HashMap<Ipv4Addr, Instant>>> = Arc::default();
        // Stopped with this function, however it ends: if the caller drops it
        // (a stopped scan), the receive loop must not outlive it.
        let _rx = {
            let (sock, replied, sent) = (sock.clone(), replied.clone(), sent.clone());
            AbortOnDrop(tokio::spawn(async move {
                let mut buf = [0u8; 1500];
                loop {
                    let Ok((n, from)) = sock.recv_from(&mut buf).await else {
                        // Keep a persistent error from spinning.
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        continue;
                    };
                    let now = Instant::now();
                    if let (IpAddr::V4(ip), Some(ECHO_REPLY)) = (from.ip(), icmp_type(&buf[..n]))
                        && let Some(at) = sent.lock().unwrap_or_else(|e| e.into_inner()).get(&ip)
                    {
                        replied
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .entry(ip)
                            .or_insert_with(|| Reply {
                                rtt: now.saturating_duration_since(*at),
                                ttl: ip_ttl(&buf[..n]),
                            });
                    }
                }
            }))
        };
        let id = (std::process::id() & 0xffff) as u16;
        for (seq, addr) in targets.iter().enumerate() {
            let pkt = echo_request(id, seq as u16);
            sent.lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(*addr, Instant::now());
            // A send that fails (no route for this address) just gets no reply.
            let _ = sock.send_to(&pkt, SocketAddr::from((*addr, 0))).await;
            tokio::time::sleep(interval).await;
        }
        tokio::time::sleep(wait).await;
        true
    }

    /// Aborts its task when dropped.
    struct AbortOnDrop(tokio::task::JoinHandle<()>);

    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    /// Pings `addr` once: the round-trip time, `Ok(None)` when no reply came
    /// within `timeout`, or an error when ping is not available here.
    pub async fn ping_once(
        addr: Ipv4Addr,
        seq: u16,
        timeout: Duration,
    ) -> std::io::Result<Option<Duration>> {
        let sock = socket()?;
        let id = (std::process::id() & 0xffff) as u16;
        let start = Instant::now();
        sock.send_to(&echo_request(id, seq), SocketAddr::from((addr, 0)))
            .await?;
        let wait = async {
            let mut buf = [0u8; 1500];
            loop {
                let (n, from) = sock.recv_from(&mut buf).await?;
                if from.ip() == IpAddr::V4(addr) && icmp_type(&buf[..n]) == Some(ECHO_REPLY) {
                    return Ok::<_, std::io::Error>(start.elapsed());
                }
            }
        };
        match tokio::time::timeout(timeout, wait).await {
            Ok(Ok(rtt)) => Ok(Some(rtt)),
            Ok(Err(e)) => Err(e),
            Err(_) => Ok(None),
        }
    }

    fn socket() -> std::io::Result<UdpSocket> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::ICMPV4))?;
        s.set_nonblocking(true)?;
        // An ICMP datagram socket works through the UDP socket API.
        UdpSocket::from_std(std::net::UdpSocket::from(s))
    }

    /// An ICMP echo request with an 8-byte payload.
    pub fn echo_request(id: u16, seq: u16) -> Vec<u8> {
        let mut p = vec![ECHO_REQUEST, 0, 0, 0];
        p.extend_from_slice(&id.to_be_bytes());
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(b"opnterm!");
        let sum = checksum(&p);
        p[2..4].copy_from_slice(&sum.to_be_bytes());
        p
    }

    /// The ICMP type of a received datagram, skipping an IPv4 header if the
    /// system included one.
    pub fn icmp_type(pkt: &[u8]) -> Option<u8> {
        let first = *pkt.first()?;
        let icmp = if first >> 4 == 4 {
            let ihl = usize::from(first & 0x0f) * 4;
            pkt.get(ihl..)?
        } else {
            pkt
        };
        icmp.first().copied()
    }

    /// The TTL in a received datagram's IPv4 header, when the system included
    /// one (macOS does; Linux hands over the ICMP message only).
    pub fn ip_ttl(pkt: &[u8]) -> Option<u8> {
        let first = *pkt.first()?;
        if first >> 4 != 4 || usize::from(first & 0x0f) * 4 < 20 {
            return None;
        }
        pkt.get(8).copied().filter(|t| *t > 0)
    }

    /// The Internet checksum (RFC 1071).
    pub fn checksum(data: &[u8]) -> u16 {
        let mut sum: u32 = data
            .chunks(2)
            .map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])))
            .sum();
        while sum > 0xffff {
            sum = (sum & 0xffff) + (sum >> 16);
        }
        !(sum as u16)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Dropping a sweep that is waiting for replies ends its receive loop.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_dropped_sweep_leaves_no_task() {
            if !matches!(
                ping_once(Ipv4Addr::LOCALHOST, 1, Duration::from_millis(500)).await,
                Ok(Some(_))
            ) {
                eprintln!("skipped: no ping on this machine");
                return;
            }
            let handle = tokio::runtime::Handle::current();
            let before = handle.metrics().num_alive_tasks();
            let task = tokio::spawn(sweep(
                vec![Ipv4Addr::LOCALHOST],
                Duration::from_millis(1),
                Duration::from_secs(30),
                Arc::default(),
            ));
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(handle.metrics().num_alive_tasks() > before);
            task.abort();
            let _ = task.await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(handle.metrics().num_alive_tasks(), before);
        }

        #[test]
        fn request_checksum_verifies() {
            let p = echo_request(0x1234, 7);
            assert_eq!(p[0], ECHO_REQUEST);
            assert_eq!(&p[4..8], &[0x12, 0x34, 0, 7]);
            // A packet with its checksum filled in sums to zero.
            assert_eq!(checksum(&p), 0);
        }

        #[test]
        fn type_with_and_without_ip_header() {
            let icmp = [ECHO_REPLY, 0, 0, 0];
            assert_eq!(icmp_type(&icmp), Some(ECHO_REPLY));
            let mut ip = vec![0x45u8; 1];
            ip.extend_from_slice(&[0u8; 19]);
            ip.extend_from_slice(&icmp);
            assert_eq!(icmp_type(&ip), Some(ECHO_REPLY));
            assert_eq!(icmp_type(&[]), None);
            assert_eq!(icmp_type(&[0x45, 0, 0]), None);
        }

        #[test]
        fn ttl_only_with_an_ip_header() {
            let mut ip = vec![0x45u8, 0, 0, 84, 0, 0, 0, 0, 63, 1];
            ip.extend_from_slice(&[0u8; 10]);
            ip.extend_from_slice(&[ECHO_REPLY, 0, 0, 0]);
            assert_eq!(ip_ttl(&ip), Some(63));
            assert_eq!(ip_ttl(&[ECHO_REPLY, 0, 0, 0]), None);
            assert_eq!(ip_ttl(&[0x45, 0, 0]), None);
            assert_eq!(ip_ttl(&[0x41, 0, 0, 0, 0, 0, 0, 0, 64]), None);
        }
    }
}
