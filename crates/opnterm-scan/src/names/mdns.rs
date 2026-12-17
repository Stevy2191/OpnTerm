// SPDX-License-Identifier: GPL-3.0-or-later
//! Bonjour / mDNS (RFC 6762, 6763): browses the services devices advertise
//! and asks each device for the name of its address, which gives names
//! such as "Sean's iPhone" or "HP LaserJet M404" and the service types
//! (`_airplay._tcp`, `_ipp._tcp`) that device-type detection uses later.
//!
//! Queries go from an ephemeral port, so devices answer straight back by
//! unicast ("legacy unicast", RFC 6762 §6.7) and nothing is bound to
//! 5353. Messages are built and parsed with `hickory-proto`; what a reply
//! says is credited only to the address that sent it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::Ipv4Addr;

use hickory_proto::op::{Message, MessageType, OpCode, Query, ResponseCode};
use hickory_proto::rr::{Name, RData, Record, RecordType};
use tokio::time::Instant;

use super::{
    Finding, MAX_PACKETS, MAX_SERVICES, NameSource, RESEND_AFTER, Tx, WINDOW, clean_name, recv_one,
    send_each, udp_socket,
};

pub const PORT: u16 = 5353;
pub const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// The DNS-SD name that lists every service type on the network.
pub const SERVICES: &str = "_services._dns-sd._udp.local.";
/// Service types browsed even when no device lists them. They are declared
/// in the macOS app's `NSBonjourServices` too.
pub const BROWSED: &[&str] = &[
    "_airplay._tcp",
    "_raop._tcp",
    "_companion-link._tcp",
    "_device-info._tcp",
    "_googlecast._tcp",
    "_spotify-connect._tcp",
    "_hap._tcp",
    "_homekit._tcp",
    "_ipp._tcp",
    "_ipps._tcp",
    "_printer._tcp",
    "_pdl-datastream._tcp",
    "_scanner._tcp",
    "_uscan._tcp",
    "_smb._tcp",
    "_afpovertcp._tcp",
    "_nfs._tcp",
    "_ssh._tcp",
    "_sftp-ssh._tcp",
    "_rfb._tcp",
    "_workstation._tcp",
    "_http._tcp",
];
/// Service types browsed per scan, at most (those listed by devices
/// included).
const MAX_TYPES: usize = 64;
/// Questions per query packet.
const QUESTIONS_PER_PACKET: usize = 12;
/// Records read per reply.
const MAX_RECORDS: usize = 256;
/// Items kept per reply list.
const MAX_ITEMS: usize = 64;

/// What one reply says about the device that sent it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    /// Service types it lists (`_ipp._tcp`), from `_services._dns-sd._udp`.
    pub service_types: Vec<String>,
    /// Its service instances: (type, instance name).
    pub instances: Vec<(String, String)>,
    /// Its host names (`Seans-iPhone.local`), from SRV records, address
    /// records for its own address, and the reverse lookup of it.
    pub hosts: Vec<String>,
    /// Friendly names from TXT records (`fn=` of a Chromecast): (type, name).
    pub friendly: Vec<(String, String)>,
    /// Models it announces in TXT records: `model=` of `_device-info`
    /// and `_airplay` (`MacBookPro18,3`, `AppleTV11,1`), `am=` of `_raop`.
    pub models: Vec<String>,
    /// OS versions it announces in TXT records, best first by kind:
    /// (0, `osvers=` of `_airplay`, as given: `15.1`) and (1, `osxvers=`
    /// of `_device-info`, a Darwin major turned into a macOS version:
    /// `24` is `15`).
    pub os_versions: Vec<(u8, String)>,
    /// MAC addresses it announces in TXT records (#54), unicast only.
    pub macs: Vec<(crate::MacAddr, crate::MacSource)>,
}

/// The macOS version of a Darwin major version (`osxvers=24` is macOS
/// 15). `None` for one that is not a number or older than Mac OS X 10.1.
pub fn macos_version(darwin: &str) -> Option<String> {
    let d: u32 = darwin.trim().parse().ok()?;
    Some(match d {
        // macOS 26 (2025) follows macOS 15 on Darwin 25.
        25..=99 => (d + 1).to_string(),
        20..=24 => (d - 9).to_string(),
        5..=19 => format!("10.{}", d - 4),
        _ => return None,
    })
}

