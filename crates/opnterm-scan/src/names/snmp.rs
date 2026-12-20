// SPDX-License-Identifier: GPL-3.0-or-later
//! SNMPv2c (UDP 161): one GET for `sysName.0` and `sysDescr.0`, for
//! switches, printers and UPSes. Off unless the user turns it on for a
//! scan, with the community string they give (it is never logged).
//!
//! MAC addresses across routers (#54), from the devices that answered:
//! - each device's own: the interface that has the scanned address
//!   (`ipAdEntIfIndex`, or `ipAddressIfIndex`), then that interface's
//!   `ifPhysAddress`;
//! - the ARP tables of the routers among them (`ipForwarding` is 1) and of
//!   this computer's gateways for a routed subnet: `ipNetToPhysicalPhysAddress`,
//!   or `ipNetToMediaPhysAddress` on older devices. A MAC that answers for
//!   more than a few of the scanned addresses (proxy ARP, a next hop) is
//!   not used.
//!
//! The BER ([`crate::snmp::ber`]) is shared with the switch walks; it is
//! fuzz-tested.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinSet;
use zeroize::Zeroizing;

use super::{Finding, NameSource, Tx, ask_and_listen, request_id, udp_socket};
use crate::snmp::ber::{
    self as ber, Ber, GET_REQUEST, GET_RESPONSE, NULL, OCTET_STRING, OID, SEQUENCE, TIME_TICKS,
    decode_oid, decode_unsigned, int, oid, tlv,
};
use crate::snmp::{Client, Security, Walk};
use crate::{MacAddr, MacSource};

pub const PORT: u16 = 161;
pub const SYS_DESCR: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 1, 0];
pub const SYS_NAME: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 5, 0];
/// `hrSystemUptime.0` (the host's uptime) and `sysUpTime.0` (the SNMP
/// agent's), in hundredths of a second.
pub const HR_SYSTEM_UPTIME: &[u32] = &[1, 3, 6, 1, 2, 1, 25, 1, 1, 0];
pub const SYS_UP_TIME: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 3, 0];
/// The longest community string sent.
pub const MAX_COMMUNITY: usize = 255;
/// `ipAdEntIfIndex`, then the address's four bytes.
pub const IP_AD_ENT_IF_INDEX: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 20, 1, 2];
/// `ipAddressIfIndex`, then `ipv4(1)`, 4 and the address's bytes.
pub const IP_ADDRESS_IF_INDEX: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 34, 1, 3];
/// `ipForwarding.0`: 1 when the device routes.
pub const IP_FORWARDING: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 1, 0];
/// `ifPhysAddress`, then the interface index.
pub const IF_PHYS_ADDRESS: &[u32] = &[1, 3, 6, 1, 2, 1, 2, 2, 1, 6];
/// `ipNetToPhysicalPhysAddress`: index ifIndex, type, length, address.
pub const IP_NET_TO_PHYSICAL: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 35, 1, 4];
/// `ipNetToMediaPhysAddress`: index ifIndex, address.
pub const IP_NET_TO_MEDIA: &[u32] = &[1, 3, 6, 1, 2, 1, 4, 22, 1, 2];
/// Rows read from one router's ARP table, at most.
pub const MAX_ARP_ROWS: usize = 8192;
/// Routers whose ARP table is read in one scan, at most.
pub const MAX_ROUTERS: usize = 4;
/// Devices asked for their own MAC at once.
const MAC_CONCURRENCY: usize = 16;
/// How long the MAC lookups may take in all.
pub const MAC_STAGE: Duration = Duration::from_secs(10);
/// A MAC that answers for more than this many scanned addresses in an ARP
/// table is a proxy or a next hop, not theirs.
const PROXY_ARP_LIMIT: usize = 4;
/// How long one SNMP request waits for its answer.
const MAC_TIMEOUT: Duration = Duration::from_millis(800);

/// SNMP version field for v2c.
const V2C: i64 = 1;

/// A GET request for `sysName.0`, `sysDescr.0` and the two uptimes.
pub fn get_request(community: &[u8], request_id: i32) -> Vec<u8> {
    request(
        community,
        request_id,
        &[SYS_NAME, SYS_DESCR, HR_SYSTEM_UPTIME, SYS_UP_TIME],
    )
}

/// A GET request for `sysName.0` and `sysDescr.0` only: for agents that
/// fail a whole request because one of the uptimes is missing.
pub fn get_request_names(community: &[u8], request_id: i32) -> Vec<u8> {
    request(community, request_id, &[SYS_NAME, SYS_DESCR])
}

