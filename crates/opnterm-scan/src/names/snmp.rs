// SPDX-License-Identifier: GPL-3.0-or-later
//! SNMPv2c (UDP 161): one GET for `sysName.0` and `sysDescr.0`, for
//! switches, printers and UPSes. Off unless the user turns it on for a
//! scan, with the community string they give (it is never logged).
//!
//! The BER ([`crate::snmp::ber`]) is shared with the switch walks; it is
//! fuzz-tested.

use std::collections::HashSet;
use std::net::Ipv4Addr;

use super::{Finding, NameSource, Tx, ask_and_listen, request_id, udp_socket};
use crate::snmp::ber::{
    Ber, GET_REQUEST, GET_RESPONSE, NULL, OCTET_STRING, OID, SEQUENCE, decode_oid, int, oid, tlv,
};

pub const PORT: u16 = 161;
pub const SYS_DESCR: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 1, 0];
pub const SYS_NAME: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 5, 0];
/// The longest community string sent.
pub const MAX_COMMUNITY: usize = 255;

/// SNMP version field for v2c.
const V2C: i64 = 1;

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