/// An OS version as announced (`15.1`): digits and dots only, at most 16
/// characters.
fn os_version(v: &[u8]) -> Option<String> {
    let ok = !v.is_empty()
        && v.len() <= 16
        && v[0].is_ascii_digit()
        && v.iter().all(|b| b.is_ascii_digit() || *b == b'.');
    ok.then(|| label(v))
}

/// The TXT key that holds the model in a service type's records.
fn model_key(service: &str) -> Option<&'static [u8]> {
    match service {
        "_device-info._tcp" | "_airplay._tcp" => Some(b"model="),
        "_raop._tcp" => Some(b"am="),
        _ => None,
    }
}

/// The reverse lookup name of an address: `4.1.168.192.in-addr.arpa.`.
pub fn reverse_name(a: Ipv4Addr) -> String {
    let [x, y, z, w] = a.octets();
    format!("{w}.{z}.{y}.{x}.in-addr.arpa.")
}

/// A query packet asking for the PTR records of `names` (fully qualified).
pub fn query(names: &[String]) -> Option<Vec<u8>> {
    let mut m = Message::new(0, MessageType::Query, OpCode::Query);
    for n in names {
        m.add_query(Query::query(Name::from_ascii(n).ok()?, RecordType::PTR));
    }
    m.to_vec().ok()
}

fn queries(names: &[String]) -> Vec<Vec<u8>> {
    names
        .chunks(QUESTIONS_PER_PACKET)
        .filter_map(query)
        .collect()
}

fn label(l: &[u8]) -> String {
    String::from_utf8_lossy(l).into_owned()
}

/// `_ipp._tcp` for a name `_ipp._tcp.local.`.
fn service_type(n: &Name) -> Option<String> {
    let l: Vec<&[u8]> = n.iter().collect();
    service_type_of(&l)
}

fn service_type_of(l: &[&[u8]]) -> Option<String> {
    match l {
        [t, proto, local]
            if t.first() == Some(&b'_')
                && t.len() > 1
                && t.iter().all(|c| c.is_ascii_graphic())
                && (proto.eq_ignore_ascii_case(b"_tcp") || proto.eq_ignore_ascii_case(b"_udp"))
                && local.eq_ignore_ascii_case(b"local") =>
        {
            Some(format!("{}.{}", label(t), label(proto)).to_ascii_lowercase())
        }
        _ => None,
    }
}

/// (type, instance) for a name `HP LaserJet._ipp._tcp.local.`.
fn instance(n: &Name) -> Option<(String, String)> {
    let l: Vec<&[u8]> = n.iter().collect();
    let (first, rest) = l.split_first()?;
    let t = service_type_of(rest)?;
    Some((t, label(first)))
}

fn host_name(n: &Name) -> Option<String> {
    let s = n.to_utf8();
    (n.num_labels() >= 1 && s.len() <= 255).then_some(s)
}

fn push<T: PartialEq>(v: &mut Vec<T>, x: T) {
    if v.len() < MAX_ITEMS && !v.contains(&x) {
        v.push(x);
    }
}

