// SPDX-License-Identifier: GPL-3.0-or-later
//! SNMPv2c (UDP 161): one GET for `sysName.0` and `sysDescr.0`, for
//! switches, printers and UPSes. Off unless the user turns it on for a
//! scan, with the community string they give (it is never logged).
//!
//! The BER encoder writes only this one request; the decoder accepts only
//! definite lengths of at most two bytes and single-byte tags, checks
//! every length against what is left, and is fuzz-tested.

use std::collections::HashSet;
use std::net::Ipv4Addr;

use super::{Finding, NameSource, Tx, ask_and_listen, request_id, udp_socket};

pub const PORT: u16 = 161;
pub const SYS_DESCR: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 1, 0];
pub const SYS_NAME: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 5, 0];
/// The longest community string sent.
pub const MAX_COMMUNITY: usize = 255;

const INTEGER: u8 = 0x02;
const OCTET_STRING: u8 = 0x04;
const NULL: u8 = 0x05;
const OID: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
const GET_REQUEST: u8 = 0xa0;
const GET_RESPONSE: u8 = 0xa2;
/// SNMP version field for v2c.
const V2C: i64 = 1;

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let n = content.len();
    if n < 0x80 {
        out.push(n as u8);
    } else if n <= 0xff {
        out.extend_from_slice(&[0x81, n as u8]);
    } else {
        // Requests stay far below 64 KiB (the community is capped).
        let n = n.min(0xffff) as u16;
        out.push(0x82);
        out.extend_from_slice(&n.to_be_bytes());
    }
    out.extend_from_slice(content);
    out
}

fn int(v: i64) -> Vec<u8> {
    let b = v.to_be_bytes();
    // The shortest two's complement form.
    let mut i = 0;
    while i < 7 && ((b[i] == 0 && b[i + 1] & 0x80 == 0) || (b[i] == 0xff && b[i + 1] & 0x80 != 0)) {
        i += 1;
    }
    tlv(INTEGER, &b[i..])
}

fn oid(arcs: &[u32]) -> Vec<u8> {
    let mut c = Vec::new();
    if let [a, b, rest @ ..] = arcs {
        c.push((a * 40 + b) as u8);
        for &x in rest {
            let mut tmp = [0u8; 5];
            let mut n = 0;
            let mut v = x;
            loop {
                tmp[n] = (v & 0x7f) as u8;
                n += 1;
                v >>= 7;
                if v == 0 {
                    break;
                }
            }
            for k in (0..n).rev() {
                c.push(tmp[k] | if k > 0 { 0x80 } else { 0 });
            }
        }
    }
    tlv(OID, &c)
}

/// A GET request for `sysName.0` and `sysDescr.0`.
pub fn get_request(community: &[u8], request_id: i32) -> Vec<u8> {
    let community = &community[..community.len().min(MAX_COMMUNITY)];
    let mut binds = Vec::new();
    for o in [SYS_NAME, SYS_DESCR] {
        binds.extend(tlv(SEQUENCE, &[oid(o), tlv(NULL, &[])].concat()));
    }
    let pdu = tlv(
        GET_REQUEST,
        &[
            int(request_id as i64),
            int(0),
            int(0),
            tlv(SEQUENCE, &binds),
        ]
        .concat(),
    );
    tlv(
        SEQUENCE,
        &[int(V2C), tlv(OCTET_STRING, community), pdu].concat(),
    )
}

/// Reads BER elements from a slice.
struct Ber<'a>(&'a [u8]);

impl<'a> Ber<'a> {
    /// The next element's tag and content.
    fn next(&mut self) -> Option<(u8, &'a [u8])> {
        let (&tag, rest) = self.0.split_first()?;
        if tag & 0x1f == 0x1f {
            return None;
        }
        let (&l0, rest) = rest.split_first()?;
        let (len, rest) = if l0 < 0x80 {
            (l0 as usize, rest)
        } else {
            let n = (l0 & 0x7f) as usize;
            if n == 0 || n > 2 {
                return None;
            }
            let lb = rest.get(..n)?;
            let len = lb.iter().fold(0usize, |a, &x| (a << 8) | x as usize);
            (len, &rest[n..])
        };
        let content = rest.get(..len)?;
        self.0 = &rest[len..];
        Some((tag, content))
    }

