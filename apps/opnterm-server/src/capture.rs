// SPDX-License-Identifier: AGPL-3.0-or-later
//! The passive ARP and DHCP capture (`OPNTERM_DISCOVERY_CAPTURE`): the
//! frame parsers the `opnterm-capture` helper uses, and the lines it
//! prints for the server.
//!
//! The helper is the only part of the server that opens a raw socket
//! (`AF_PACKET`, which needs `NET_RAW`); the server starts it and reads
//! one JSON line per sighting from its output. Every frame comes from any
//! device on the network, so every offset is checked and text is cleaned
//! before it leaves the helper. The parsers follow Panopticon's
//! (`panopticon_arp.rs`, `portal-net`'s DHCP parser).

use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

const ETHERTYPE_ARP: u16 = 0x0806;
const ETHERTYPE_IPV4: u16 = 0x0800;
const ETHERTYPE_VLAN: u16 = 0x8100;
const IPPROTO_UDP: u8 = 17;
const DHCP_SERVER_PORT: u16 = 67;
const BOOTREQUEST: u8 = 1;
const MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];
/// DHCP message types a client sends: DISCOVER, REQUEST, INFORM.
const CLIENT_MESSAGES: [u8; 3] = [1, 3, 8];
/// The longest hostname or vendor class kept.
const MAX_TEXT: usize = 64;

/// One line the helper prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Line {
    /// The capture socket is open.
    Ready,
    /// A device said who it is in an ARP request or reply.
    Arp { mac: String, ip: Ipv4Addr },
    /// A device asked for an address.
    Dhcp {
        mac: String,
        /// The address it has or asks for, when it says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ip: Option<Ipv4Addr>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hostname: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vendor: Option<String>,
    },
}