/// Reads a reply from `from`. Records about other addresses are ignored.
pub fn parse_reply(b: &[u8], from: Ipv4Addr) -> Option<Reply> {
    let m = Message::from_vec(b).ok()?;
    if m.metadata.message_type != MessageType::Response
        || m.metadata.op_code != OpCode::Query
        || m.metadata.response_code != ResponseCode::NoError
    {
        return None;
    }
    let services = Name::from_ascii(SERVICES).ok()?;
    let reverse = Name::from_ascii(reverse_name(from)).ok()?;
    let mut r = Reply::default();
    let records: Vec<&Record> = m
        .answers
        .iter()
        .chain(&m.additionals)
        .take(MAX_RECORDS)
        .collect();
    // A Bonjour sleep proxy answers for the sleeping devices it stands in
    // for. When a reply carries addresses other than the sender's, a
    // service instance is credited to the sender only if its SRV target's
    // address in the same reply is the sender's own.
    let foreign = records
        .iter()
        .any(|rec| matches!(&rec.data, RData::A(a) if a.0 != from));
    let own_host = |target: &Name| {
        records
            .iter()
            .any(|rec| matches!(&rec.data, RData::A(a) if a.0 == from) && rec.name == *target)
    };
    let srv_target = |inst: &Name| {
        records.iter().find_map(|rec| match &rec.data {
            RData::SRV(srv) if rec.name == *inst => Some(&srv.target),
            _ => None,
        })
    };
    let ours = |inst: &Name| !foreign || srv_target(inst).is_some_and(own_host);
    for rec in records.iter().copied() {
        match &rec.data {
            RData::PTR(p) if rec.name == services => {
                if let Some(t) = service_type(&p.0) {
                    push(&mut r.service_types, t);
                }
            }
            RData::PTR(p) if rec.name == reverse => {
                if let Some(h) = host_name(&p.0) {
                    push(&mut r.hosts, h);
                }
            }
            RData::PTR(p) => {
                if let (Some(t), Some((it, name))) = (service_type(&rec.name), instance(&p.0))
                    && t == it
                    && ours(&p.0)
                {
                    push(&mut r.instances, (t, name));
                }
            }
            RData::SRV(s) => {
                if instance(&rec.name).is_some()
                    && (!foreign || own_host(&s.target))
                    && let Some(h) = host_name(&s.target)
                {
                    push(&mut r.hosts, h);
                }
            }
            RData::A(a) if a.0 == from => {
                if let Some(h) = host_name(&rec.name) {
                    push(&mut r.hosts, h);
                }
            }
            RData::TXT(txt) => {
                let Some((t, _)) = instance(&rec.name) else {
                    continue;
                };
                if !ours(&rec.name) {
                    continue;
                }
                let model = model_key(&t);
                for s in txt.txt_data.iter().take(64) {
                    if t == "_googlecast._tcp"
                        && let Some(v) = s.strip_prefix(b"fn=")
                    {
                        push(&mut r.friendly, (t.clone(), label(v)));
                    }
                    if let Some(v) = model.and_then(|k| s.strip_prefix(k))
                        && !v.is_empty()
                    {
                        push(&mut r.models, label(v));
                    }
                    if let Some((m, src)) = txt_mac(&t, s) {
                        push(&mut r.macs, (m, src));
                    }
                    if t == "_airplay._tcp"
                        && let Some(v) = s.strip_prefix(b"osvers=").and_then(os_version)
                    {
                        push(&mut r.os_versions, (0, v));
                    }
                    if t == "_device-info._tcp"
                        && let Some(v) = s
                            .strip_prefix(b"osxvers=")
                            .and_then(|v| macos_version(&String::from_utf8_lossy(v)))
                    {
                        push(&mut r.os_versions, (1, v));
                    }
                }
            }
            _ => {}
        }
    }
    let empty = r == Reply::default();
    (!empty).then_some(r)
}

/// The MAC in one TXT string of a service type, with how far to trust it:
/// `macaddress=`/`mac=` of any service, AirPlay's `deviceid=` and
/// `_device-info`'s `id=`; a HomeKit (`_hap`) `id=` is the lowest trust.
/// Only a single device's address.
fn txt_mac(service: &str, s: &[u8]) -> Option<(crate::MacAddr, crate::MacSource)> {
    use crate::MacSource::{HomeKit, Mdns};
    let (key, v) = {
        let i = s.iter().position(|b| *b == b'=')?;
        (s[..i].to_ascii_lowercase(), &s[i + 1..])
    };
    let source = match (key.as_slice(), service) {
        (b"macaddress" | b"mac", _) => Mdns,
        (b"deviceid", "_airplay._tcp") => Mdns,
        (b"id", "_device-info._tcp") => Mdns,
        (b"id", "_hap._tcp") => HomeKit,
        _ => return None,
    };
    let v = std::str::from_utf8(v).ok()?;
    super::ssdp::parse_mac(v).map(|m| (m, source))
}

