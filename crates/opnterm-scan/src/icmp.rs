// SPDX-License-Identifier: GPL-3.0-or-later
//! Ping sweep over an unprivileged ICMP datagram socket.
//!
//! macOS hands such sockets the whole IP packet; Linux hands over just the
//! ICMP message (and rewrites the identifier). Replies are therefore matched
//! by their source address and type only.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

const ECHO_REQUEST: u8 = 8;
const ECHO_REPLY: u8 = 0;

/// Pings every address, adding those that reply to `replied`. Returns
/// false when ping is not available here (the socket could not be made).
pub async fn sweep(
    targets: Vec<Ipv4Addr>,
    interval: Duration,
    wait: Duration,
    replied: Arc<Mutex<HashSet<Ipv4Addr>>>,
) -> bool {
    let Ok(sock) = socket() else {
        return false;
    };
    let sock = Arc::new(sock);
    let wanted: HashSet<Ipv4Addr> = targets.iter().copied().collect();
    let rx = {
        let (sock, replied) = (sock.clone(), replied.clone());
        tokio::spawn(async move {
            let mut buf = [0u8; 1500];
            loop {
                let Ok((n, from)) = sock.recv_from(&mut buf).await else {
                    // Keep a persistent error from spinning.
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                };
                if let (IpAddr::V4(ip), Some(ECHO_REPLY)) = (from.ip(), icmp_type(&buf[..n]))
                    && wanted.contains(&ip)
                {
                    replied.lock().unwrap_or_else(|e| e.into_inner()).insert(ip);
                }
            }
        })
    };
    let id = (std::process::id() & 0xffff) as u16;
    for (seq, addr) in targets.iter().enumerate() {
        let pkt = echo_request(id, seq as u16);
        // A send that fails (no route for this address) just gets no reply.
        let _ = sock.send_to(&pkt, SocketAddr::from((*addr, 0))).await;
        tokio::time::sleep(interval).await;
    }
    tokio::time::sleep(wait).await;
    rx.abort();
    true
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
}
