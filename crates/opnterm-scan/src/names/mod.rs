// SPDX-License-Identifier: GPL-3.0-or-later
//! Device names, asked of the devices themselves, all at once with short
//! timeouts, after the sweep and only for the devices it found:
//!
//! - **Bonjour / mDNS** ([`mdns`]): reverse lookups and service browsing,
//!   which also give the services each device advertises.
//! - **NetBIOS** ([`netbios`]): node status, for Windows PCs and Samba.
//! - **SSDP / UPnP** ([`ssdp`]): M-SEARCH, then the description XML from
//!   the device that answered.
//! - **SNMP** ([`snmp`]): `sysName` and `sysDescr`, only when the user
//!   turned it on for the scan.
//! - **Reverse DNS**, as before.
//!
//! Every reply is untrusted: the parsers are bounded and fuzz-tested, names
//! are cleaned ([`clean_name`]) and nothing from a device is logged.

pub mod mdns;
pub mod netbios;
pub mod snmp;
pub mod ssdp;

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::Device;

/// The longest name kept, in characters.
pub const MAX_NAME_CHARS: usize = 64;
/// Names kept per source and device.
const MAX_NAMES_PER_SOURCE: usize = 8;
/// Service types kept per device.
pub const MAX_SERVICES: usize = 32;
/// Longest `sysDescr` kept, in characters.
pub const MAX_DESCR_CHARS: usize = 255;

/// How long the UDP protocols listen for answers.
const WINDOW: Duration = Duration::from_millis(2500);
/// When the UDP protocols ask again those that have not answered.
const RESEND_AFTER: Duration = Duration::from_millis(900);
/// Datagrams handled per protocol and scan, at most.
const MAX_PACKETS: usize = 8192;

/// Where a name came from. The order is the priority [`best_name`] uses:
/// a name a device gives itself on purpose (Bonjour, UPnP) before a
/// computer name (NetBIOS) or an administrator's label (SNMP, DNS).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NameSource {
    Mdns,
    Upnp,
    Windows,
    NetBios,
    Snmp,
    Dns,
}

impl NameSource {
    /// For the dialog: "Bonjour", "UPnP", "Windows", "NetBIOS", "SNMP", "DNS".
    pub fn label(self) -> &'static str {
        match self {
            NameSource::Mdns => "Bonjour",
            NameSource::Upnp => "UPnP",
            NameSource::Windows => "Windows",
            NameSource::NetBios => "NetBIOS",
            NameSource::Snmp => "SNMP",
            NameSource::Dns => "DNS",
        }
    }
}

/// What a device's UPnP description says about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpnpInfo {
    pub friendly_name: Option<String>,
    pub manufacturer: Option<String>,
    pub model_name: Option<String>,
    pub model_number: Option<String>,
    /// `urn:schemas-upnp-org:device:MediaRenderer:1`.
    pub device_type: Option<String>,
    /// The `<macAddress>` some devices publish (#54), when it reads as a
    /// single device's MAC.
    pub mac: Option<crate::MacAddr>,
    /// The `<serialNumber>` when it is itself a MAC (12 hex digits, with
    /// or without separators): some devices use it so.
    pub serial_mac: Option<crate::MacAddr>,
}

impl UpnpInfo {
    /// "HP LaserJet M404 (M404dn)": the model name, with the number when
    /// the name does not already hold it.
    pub fn model(&self) -> Option<String> {
        match (&self.model_name, &self.model_number) {
            (Some(n), Some(num)) if !n.contains(num.as_str()) => Some(format!("{n} {num}")),
            (Some(n), _) => Some(n.clone()),
            (None, Some(num)) => Some(num.clone()),
            (None, None) => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == UpnpInfo::default()
    }
}

/// Characters that are never kept: control characters, every format
/// character (Unicode category Cf: bidi controls, zero-width characters,
/// soft hyphen, tags), the combining grapheme joiner and the Hangul
/// fillers, all of which can make a name look like another or look blank.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            // Category Cf.
            '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
            // Combining grapheme joiner, Hangul fillers.
            | '\u{034F}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{3164}'
            | '\u{FFA0}')
}

/// Text from a device, made safe to show: hidden characters removed, runs
/// of whitespace collapsed to one space, trimmed, and cut to `max`
/// characters. `None` when nothing is left.
pub fn clean_text(raw: &str, max: usize) -> Option<String> {
    let mut out = String::new();
    let mut chars = 0;
    let mut space = false;
    for c in raw.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if hidden(c) {
            continue;
        }
        if space {
            if chars + 1 >= max {
                break;
            }
            out.push(' ');
            chars += 1;
            space = false;
        }
        if chars >= max {
            break;
        }
        out.push(c);
        chars += 1;
    }
    (!out.is_empty()).then_some(out)
}