/// How good an instance name of a service type is as a device name,
/// lower first: Apple's own device names, then media, printers, homes,
/// file sharing and the rest.
fn rank(service: &str) -> u8 {
    match service {
        "_companion-link._tcp" | "_device-info._tcp" => 0,
        "_airplay._tcp" => 1,
        "_raop._tcp" => 3,
        "_ipp._tcp"
        | "_ipps._tcp"
        | "_printer._tcp"
        | "_pdl-datastream._tcp"
        | "_uscan._tcp"
        | "_scanner._tcp" => 4,
        "_hap._tcp" | "_homekit._tcp" | "_spotify-connect._tcp" => 5,
        "_smb._tcp" | "_afpovertcp._tcp" | "_nfs._tcp" => 6,
        "_workstation._tcp" => 7,
        "_ssh._tcp" | "_sftp-ssh._tcp" | "_rfb._tcp" => 8,
        // A Chromecast's instance is an id; its TXT `fn=` is the name.
        "_googlecast._tcp" => 12,
        _ => 9,
    }
}

/// An instance name without the decorations some services add: RAOP's
/// `0123456789AB@` prefix, and a workstation's ` [aa:bb:cc:dd:ee:ff]`.
fn instance_name(service: &str, name: &str) -> String {
    let mut n = name;
    if service == "_raop._tcp"
        && let Some((pre, rest)) = n.split_once('@')
        && pre.len() == 12
        && pre.bytes().all(|b| b.is_ascii_hexdigit())
    {
        n = rest;
    }
    if service == "_workstation._tcp"
        && let Some(i) = n.rfind(" [")
        && n.ends_with(']')
    {
        n = &n[..i];
    }
    n.to_string()
}

/// Everything heard from one device.
#[derive(Default)]
struct Heard {
    types: BTreeSet<String>,
    /// (rank, name), in the order heard.
    names: Vec<(u8, String)>,
    /// Its host names (`nas.local.`), for matching saved hosts.
    hosts: Vec<String>,
    /// Types already asked of this device by unicast.
    asked: HashSet<String>,
    /// The model it announces (`MacBookPro18,3`), the first heard.
    model: Option<String>,
    /// The OS version it announces, the best kind heard: (kind, version).
    os_version: Option<(u8, String)>,
    /// The best MAC announced (see [`crate::MacSource`]).
    mac: Option<(crate::MacAddr, crate::MacSource)>,
}

impl Heard {
    /// Adds a reply; returns whether anything new was learned.
    fn add(&mut self, r: &Reply) -> bool {
        let mut changed = false;
        let mut name = |rank: u8, n: &str| {
            if let Some(n) = clean_name(n)
                && self.names.len() < 32
                && !self.names.iter().any(|(_, m)| m.eq_ignore_ascii_case(&n))
            {
                self.names.push((rank, n));
                changed = true;
            }
        };
        for (t, n) in &r.friendly {
            name(rank(t).min(2), n);
        }
        for (t, n) in &r.instances {
            name(rank(t), &instance_name(t, n));
        }
        for h in &r.hosts {
            name(20, h);
        }
        for h in &r.hosts {
            if self.hosts.len() < 4 && !self.hosts.iter().any(|m| m.eq_ignore_ascii_case(h)) {
                self.hosts.push(h.clone());
                changed = true;
            }
        }
        let types = r
            .service_types
            .iter()
            .chain(r.instances.iter().map(|(t, _)| t));
        for t in types {
            if self.types.len() < MAX_SERVICES && self.types.insert(t.clone()) {
                changed = true;
            }
        }
        if self.model.is_none()
            && let Some(m) = r.models.first()
        {
            self.model = Some(m.clone());
            changed = true;
        }
        if let Some(v) = r.os_versions.iter().min_by_key(|(k, _)| *k)
            && self.os_version.as_ref().is_none_or(|(k, _)| v.0 < *k)
        {
            self.os_version = Some(v.clone());
            changed = true;
        }
        for (m, src) in &r.macs {
            if self.mac.is_none_or(|(_, s)| *src < s) {
                self.mac = Some((*m, *src));
                changed = true;
            }
        }
        changed
    }