/// `aa:bb:cc:dd:ee:ff`.
pub fn mac_text(m: &[u8]) -> String {
    m.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// A MAC address of one device: not all zeros, not a group address.
fn unicast(m: &[u8]) -> bool {
    m.len() == 6 && m.iter().any(|b| *b != 0) && m[0] & 1 == 0
}

/// Printable ASCII only, trimmed and cut: text a device chose.
pub fn clean_text(raw: &[u8]) -> Option<String> {
    let s: String = raw
        .iter()
        .filter(|b| (0x20..0x7f).contains(*b))
        .map(|b| *b as char)
        .take(MAX_TEXT)
        .collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// The Ethernet payload and its ethertype, through at most one 802.1Q tag.
fn ethernet_payload(frame: &[u8]) -> Option<(u16, &[u8])> {
    let mut ethertype = u16::from_be_bytes([*frame.get(12)?, *frame.get(13)?]);
    let mut offset = 14;
    if ethertype == ETHERTYPE_VLAN {
        ethertype = u16::from_be_bytes([*frame.get(16)?, *frame.get(17)?]);
        offset += 4;
    }
    Some((ethertype, frame.get(offset..)?))
}

/// The sender of an Ethernet and IPv4 ARP request or reply.
pub fn parse_arp(frame: &[u8]) -> Option<Line> {
    let (ethertype, arp) = ethernet_payload(frame)?;
    if ethertype != ETHERTYPE_ARP || arp.len() < 28 {
        return None;
    }
    let htype = u16::from_be_bytes([arp[0], arp[1]]);
    let ptype = u16::from_be_bytes([arp[2], arp[3]]);
    if htype != 1 || ptype != ETHERTYPE_IPV4 || arp[4] != 6 || arp[5] != 4 {
        return None;
    }
    let sha = &arp[8..14];
    let ip = Ipv4Addr::new(arp[14], arp[15], arp[16], arp[17]);
    // A probe (sender 0.0.0.0) says nothing about where the device is.
    if !unicast(sha) || ip.is_unspecified() || ip.is_broadcast() {
        return None;
    }
    Some(Line::Arp {
        mac: mac_text(sha),
        ip,
    })
}

/// The UDP payload and destination port of a whole IPv4 UDP datagram.
fn udp_datagram(frame: &[u8]) -> Option<(u16, &[u8])> {
    let (ethertype, ip) = ethernet_payload(frame)?;
    if ethertype != ETHERTYPE_IPV4 || ip.len() < 20 || ip[0] >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(ip[0] & 0x0f) * 4;
    let fragment = u16::from_be_bytes([ip[6], ip[7]]) & 0x3fff;
    if ihl < 20 || ip[9] != IPPROTO_UDP || fragment != 0 {
        return None;
    }
    let udp = ip.get(ihl..)?;
    if udp.len() < 8 {
        return None;
    }
    Some((u16::from_be_bytes([udp[2], udp[3]]), &udp[8..]))
}

fn ipv4(b: &[u8]) -> Option<Ipv4Addr> {
    let a: [u8; 4] = b.try_into().ok()?;
    Some(Ipv4Addr::from(a)).filter(|ip| !ip.is_unspecified())
}

/// A client's DHCP DISCOVER, REQUEST or INFORM: its MAC (`chaddr`, the
/// client's own even through a relay), the address it has or asks for,
/// its hostname (option 12) and vendor class (option 60).
pub fn parse_dhcp(frame: &[u8]) -> Option<Line> {
    let (dport, b) = udp_datagram(frame)?;
    if dport != DHCP_SERVER_PORT
        || b.len() < 240
        || b[0] != BOOTREQUEST
        || b[1] != 1
        || b[2] != 6
        || b[236..240] != MAGIC_COOKIE
    {
        return None;
    }
    let chaddr = &b[28..34];
    if !unicast(chaddr) {
        return None;
    }
    let (mut kind, mut requested, mut hostname, mut vendor) = (0u8, None, None, None);
    let mut i = 240;
    while i < b.len() {
        let code = b[i];
        if code == 0 {
            i += 1;
            continue;
        }
        if code == 255 {
            break;
        }
        let len = usize::from(*b.get(i + 1)?);
        let value = b.get(i + 2..i + 2 + len)?;
        match code {
            53 if len == 1 => kind = value[0],
            50 => requested = ipv4(value),
            12 => hostname = clean_text(value),
            60 => vendor = clean_text(value),
            _ => {}
        }
        i += 2 + len;
    }
    if !CLIENT_MESSAGES.contains(&kind) {
        return None;
    }
    Some(Line::Dhcp {
        mac: mac_text(chaddr),
        ip: ipv4(&b[12..16]).or(requested),
        hostname,
        vendor,
    })
}

/// What one captured frame says, if anything.
pub fn parse_frame(frame: &[u8]) -> Option<Line> {
    parse_arp(frame).or_else(|| parse_dhcp(frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [0xa4, 0x83, 0xe7, 1, 2, 3];

    fn arp(sender: [u8; 4], vlan: bool) -> Vec<u8> {
        let mut f = vec![0xff; 6];
        f.extend_from_slice(&MAC);
        if vlan {
            f.extend_from_slice(&[0x81, 0x00, 0x00, 0x05]);
        }
        f.extend_from_slice(&[0x08, 0x06]);
        f.extend_from_slice(&[0, 1, 0x08, 0x00, 6, 4, 0, 1]);
        f.extend_from_slice(&MAC);
        f.extend_from_slice(&sender);
        f.extend_from_slice(&[0; 6]);
        f.extend_from_slice(&[192, 168, 1, 1]);
        f
    }

    fn dhcp(options: &[u8]) -> Vec<u8> {
        let mut bootp = vec![0u8; 240];
        bootp[0] = 1;
        bootp[1] = 1;
        bootp[2] = 6;
        bootp[28..34].copy_from_slice(&MAC);
        bootp[236..240].copy_from_slice(&MAGIC_COOKIE);
        bootp.extend_from_slice(options);
        let mut udp = vec![0, 68, 0, 67];
        udp.extend_from_slice(&((8 + bootp.len()) as u16).to_be_bytes());
        udp.extend_from_slice(&[0, 0]);
        udp.extend_from_slice(&bootp);
        let mut ip = vec![
            0x45, 0, 0, 0, 0, 0, 0, 0, 64, 17, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255,
        ];
        ip.extend_from_slice(&udp);
        let mut f = vec![0xff; 6];
        f.extend_from_slice(&MAC);
        f.extend_from_slice(&[0x08, 0x00]);
        f.extend_from_slice(&ip);
        f
    }

    #[test]
    fn arp_senders() {
        let want = Line::Arp {
            mac: "a4:83:e7:01:02:03".into(),
            ip: Ipv4Addr::new(192, 168, 1, 20),
        };
        assert_eq!(
            parse_frame(&arp([192, 168, 1, 20], false)),
            Some(want.clone())
        );
        assert_eq!(parse_frame(&arp([192, 168, 1, 20], true)), Some(want));
        // A probe from 0.0.0.0.
        assert_eq!(parse_frame(&arp([0, 0, 0, 0], false)), None);
    }

    #[test]
    fn a_dhcp_request() {
        let mut o = vec![53, 1, 3, 50, 4, 192, 168, 1, 30];
        o.extend_from_slice(&[12, 7]);
        o.extend_from_slice(b"laptop\x07");
        o.extend_from_slice(&[60, 8]);
        o.extend_from_slice(b"MSFT 5.0");
        o.push(255);
        assert_eq!(
            parse_frame(&dhcp(&o)),
            Some(Line::Dhcp {
                mac: "a4:83:e7:01:02:03".into(),
                ip: Some(Ipv4Addr::new(192, 168, 1, 30)),
                hostname: Some("laptop".into()),
                vendor: Some("MSFT 5.0".into()),
            })
        );
        // An OFFER (2) is the server's, not a client's.
        assert_eq!(parse_frame(&dhcp(&[53, 1, 2, 255])), None);
    }

    #[test]
    fn short_and_strange_frames_are_none() {
        let f = arp([192, 168, 1, 20], false);
        for n in 0..f.len() {
            let _ = parse_frame(&f[..n]);
        }
        let d = dhcp(&[53, 1, 1, 12, 200, b'x']);
        for n in 0..d.len() {
            let _ = parse_frame(&d[..n]);
        }
        assert_eq!(parse_frame(&d), None);
        assert_eq!(parse_frame(&[]), None);
    }

    #[test]
    fn lines_round_trip() {
        for l in [
            Line::Ready,
            Line::Arp {
                mac: "a4:83:e7:01:02:03".into(),
                ip: Ipv4Addr::new(10, 0, 0, 2),
            },
            Line::Dhcp {
                mac: "a4:83:e7:01:02:03".into(),
                ip: None,
                hostname: Some("x".into()),
                vendor: None,
            },
        ] {
            let s = serde_json::to_string(&l).unwrap();
            assert_eq!(serde_json::from_str::<Line>(&s).unwrap(), l);
        }
    }
}