fn request(community: &[u8], request_id: i32, oids: &[&[u32]]) -> Vec<u8> {
    let community = &community[..community.len().min(MAX_COMMUNITY)];
    let mut binds = Vec::new();
    for o in oids {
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
    /// How long it has been running, in seconds: `hrSystemUptime`, else
    /// `sysUpTime`.
    pub uptime_s: Option<u64>,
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
    let mut sys_up = None;
    for _ in 0..16 {
        let Some(bind) = binds.expect(SEQUENCE) else {
            break;
        };
        let mut bind = Ber(bind);
        let o = decode_oid(bind.expect(OID)?)?;
        // Anything but a string or a time (noSuchObject and the like) is
        // skipped.
        let Some((tag, value)) = bind.next() else {
            continue;
        };
        if tag == TIME_TICKS {
            let secs = decode_unsigned(value).map(|t| t / 100);
            if o == HR_SYSTEM_UPTIME {
                info.uptime_s = secs;
            } else if o == SYS_UP_TIME {
                sys_up = secs;
            }
            continue;
        }
        if tag != OCTET_STRING {
            continue;
        }
        let text = String::from_utf8_lossy(value).into_owned();
        if o == SYS_NAME {
            info.sys_name = Some(text);
        } else if o == SYS_DESCR {
            info.sys_descr = Some(text);
        }
    }
    info.uptime_s = info.uptime_s.or(sys_up);
    (info != SysInfo::default()).then_some(info)
}

/// Whether `b` is a v2c answer to `request_id` that carries an error status
/// (`noSuchName` and the like): the agent refused the request as a whole.
pub fn is_error_reply(b: &[u8], request_id: i32) -> bool {
    let Some(mut msg) = Ber(b).expect(SEQUENCE).map(Ber) else {
        return false;
    };
    if msg.int() != Some(V2C) || msg.expect(OCTET_STRING).is_none() {
        return false;
    }
    let Some(mut pdu) = msg.expect(GET_RESPONSE).map(Ber) else {
        return false;
    };
    pdu.int() == Some(request_id as i64) && pdu.int().is_some_and(|status| status != 0)
}

/// Asks each address for `sysName` and `sysDescr` (and the uptimes); then
/// asks those that answered, and `routers`, for MAC addresses (see the
/// module docs).
///
/// `port` is where devices listen (161; a test agent's own port).
/// `router_seen` is set as soon as a router (one of `routers`, or a device
/// that forwards) has answered, not when this returns: a caller that cuts
/// the lookup short still learns it.
pub(crate) async fn lookup(
    addrs: &[Ipv4Addr],
    known: &HashSet<Ipv4Addr>,
    community: &str,
    routers: &[Ipv4Addr],
    port: u16,
    router_seen: &AtomicBool,
    tx: &Tx,
) {
    let Ok(sock) = udp_socket(None, 1) else {
        return;
    };
    let id = request_id() as i32;
    let packet = get_request(community.as_bytes(), id);
    // Findings pass through here, to learn which devices answered.
    let (fwd, mut rx) = mpsc::channel::<(Ipv4Addr, Finding)>(64);
    let mut answered: Vec<Ipv4Addr> = Vec::new();
    // Devices that refused the whole request, asked again for less.
    let refused: Mutex<Vec<Ipv4Addr>> = Mutex::default();
    let parse_of = |id: i32| {
        move |b: &[u8]| {
            let info = parse_response(b, id)?;
            let mut out = Vec::new();
            if let Some(n) = info.sys_name {
                out.push(Finding::Names(NameSource::Snmp, vec![n]));
            }
            if let Some(d) = info.sys_descr {
                out.push(Finding::SysDescr(d));
            }
            if let Some(u) = info.uptime_s {
                out.push(Finding::Uptime(u));
            }
            Some(out)
        }
    };
    let ask = async {
        ask_and_listen(&sock, &packet, addrs, known, port, &fwd, |b, from| {
            if is_error_reply(b, id) {
                refused.lock().unwrap_or_else(|e| e.into_inner()).push(from);
            }
            parse_of(id)(b)
        })
        .await;
        // Agents that failed the whole request: only the names.
        let again: Vec<Ipv4Addr> = take_refused(&refused)
            .into_iter()
            .filter(|a| known.contains(a))
            .collect();
        if !again.is_empty() {
            let id = request_id() as i32;
            let packet = get_request_names(community.as_bytes(), id);
            ask_and_listen(&sock, &packet, &again, known, port, &fwd, |b, _| {
                parse_of(id)(b)
            })
            .await;
        }
        drop(fwd);
    };
    let pass = async {
        while let Some((addr, f)) = rx.recv().await {
            if !answered.contains(&addr) {
                answered.push(addr);
                if routers.contains(&addr) {
                    router_seen.store(true, Ordering::Relaxed);
                }
            }
            let _ = tx.send((addr, f)).await;
        }
    };
    tokio::join!(ask, pass);
    if answered.is_empty() && routers.is_empty() {
        return;
    }
    let targets: Vec<(SocketAddr, Ipv4Addr)> = answered
        .iter()
        .map(|a| (SocketAddr::from((*a, port)), *a))
        .collect();
    // Every router is read, whether or not it answered the first question:
    // its table is asked for alongside the devices' own MACs.
    let extra: Vec<SocketAddr> = routers
        .iter()
        .map(|r| SocketAddr::from((*r, port)))
        .collect();
    let _ = tokio::time::timeout(
        MAC_STAGE,
        macs(
            &targets,
            &extra,
            known,
            community,
            MAC_TIMEOUT,
            router_seen,
            tx,
        ),
    )
    .await;
}

fn take_refused(m: &Mutex<Vec<Ipv4Addr>>) -> Vec<Ipv4Addr> {
    std::mem::take(&mut *m.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The MAC lookups: each of `devices` (its SNMP address and the address
/// scanned) for its own MAC, and, at the same time, the ARP tables of
/// `routers`; then the ARP tables of the devices that route. Findings for
/// addresses in `known` go to `tx`. `router_seen` is set as soon as a
/// router has answered. Returns whether any router (one that forwards, or
/// in `routers`) answered.
pub async fn macs(
    devices: &[(SocketAddr, Ipv4Addr)],
    routers: &[SocketAddr],
    known: &HashSet<Ipv4Addr>,
    community: &str,
    timeout: Duration,
    router_seen: &AtomicBool,
    tx: &Tx,
) -> bool {
    let security = || Security::V2c {
        community: Zeroizing::new(community.to_string()),
    };
    let own = async {
        let mut forwarding: Vec<SocketAddr> = Vec::new();
        let mut set = JoinSet::new();
        let mut queue = devices.iter().copied();
        loop {
            while set.len() < MAC_CONCURRENCY
                && let Some((peer, ip)) = queue.next()
            {
                let s = security();
                set.spawn(async move { (peer, ip, own_mac(peer, ip, s, timeout).await) });
            }
            let Some(r) = set.join_next().await else {
                break;
            };
            let Ok((peer, ip, answer)) = r else {
                continue;
            };
            if let Some(m) = answer.mac {
                let _ = tx.send((ip, Finding::Mac(m, MacSource::DeviceSnmp))).await;
            }
            if answer.forwards {
                let _ = tx.send((ip, Finding::Forwards)).await;
                forwarding.push(peer);
            }
        }
        forwarding
    };
    let mut asked: Vec<SocketAddr> = Vec::new();
    let mut answered = false;
    // A router's table is read at once, not after every device's MAC.
    let tables = async {
        let mut done: Vec<SocketAddr> = Vec::new();
        let mut got = false;
        for peer in routers.iter().copied() {
            if done.len() >= MAX_ROUTERS || done.contains(&peer) {
                continue;
            }
            done.push(peer);
            got |= read_table(peer, security(), timeout, known, router_seen, tx).await;
        }
        (done, got)
    };
    let (forwarding, (done, got)) = tokio::join!(own, tables);
    asked.extend(done);
    answered |= got;
    for peer in forwarding {
        if asked.len() >= MAX_ROUTERS || asked.contains(&peer) {
            continue;
        }
        asked.push(peer);
        answered |= read_table(peer, security(), timeout, known, router_seen, tx).await;
    }
    answered
}

/// Reads the ARP table of the router at `peer` and sends what is trusted.
/// Whether it answered.
async fn read_table(
    peer: SocketAddr,
    security: Security,
    timeout: Duration,
    known: &HashSet<Ipv4Addr>,
    router_seen: &AtomicBool,
    tx: &Tx,
) -> bool {
    let Some(rows) = router_arp_answer(peer, security, timeout, Some(router_seen)).await else {
        return false;
    };
    for (ip, m) in trusted(rows, known) {
        let _ = tx.send((ip, Finding::Mac(m, MacSource::RouterArp))).await;
    }
    true
}

/// What a device's SNMP says for the MAC lookups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnMac {
    /// The MAC of the interface that has the scanned address.
    pub mac: Option<MacAddr>,
    /// It routes (`ipForwarding` is 1): its ARP table is worth reading.
    pub forwards: bool,
}

fn index_oid(root: &[u32], tail: &[u32]) -> Vec<u32> {
    [root, tail].concat()
}

/// Asks the device at `peer` which interface has `ip`, that interface's
/// MAC, and whether it routes.
pub async fn own_mac(
    peer: SocketAddr,
    ip: Ipv4Addr,
    security: Security,
    timeout: Duration,
) -> OwnMac {
    let mut out = OwnMac::default();
    let Ok(mut c) = Client::connect(peer, security, timeout).await else {
        return out;
    };
    let o = ip.octets().map(u32::from);
    let by_old = index_oid(IP_AD_ENT_IF_INDEX, &o);
    let by_new = index_oid(IP_ADDRESS_IF_INDEX, &[1, 4, o[0], o[1], o[2], o[3]]);
    let Ok(p) = c
        .request(ber::GET_REQUEST, 0, 0, &[&by_old, &by_new, IP_FORWARDING])
        .await
    else {
        return out;
    };
    let value = |want: &[u32]| {
        p.binds
            .iter()
            .find(|(o, _)| o == want)
            .and_then(|(_, v)| v.as_int())
    };
    out.forwards = value(IP_FORWARDING) == Some(1);
    let Some(index) = value(&by_old)
        .or_else(|| value(&by_new))
        .and_then(|i| u32::try_from(i).ok())
        .filter(|i| *i > 0)
    else {
        return out;
    };
    let phys = index_oid(IF_PHYS_ADDRESS, &[index]);
    if let Ok(p) = c.request(ber::GET_REQUEST, 0, 0, &[&phys]).await {
        out.mac = p
            .binds
            .iter()
            .find(|(o, _)| *o == phys)
            .and_then(|(_, v)| v.as_bytes())
            .and_then(MacAddr::from_slice)
            .filter(MacAddr::is_unicast);
    }
    out
}

/// The router's ARP table at `peer`: `ipNetToPhysicalPhysAddress`, or
/// `ipNetToMediaPhysAddress` when that is empty.
pub async fn router_arp(
    peer: SocketAddr,
    security: Security,
    timeout: Duration,
) -> Vec<(Ipv4Addr, MacAddr)> {
    router_arp_answer(peer, security, timeout, None)
        .await
        .unwrap_or_default()
}

/// [`router_arp`], but `None` when the router gave no answer at all.
/// `seen` is set as soon as it has answered, before the rest is read.
async fn router_arp_answer(
    peer: SocketAddr,
    security: Security,
    timeout: Duration,
    seen: Option<&AtomicBool>,
) -> Option<Vec<(Ipv4Addr, MacAddr)>> {
    let mut c = Client::connect(peer, security, timeout).await.ok()?;
    let mut answered = false;
    for root in [IP_NET_TO_PHYSICAL, IP_NET_TO_MEDIA] {
        if let Ok(w) = c.walk_at_most(root, MAX_ARP_ROWS).await {
            answered = true;
            if let Some(seen) = seen {
                seen.store(true, Ordering::Relaxed);
            }
            let rows = arp_rows(&w);
            if !rows.is_empty() {
                return Some(rows);
            }
        }
    }
    answered.then(Vec::new)
}

/// The IPv4 entries of an ARP table walk (either table), with a single
/// device's MAC.
pub fn arp_rows(w: &Walk) -> Vec<(Ipv4Addr, MacAddr)> {
    let mut out = Vec::new();
    for (o, v) in w {
        let addr = if let Some(i) = o.strip_prefix(IP_NET_TO_PHYSICAL) {
            // ifIndex, ipv4(1), then the address with its length (4), or
            // without it on some agents.
            match i {
                [_, 1, 4, a, b, c, d] | [_, 1, a, b, c, d] => [*a, *b, *c, *d],
                _ => continue,
            }
        } else if let Some(i) = o.strip_prefix(IP_NET_TO_MEDIA) {
            match i {
                [_, a, b, c, d] => [*a, *b, *c, *d],
                _ => continue,
            }
        } else {
            continue;
        };
        let Ok(octets) = addr
            .map(u8::try_from)
            .into_iter()
            .collect::<Result<Vec<u8>, _>>()
        else {
            continue;
        };
        let ip = Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3]);
        if let Some(m) = v
            .as_bytes()
            .and_then(MacAddr::from_slice)
            .filter(MacAddr::is_unicast)
        {
            out.push((ip, m));
        }
    }
    out
}

/// The rows for `known` addresses, without a MAC that answers for more
/// than [`PROXY_ARP_LIMIT`] of them.
pub fn trusted(
    rows: Vec<(Ipv4Addr, MacAddr)>,
    known: &HashSet<Ipv4Addr>,
) -> Vec<(Ipv4Addr, MacAddr)> {
    let mut per_ip: HashMap<Ipv4Addr, MacAddr> = HashMap::new();
    for (ip, m) in rows {
        if known.contains(&ip) {
            per_ip.entry(ip).or_insert(m);
        }
    }
    let mut per_mac: HashMap<MacAddr, usize> = HashMap::new();
    for m in per_ip.values() {
        *per_mac.entry(*m).or_default() += 1;
    }
    let mut out: Vec<(Ipv4Addr, MacAddr)> = per_ip
        .into_iter()
        .filter(|(_, m)| per_mac.get(m).copied().unwrap_or(0) <= PROXY_ARP_LIMIT)
        .collect();
    out.sort();
    out
}