/// A device name, cleaned for the list: as [`clean_text`] with
/// [`MAX_NAME_CHARS`], without a trailing `.` or `.local`. Addresses
/// ("192.168.1.4") are not names.
pub fn clean_name(raw: &str) -> Option<String> {
    // Long input is cut first, so a hostile name costs little.
    let raw = match raw.char_indices().nth(1024) {
        Some((i, _)) => &raw[..i],
        None => raw,
    };
    let mut s = clean_text(raw, 1024)?;
    loop {
        let before = s.len();
        while s.ends_with('.') {
            s.pop();
        }
        if let Some(i) = s.len().checked_sub(6)
            && s.is_char_boundary(i)
            && s[i..].eq_ignore_ascii_case(".local")
        {
            s.truncate(i);
        }
        if s.len() == before {
            break;
        }
    }
    let s = clean_text(&s, MAX_NAME_CHARS)?;
    if s.parse::<IpAddr>().is_ok() || s.eq_ignore_ascii_case("local") {
        return None;
    }
    Some(s)
}

/// The name to show for a device: the first name from the best source
/// (see [`NameSource`]). A name the user gives a device comes before all
/// of these; the Discovery tab applies it (`opnterm_state::device_kind`).
pub fn best_name(names: &[(NameSource, String)]) -> Option<&str> {
    names
        .iter()
        .min_by_key(|(s, _)| *s)
        .map(|(_, n)| n.as_str())
}

/// One thing learned about a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// Its names from one source, best first; they replace those it had
    /// from that source.
    Names(NameSource, Vec<String>),
    /// mDNS service types it advertises (`_ipp._tcp`), added to those it
    /// had.
    Services(Vec<String>),
    Upnp(UpnpInfo),
    /// Its NetBIOS workgroup or domain.
    Workgroup(String),
    /// Its SNMP `sysDescr`.
    SysDescr(String),
    /// Its Bonjour host names (`nas.local.`), which replace those it had.
    HostNames(Vec<String>),
    /// What its web server on one port says; replaces what that port said.
    Http(crate::banner::HttpInfo),
    /// The model it announces over Bonjour (`MacBookPro18,3`).
    Model(String),
    /// The OS version it announces over Bonjour (`15.1`, #55).
    OsVersion(String),
    /// Its MAC address and where it came from (#54); a better source
    /// replaces a worse one, and only a single device's address is kept.
    Mac(crate::MacAddr, crate::MacSource),
    /// Its SNMP says it forwards traffic (`ipForwarding` is 1).
    Forwards,
    /// What its Windows file-sharing port said; its computer name is also
    /// a name from [`NameSource::Windows`].
    Smb(crate::smb::SmbInfo),
    /// How long it has been running, in seconds (SNMP).
    Uptime(u64),
}