    fn findings(&self) -> Vec<Finding> {
        let mut names = self.names.clone();
        names.sort_by_key(|(r, _)| *r);
        vec![
            Finding::Names(
                NameSource::Mdns,
                names.into_iter().map(|(_, n)| n).collect(),
            ),
            Finding::Services(self.types.iter().cloned().collect()),
            Finding::HostNames(self.hosts.clone()),
        ]
        .into_iter()
        .chain(self.model.clone().map(Finding::Model))
        .chain(self.os_version.clone().map(|(_, v)| Finding::OsVersion(v)))
        .chain(self.mac.map(|(m, s)| Finding::Mac(m, s)))
        .collect()
    }
}

/// Browses and asks each address for its name.
pub(crate) async fn lookup(
    addrs: &[Ipv4Addr],
    known: &HashSet<Ipv4Addr>,
    multicast_if: Option<Ipv4Addr>,
    tx: &Tx,
) {
    let Ok(sock) = udp_socket(multicast_if, 255) else {
        return;
    };
    let fqdn = |t: &str| format!("{t}.local.");
    let mut asked: HashSet<String> = BROWSED.iter().map(|t| t.to_string()).collect();
    let browse: Vec<String> = std::iter::once(SERVICES.to_string())
        .chain(BROWSED.iter().map(|t| fqdn(t)))
        .collect();
    let browse = queries(&browse);
    let send_multicast = |packets: Vec<Vec<u8>>| {
        let sock = &sock;
        async move {
            if multicast_if.is_some() {
                for p in packets {
                    let _ = sock.send_to(&p, (GROUP, PORT)).await;
                }
            }
        }
    };
    // Each device is also asked directly for the name of its address and
    // its service types, which reaches devices on a routed subnet too.
    let direct = |a: Ipv4Addr| query(&[reverse_name(a), SERVICES.to_string()]);
    let send_direct = |targets: Vec<Ipv4Addr>| {
        let sock = &sock;
        async move {
            for (i, a) in targets.into_iter().enumerate() {
                if let Some(p) = direct(a) {
                    send_each(sock, &p, &[a], PORT).await;
                }
                if i % 16 == 15 {
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
            }
        }
    };

    let start = Instant::now();
    send_multicast(browse.clone()).await;
    send_direct(addrs.to_vec()).await;
    let mut heard: HashMap<Ipv4Addr, Heard> = HashMap::new();
    let mut buf = vec![0u8; 9000];
    let mut packets = 0;
    for (round, until) in [start + RESEND_AFTER, start + WINDOW]
        .into_iter()
        .enumerate()
    {
        if round == 1 {
            send_multicast(browse.clone()).await;
            let quiet = addrs
                .iter()
                .copied()
                .filter(|a| !heard.contains_key(a))
                .collect();
            send_direct(quiet).await;
        }
        while let Some((n, from)) = recv_one(&sock, &mut buf, until).await {
            packets += 1;
            if packets > MAX_PACKETS {
                return;
            }
            if !known.contains(&from) {
                continue;
            }
            let Some(reply) = parse_reply(&buf[..n], from) else {
                continue;
            };
            let h = heard.entry(from).or_default();
            // Browse the types this device lists: on the network when new,
            // and of the device itself.
            let mut new = Vec::new();
            let mut mine = Vec::new();
            for t in &reply.service_types {
                if asked.len() < MAX_TYPES && asked.insert(t.clone()) {
                    new.push(fqdn(t));
                }
                if h.asked.len() < MAX_SERVICES && h.asked.insert(t.clone()) {
                    mine.push(fqdn(t));
                }
            }
            let changed = h.add(&reply);
            let found = changed.then(|| h.findings());
            for p in queries(&mine) {
                let _ = sock.send_to(&p, (from, PORT)).await;
            }
            send_multicast(queries(&new)).await;
            for f in found.into_iter().flatten() {
                let _ = tx.send((from, f)).await;
            }
        }
    }
}
