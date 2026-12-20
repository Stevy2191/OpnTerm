// SPDX-License-Identifier: GPL-3.0-or-later
//! NetBIOS node status (RFC 1002, UDP 137): asks each device for its name
//! table, which gives a Windows PC's or Samba server's computer name and
//! workgroup, and (the unit ID after the names) the MAC address of the
//! adapter that answered, even across a router (#54). The parser is strict
//! and bounded, and fuzz-tested.

use std::collections::HashSet;
use std::net::Ipv4Addr;

use super::{Finding, NameSource, Tx, ask_and_listen, request_id, udp_socket};

pub const PORT: u16 = 137;
/// NBSTAT, the node status record type.
const NBSTAT: u16 = 0x0021;
/// The `G` flag of a name table entry: a group name (the workgroup).
const GROUP: u16 = 0x8000;

/// A node status request for the wildcard name `*`.
pub fn status_query(id: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(50);
    p.extend_from_slice(&id.to_be_bytes());
    // Flags 0 (a query), one question.
    p.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    // "*" then 15 NULs, each byte as two letters ('A' + nibble).
    p.push(32);
    let mut name = [0u8; 16];
    name[0] = b'*';
    for b in name {
        p.push(b'A' + (b >> 4));
        p.push(b'A' + (b & 0x0f));
    }
    p.push(0);
    p.extend_from_slice(&NBSTAT.to_be_bytes());
    p.extend_from_slice(&1u16.to_be_bytes());
    p
}

/// What a node status reply says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeStatus {
    pub name: Option<String>,
    pub workgroup: Option<String>,
    /// The unit ID, when it is a single device's MAC (Samba often sends
    /// zeros).
    pub mac: Option<crate::MacAddr>,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

/// Skips an encoded name at `i`; returns where it ends.
fn skip_name(b: &[u8], mut i: usize) -> Option<usize> {
    for _ in 0..128 {
        let len = *b.get(i)? as usize;
        if len == 0 {
            return Some(i + 1);
        }
        if len & 0xc0 == 0xc0 {
            // A compression pointer ends the name.
            b.get(i + 1)?;
            return Some(i + 2);
        }
        if len > 63 {
            return None;
        }
        i += 1 + len;
    }
    None
}

/// A 15-byte NetBIOS name as text: printable ASCII only, padding trimmed.
fn name_text(raw: &[u8]) -> Option<String> {
    let s: String = raw
        .iter()
        .map(|&c| c as char)
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Parses a node status reply. With `id`, the reply must carry it.
pub fn parse_status(b: &[u8], id: Option<u16>) -> Option<NodeStatus> {
    if let Some(id) = id
        && u16_at(b, 0)? != id
    {
        return None;
    }
    let flags = u16_at(b, 2)?;
    // A response, with no error.
    if flags & 0x8000 == 0 || flags & 0x000f != 0 {
        return None;
    }
    let questions = u16_at(b, 4)?;
    let answers = u16_at(b, 6)?;
    if answers == 0 || questions > 1 {
        return None;
    }
    let mut i = 12;
    for _ in 0..questions {
        i = skip_name(b, i)? + 4;
    }
    i = skip_name(b, i)?;
    if u16_at(b, i)? != NBSTAT || u16_at(b, i + 2)? != 1 {
        return None;
    }
    let rdlen = u16_at(b, i + 8)? as usize;
    let rdata = b.get(i + 10..i + 10 + rdlen)?;
    let (&count, entries) = rdata.split_first()?;
    let mut st = NodeStatus::default();
    let mut server: Option<String> = None;
    for e in entries.as_chunks::<18>().0.iter().take(count as usize) {
        let suffix = e[15];
        let nflags = u16::from_be_bytes([e[16], e[17]]);
        let Some(text) = name_text(&e[..15]) else {
            continue;
        };
        let group = nflags & GROUP != 0;
        match (suffix, group) {
            (0x00, false) if st.name.is_none() => st.name = Some(text),
            (0x20, false) if server.is_none() => server = Some(text),
            (0x00, true) if st.workgroup.is_none() && !text.contains("MSBROWSE") => {
                st.workgroup = Some(text)
            }
            _ => {}
        }
    }
    if st.name.is_none() {
        st.name = server;
    }
    // The statistics follow the names; they start with the unit ID.
    let stats = (count as usize) * 18;
    st.mac = entries
        .get(stats..stats + 6)
        .and_then(crate::MacAddr::from_slice)
        .filter(crate::MacAddr::is_unicast);
    (st.name.is_some() || st.workgroup.is_some()).then_some(st)
}

/// Asks each address for its node status.
pub(crate) async fn lookup(addrs: &[Ipv4Addr], known: &HashSet<Ipv4Addr>, tx: &Tx) {
    let Ok(sock) = udp_socket(None, 1) else {
        return;
    };
    let id = request_id() as u16;
    let packet = status_query(id);
    ask_and_listen(&sock, &packet, addrs, known, PORT, tx, |b, _| {
        let st = parse_status(b, Some(id))?;
        let mut out = Vec::new();
        if let Some(n) = st.name {
            out.push(Finding::Names(NameSource::NetBios, vec![n]));
        }
        if let Some(w) = st.workgroup {
            out.push(Finding::Workgroup(w));
        }
        if let Some(m) = st.mac {
            out.push(Finding::Mac(m, crate::MacSource::NetBios));
        }
        Some(out)
    })
    .await;
}