/// Applies a finding to `d`. Returns whether anything changed.
pub fn apply(d: &mut Device, f: Finding) -> bool {
    match f {
        Finding::Names(source, raw) => {
            let mut names: Vec<String> = Vec::new();
            for n in raw.iter().filter_map(|n| clean_name(n)) {
                if names.len() < MAX_NAMES_PER_SOURCE
                    && !names.iter().any(|m| m.eq_ignore_ascii_case(&n))
                {
                    names.push(n);
                }
            }
            let old: Vec<&String> = d
                .names
                .iter()
                .filter(|(s, _)| *s == source)
                .map(|(_, n)| n)
                .collect();
            if old.len() == names.len() && old.iter().zip(&names).all(|(a, b)| *a == b) {
                return false;
            }
            d.names.retain(|(s, _)| *s != source);
            d.names.extend(names.into_iter().map(|n| (source, n)));
            d.names.sort_by_key(|(s, _)| *s);
            true
        }
        Finding::Services(services) => {
            let mut changed = false;
            for s in services {
                let ok = !s.is_empty()
                    && s.len() <= 80
                    && s.bytes().all(|b| b.is_ascii_graphic())
                    && s.starts_with('_');
                if ok && d.services.len() < MAX_SERVICES && !d.services.contains(&s) {
                    d.services.push(s);
                    changed = true;
                }
            }
            d.services.sort();
            changed
        }
        Finding::Upnp(info) => {
            if d.upnp.is_some() || info.is_empty() {
                return false;
            }
            if let Some(n) = &info.friendly_name {
                apply(d, Finding::Names(NameSource::Upnp, vec![n.clone()]));
            }
            d.upnp = Some(info);
            true
        }
        Finding::Workgroup(w) => {
            let w = clean_text(&w, MAX_NAME_CHARS);
            let changed = w.is_some() && d.workgroup != w;
            if changed {
                d.workgroup = w;
            }
            changed
        }
        Finding::HostNames(raw) => {
            let mut hosts: Vec<String> = Vec::new();
            for h in raw.iter().filter_map(|h| clean_name(h)) {
                if hosts.len() < 4 && !hosts.iter().any(|m| m.eq_ignore_ascii_case(&h)) {
                    hosts.push(h);
                }
            }
            let changed = d.mdns_hosts != hosts;
            d.mdns_hosts = hosts;
            changed
        }
        Finding::Http(info) => {
            if info.is_empty() || d.http.contains(&info) {
                return false;
            }
            d.http.retain(|h| h.port != info.port);
            if d.http.len() >= crate::banner::HTTP_PORTS.len() {
                return false;
            }
            d.http.push(info);
            d.http.sort_by_key(|h| h.port);
            true
        }
        Finding::Model(m) => {
            let m = clean_text(&m, MAX_NAME_CHARS);
            let changed = m.is_some() && d.model != m;
            if changed {
                d.model = m;
            }
            changed
        }
        Finding::OsVersion(v) => {
            let v = clean_text(&v, 16);
            let changed = v.is_some() && d.os_version != v;
            if changed {
                d.os_version = v;
            }
            changed
        }
        Finding::SysDescr(s) => {
            let s = clean_text(&s, MAX_DESCR_CHARS);
            let changed = s.is_some() && d.sys_descr != s;
            if changed {
                d.sys_descr = s;
            }
            changed
        }
        Finding::Uptime(s) => d.uptime_s.replace(s) != Some(s),
        Finding::Forwards => !std::mem::replace(&mut d.forwards, true),
        Finding::Smb(info) => {
            if info == crate::smb::SmbInfo::default() || d.smb.as_ref() == Some(&info) {
                return false;
            }
            if let Some(n) = &info.computer {
                apply(d, Finding::Names(NameSource::Windows, vec![n.clone()]));
            }
            d.smb = Some(info);
            true
        }
        Finding::Mac(mac, source) => {
            if !mac.is_unicast() {
                return false;
            }
            // A MAC without a source came from the neighbour table.
            let had = d
                .mac
                .map(|_| d.mac_source.unwrap_or(crate::MacSource::Neighbour));
            if had.is_some_and(|h| h <= source) {
                return false;
            }
            d.mac = Some(mac);
            d.mac_source = Some(source);
            d.vendor = crate::vendor_of(mac);
            true
        }
    }
}

/// What to ask, and of whom.
pub(crate) struct Plan {
    /// The devices found: only these are asked, and only their answers are
    /// kept.
    pub addrs: Vec<Ipv4Addr>,
    /// This machine's address on the scanned subnet, when it is directly
    /// attached: multicast queries (Bonjour, SSDP) go out there. A routed
    /// subnet gets unicast queries only.
    pub multicast_if: Option<Ipv4Addr>,
    pub dns: bool,
    /// SNMP community, when SNMP is on.
    pub snmp: Option<String>,
    /// Open web ports to read a page from (see [`crate::banner`]).
    pub http: Vec<(Ipv4Addr, u16)>,
    /// Routers to read the ARP table of over SNMP, besides the devices
    /// found that route (this computer's gateways, for a routed subnet).
    pub routers: Vec<Ipv4Addr>,
}

pub(crate) type Tx = mpsc::Sender<(Ipv4Addr, Finding)>;

/// Asks every source at once; findings go to `tx` as they come in.
pub(crate) async fn lookup(plan: Plan, tx: Tx) {
    let known: Arc<HashSet<Ipv4Addr>> = Arc::new(plan.addrs.iter().copied().collect());
    let addrs = &plan.addrs;
    let snmp = async {
        if let Some(c) = &plan.snmp {
            let seen = std::sync::atomic::AtomicBool::new(false);
            snmp::lookup(addrs, &known, c, &plan.routers, snmp::PORT, &seen, &tx).await;
        }
    };
    let dns = async {
        if plan.dns {
            dns_lookup(addrs, &tx).await;
        }
    };
    tokio::join!(
        dns,
        mdns::lookup(addrs, &known, plan.multicast_if, &tx),
        netbios::lookup(addrs, &known, &tx),
        ssdp::lookup(addrs, &known, plan.multicast_if, &tx),
        snmp,
        async {
            // A stage that runs long (slow or tarpit servers) is cut off.
            let _ = tokio::time::timeout(
                crate::banner::HTTP_STAGE,
                crate::banner::http_lookup(&plan.http, &known, &tx),
            )
            .await;
        },
    );
}

/// Blocking reverse lookups running at once, across all scans. A slot is
/// held until the system resolver returns, even after a lookup's 2 s wait
/// or the scan has ended, so stuck lookups cannot pile up threads.
static DNS_SLOTS: Semaphore = Semaphore::const_new(32);