    fn expect(&mut self, tag: u8) -> Option<&'a [u8]> {
        match self.next()? {
            (t, c) if t == tag => Some(c),
            _ => None,
        }
    }

    fn int(&mut self) -> Option<i64> {
        let c = self.expect(INTEGER)?;
        if c.is_empty() || c.len() > 8 {
            return None;
        }
        let first = if c[0] & 0x80 != 0 { -1i64 } else { 0 };
        Some(c.iter().fold(first, |a, &x| (a << 8) | x as i64))
    }
}

/// An OID's arcs; `None` when malformed or longer than 32 arcs.
fn decode_oid(c: &[u8]) -> Option<Vec<u32>> {
    let (&first, rest) = c.split_first()?;
    let mut arcs = vec![u32::from(first / 40).min(2), 0];
    arcs[1] = u32::from(first) - arcs[0] * 40;
    let mut v: u32 = 0;
    let mut bytes = 0;
    for &b in rest {
        if bytes == 0 && b == 0x80 {
            return None;
        }
        v = v.checked_mul(128)?.checked_add(u32::from(b & 0x7f))?;
        bytes += 1;
        if bytes > 5 {
            return None;
        }
        if b & 0x80 == 0 {
            if arcs.len() >= 32 {
                return None;
            }
            arcs.push(v);
            v = 0;
            bytes = 0;
        }
    }
    (bytes == 0).then_some(arcs)
}

/// What a reply says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SysInfo {
    pub sys_name: Option<String>,
    pub sys_descr: Option<String>,
}

/// Parses a GET response; it must answer `request_id` without an error.
pub fn parse_response(b: &[u8], request_id: i32) -> Option<SysInfo> {
    let mut msg = Ber(Ber(b).expect(SEQUENCE)?);
    if msg.int()? != V2C {
        return None;
    }
    msg.expect(OCTET_STRING)?;
    let mut pdu = Ber(msg.expect(GET_RESPONSE)?);
    if pdu.int()? != request_id as i64 || pdu.int()? != 0 {
        return None;
    }
    pdu.int()?;
    let mut binds = Ber(pdu.expect(SEQUENCE)?);
    let mut info = SysInfo::default();
    for _ in 0..16 {
        let Some(bind) = binds.expect(SEQUENCE) else {
            break;
        };
        let mut bind = Ber(bind);
        let o = decode_oid(bind.expect(OID)?)?;
        // Anything but a string (noSuchObject and the like) is skipped.
        let Some((OCTET_STRING, value)) = bind.next() else {
            continue;
        };
        let text = String::from_utf8_lossy(value).into_owned();
        if o == SYS_NAME {
            info.sys_name = Some(text);
        } else if o == SYS_DESCR {
            info.sys_descr = Some(text);
        }
    }
    (info != SysInfo::default()).then_some(info)
}

/// Asks each address for `sysName` and `sysDescr`.
pub(crate) async fn lookup(
    addrs: &[Ipv4Addr],
    known: &HashSet<Ipv4Addr>,
    community: &str,
    tx: &Tx,
) {
    let Ok(sock) = udp_socket(None, 1) else {
        return;
    };
    let id = request_id() as i32;
    let packet = get_request(community.as_bytes(), id);
    ask_and_listen(&sock, &packet, addrs, known, PORT, tx, |b| {
        let info = parse_response(b, id)?;
        let mut out = Vec::new();
        if let Some(n) = info.sys_name {
            out.push(Finding::Names(NameSource::Snmp, vec![n]));
        }
        if let Some(d) = info.sys_descr {
            out.push(Finding::SysDescr(d));
        }
        Some(out)
    })
    .await;
}