/// Reverse DNS for each address, a few at a time, each waited for 2 s.
///
/// Cancelling the scan drops the tasks still waiting for a slot, so no
/// new lookups start; `getnameinfo` itself cannot be interrupted, so
/// lookups already running finish (up to the resolver's own timeout) on
/// their threads, at most [`DNS_SLOTS`] of them.
async fn dns_lookup(addrs: &[Ipv4Addr], tx: &Tx) {
    let mut set = JoinSet::new();
    for &addr in addrs {
        set.spawn(async move {
            let permit = DNS_SLOTS.acquire().await.ok();
            let lookup = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                dns_lookup::lookup_addr(&IpAddr::V4(addr)).ok()
            });
            let name = tokio::time::timeout(Duration::from_secs(2), lookup)
                .await
                .ok()
                .and_then(|r| r.ok())
                .flatten();
            (addr, name)
        });
    }
    while let Some(r) = set.join_next().await {
        if let Ok((addr, Some(name))) = r {
            let _ = tx
                .send((addr, Finding::Names(NameSource::Dns, vec![name])))
                .await;
        }
    }
}

/// A UDP socket on an ephemeral port (no admin rights, and no clash with
/// the system's own mDNS responder), sending multicast from `multicast_if`.
pub(crate) fn udp_socket(multicast_if: Option<Ipv4Addr>, ttl: u32) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)).into())?;
    if let Some(i) = multicast_if {
        s.set_multicast_if_v4(&i)?;
        s.set_multicast_ttl_v4(ttl)?;
        s.set_multicast_loop_v4(false)?;
    }
    UdpSocket::from_std(s.into())
}

/// Sends `packet` to `port` on each address, pausing briefly every few
/// packets to stay gentle on the network. Errors (no route, a full
/// buffer) skip that address.
pub(crate) async fn send_each(sock: &UdpSocket, packet: &[u8], addrs: &[Ipv4Addr], port: u16) {
    for (i, a) in addrs.iter().enumerate() {
        let _ = sock.send_to(packet, (*a, port)).await;
        if i % 16 == 15 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

/// Receives one datagram before `until`. `None` at the deadline, or when
/// the socket keeps failing.
pub(crate) async fn recv_one(
    sock: &UdpSocket,
    buf: &mut [u8],
    until: Instant,
) -> Option<(usize, Ipv4Addr)> {
    for _ in 0..64 {
        match tokio::time::timeout_at(until, sock.recv_from(buf)).await {
            Err(_) => return None,
            Ok(Ok((n, SocketAddr::V4(from)))) => return Some((n, *from.ip())),
            // IPv6 cannot arrive on this socket; errors (an ICMP refusal
            // on some systems) are skipped.
            Ok(_) => {}
        }
    }
    None
}

/// The request id for a scan's queries: different each scan, so stray
/// answers to an earlier one are ignored.
pub(crate) fn request_id() -> u32 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (t.subsec_nanos() ^ (t.as_secs() as u32).rotate_left(13)) & 0x7fff_ffff
}

/// How a UDP protocol listens: asks every device, waits, asks again those
/// that have not answered, waits again. `parse` reads each answer from a
/// device in `known`; what it finds goes to `tx`.
pub(crate) async fn ask_and_listen(
    sock: &UdpSocket,
    packet: &[u8],
    addrs: &[Ipv4Addr],
    known: &HashSet<Ipv4Addr>,
    port: u16,
    tx: &Tx,
    parse: impl Fn(&[u8], Ipv4Addr) -> Option<Vec<Finding>>,
) {
    let start = Instant::now();
    send_each(sock, packet, addrs, port).await;
    let mut answered: HashSet<Ipv4Addr> = HashSet::new();
    let mut buf = vec![0u8; 9000];
    let mut packets = 0;
    for (i, until) in [start + RESEND_AFTER, start + WINDOW]
        .into_iter()
        .enumerate()
    {
        if i == 1 {
            let rest: Vec<Ipv4Addr> = addrs
                .iter()
                .copied()
                .filter(|a| !answered.contains(a))
                .collect();
            if rest.is_empty() {
                return;
            }
            send_each(sock, packet, &rest, port).await;
        }
        while let Some((n, from)) = recv_one(sock, &mut buf, until).await {
            packets += 1;
            if packets > MAX_PACKETS {
                return;
            }
            if !known.contains(&from) || answered.contains(&from) {
                continue;
            }
            let Some(found) = parse(&buf[..n], from) else {
                continue;
            };
            answered.insert(from);
            for f in found {
                let _ = tx.send((from, f)).await;
            }
            if answered.len() == addrs.len() {
                return;
            }
        }
    }
}
