// SPDX-License-Identifier: GPL-3.0-or-later
//! SSDP / UPnP: an M-SEARCH (UDP 1900) finds the devices that describe
//! themselves; each answer's `LOCATION` points at an XML description with
//! the device's friendly name, manufacturer and model.
//!
//! The description is fetched only when `LOCATION` is plain HTTP to the
//! address that answered, inside the scan; it is capped in size
//! ([`MAX_DESCRIPTION`]) and time, redirects are not followed, and the XML
//! parser expands no entities but the five predefined ones.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;

use quick_xml::events::Event;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::{
    Finding, MAX_NAME_CHARS, MAX_PACKETS, RESEND_AFTER, Tx, UpnpInfo, WINDOW, clean_name,
    clean_text, recv_one, send_each, udp_socket,
};

pub const PORT: u16 = 1900;
pub const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
/// The largest description read, in bytes.
pub const MAX_DESCRIPTION: usize = 64 * 1024;
/// The largest HTTP response head read, in bytes.
const MAX_HEAD: usize = 8 * 1024;
/// How long one description fetch may take, connection included.
const FETCH_TIMEOUT: Duration = Duration::from_secs(3);
/// Descriptions fetched at once.
const FETCHES: usize = 8;
/// Ports never fetched from, though a device names them: other services
/// (SSH, Telnet, mail, DNS, SNMP, SMB, RDP, VNC and the like) that a
/// hostile answer could aim the request at.
const NOT_HTTP: &[u16] = &[
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
    103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 138, 139, 143, 161, 162, 179, 389,
    427, 445, 465, 512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636,
    989, 990, 993, 995, 1719, 1720, 1723, 2049, 3306, 3389, 3659, 4045, 5060, 5061, 5432, 5900,
    5901, 6000, 6379, 6665, 6666, 6667, 6668, 6669, 6697, 10080, 11211, 27017,
];
/// `LOCATION`s tried per device.
const TRIES: usize = 2;

/// The multicast search for every device and service.
pub const M_SEARCH: &[u8] = b"M-SEARCH * HTTP/1.1\r\n\
HOST: 239.255.255.250:1900\r\n\
MAN: \"ssdp:discover\"\r\n\
MX: 1\r\n\
ST: ssdp:all\r\n\r\n";

/// A unicast search, asked of one device (UPnP 1.1).
fn unicast_search() -> &'static [u8] {
    b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nST: upnp:rootdevice\r\n\r\n"
}

/// The `LOCATION` of an M-SEARCH answer (`HTTP/1.1 200 OK`).
pub fn parse_response(b: &[u8]) -> Option<String> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut r = httparse::Response::new(&mut headers);
    match r.parse(b) {
        Ok(httparse::Status::Complete(_)) | Ok(httparse::Status::Partial) => {}
        Err(_) => return None,
    }
    if r.code != Some(200) {
        return None;
    }
    let loc = r
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("location"))?;
    let loc = std::str::from_utf8(loc.value).ok()?.trim();
    (!loc.is_empty() && loc.len() <= 1024).then(|| loc.to_string())
}

/// Where to fetch a description from: `location` must be `http://` to an
/// IPv4 literal equal to `from` (the address that answered) and in
/// `allowed`, with no user info, no query string and not on a port of a
/// well-known non-HTTP service. Returns the address and the path.
pub fn check_location(
    location: &str,
    from: Ipv4Addr,
    allowed: &HashSet<Ipv4Addr>,
) -> Option<(SocketAddrV4, String)> {
    let loc = location.trim();
    if loc.len() > 1024 || !loc.is_char_boundary(7) || loc.contains('?') {
        return None;
    }
    let (scheme, rest) = loc.split_at(7);
    if !scheme.eq_ignore_ascii_case("http://") {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    if authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok().filter(|p| *p != 0)?),
        None => (authority, 80),
    };
    if NOT_HTTP.contains(&port) {
        return None;
    }
    let ip: Ipv4Addr = host.parse().ok()?;
    if ip != from || !allowed.contains(&ip) {
        return None;
    }
    let path = path.split('#').next().unwrap_or("");
    let path = match path {
        "" => "/".to_string(),
        p if p.starts_with('/') => p.to_string(),
        p => format!("/{p}"),
    };
    if !path.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some((SocketAddrV4::new(ip, port), path))
}

/// The body of an HTTP response: only `200`, so redirects are not
/// followed; `Content-Length` and chunked encoding are honoured; `None`
/// when the head or body is over its cap or the response is cut short.
pub fn http_body(resp: &[u8]) -> Option<Vec<u8>> {
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut r = httparse::Response::new(&mut headers);
    let head = match r.parse(resp) {
        Ok(httparse::Status::Complete(n)) => n,
        _ => return None,
    };
    if head > MAX_HEAD || r.code != Some(200) {
        return None;
    }
    let body = &resp[head..];
    let header = |name: &str| {
        r.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .and_then(|h| std::str::from_utf8(h.value).ok())
            .map(str::trim)
    };
    if header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        return dechunk(body);
    }
    let body = match header("content-length") {
        Some(len) => body.get(..len.parse::<usize>().ok()?)?,
        None => body,
    };
    (body.len() <= MAX_DESCRIPTION).then(|| body.to_vec())
}

/// Undoes chunked transfer encoding, within [`MAX_DESCRIPTION`].
pub fn dechunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for _ in 0..4096 {
        let line_end = b.iter().take(64).position(|&c| c == b'\n')?;
        let line = std::str::from_utf8(&b[..line_end]).ok()?;
        let size = line.split(';').next()?.trim();
        if size.is_empty() || size.len() > 8 {
            return None;
        }
        let size = usize::from_str_radix(size, 16).ok()?;
        b = &b[line_end + 1..];
        if size == 0 {
            return Some(out);
        }
        if out.len() + size > MAX_DESCRIPTION {
            return None;
        }
        out.extend_from_slice(b.get(..size)?);
        b = &b[size..];
        b = b.strip_prefix(b"\r\n").or_else(|| b.strip_prefix(b"\n"))?;
    }
    None
}

/// The fields read from `<root><device>`.
#[derive(Clone, Copy)]
enum Field {
    FriendlyName,
    Manufacturer,
    ModelName,
    ModelNumber,
    DeviceType,
    MacAddress,
    SerialNumber,
}

impl Field {
    fn of(name: &[u8]) -> Option<Field> {
        Some(match name {
            b"friendlyName" => Field::FriendlyName,
            b"manufacturer" => Field::Manufacturer,
            b"modelName" => Field::ModelName,
            b"modelNumber" => Field::ModelNumber,
            b"deviceType" => Field::DeviceType,
            b"macAddress" => Field::MacAddress,
            b"serialNumber" => Field::SerialNumber,
            _ => return None,
        })
    }

    fn slot<'a>(
        self,
        info: &'a mut UpnpInfo,
        mac: &'a mut Option<String>,
        serial: &'a mut Option<String>,
    ) -> &'a mut Option<String> {
        match self {
            Field::FriendlyName => &mut info.friendly_name,
            Field::Manufacturer => &mut info.manufacturer,
            Field::ModelName => &mut info.model_name,
            Field::ModelNumber => &mut info.model_number,
            Field::DeviceType => &mut info.device_type,
            // Read as text, then parsed (see `parse_description`).
            Field::MacAddress => mac,
            Field::SerialNumber => serial,
        }
    }
}

/// Reads the root device's friendly name, manufacturer, model and type
/// from a UPnP description. Only character references and the five
/// predefined entities are expanded: a field with any other entity is
/// dropped, so nothing defined in a DOCTYPE is ever used.
pub fn parse_description(xml: &[u8]) -> Option<UpnpInfo> {
    if xml.len() > MAX_DESCRIPTION {
        return None;
    }
    let text = std::str::from_utf8(xml).ok()?;
    let mut reader = quick_xml::Reader::from_str(text.trim_start_matches('\u{feff}'));
    let mut info = UpnpInfo::default();
    let mut mac: Option<String> = None;
    let mut serial: Option<String> = None;
    let mut path: Vec<Vec<u8>> = Vec::new();
    // The field being read, its text so far, and whether it is usable.
    let mut cur: Option<(Field, String, bool)> = None;
    for _ in 0..20_000 {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                if path.len() >= 32 {
                    break;
                }
                let name = e.local_name().as_ref().to_vec();
                if path.len() == 2
                    && path[0] == b"root"
                    && path[1] == b"device"
                    && let Some(f) = Field::of(&name)
                    && f.slot(&mut info, &mut mac, &mut serial).is_none()
                {
                    cur = Some((f, String::new(), true));
                }
                path.push(name);
            }
            Ok(Event::End(_)) => {
                if path.len() == 3
                    && let Some((f, s, ok)) = cur.take()
                    && ok
                {
                    let max = if matches!(f, Field::DeviceType) {
                        128
                    } else {
                        MAX_NAME_CHARS
                    };
                    let v = if matches!(f, Field::FriendlyName) {
                        clean_name(&s)
                    } else {
                        clean_text(&s, max)
                    };
                    *f.slot(&mut info, &mut mac, &mut serial) = v;
                }
                path.pop();
            }
            Ok(Event::Text(t)) => {
                if let Some((_, s, ok)) = &mut cur {
                    match t.decode() {
                        Ok(v) if s.len() + v.len() <= 1024 => s.push_str(&v),
                        _ => *ok = false,
                    }
                }
            }
            Ok(Event::CData(t)) => {
                if let Some((_, s, ok)) = &mut cur {
                    match t.decode() {
                        Ok(v) if s.len() + v.len() <= 1024 => s.push_str(&v),
                        _ => *ok = false,
                    }
                }
            }
            Ok(Event::GeneralRef(r)) => {
                if let Some((_, s, ok)) = &mut cur {
                    let ch = if r.is_char_ref() {
                        r.resolve_char_ref().ok().flatten().map(String::from)
                    } else {
                        r.decode()
                            .ok()
                            .and_then(|n| quick_xml::escape::resolve_predefined_entity(&n))
                            .map(String::from)
                    };
                    match ch {
                        Some(c) if s.len() < 1024 => s.push_str(&c),
                        _ => *ok = false,
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
    }
    info.mac = mac.as_deref().and_then(parse_mac);
    info.serial_mac = serial.as_deref().and_then(parse_mac);
    (!info.is_empty()).then_some(info)
}

/// A MAC as devices write it: `a4:83:e7:01:02:03`, `A4-83-E7-01-02-03` or
/// `A483E7010203`; only a single device's address.
pub(crate) fn parse_mac(s: &str) -> Option<crate::MacAddr> {
    let s = s.trim();
    let mac = match s.parse::<crate::MacAddr>() {
        Ok(m) => m,
        Err(()) if s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let mut b = [0u8; 6];
            for (i, x) in b.iter_mut().enumerate() {
                *x = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
            }
            crate::MacAddr(b)
        }
        Err(()) => return None,
    };
    mac.is_unicast().then_some(mac)
}

/// Fetches a description: plain HTTP/1.0 (so no keep-alive), within
/// [`FETCH_TIMEOUT`], reading at most the head and body caps.
pub async fn fetch_description(addr: SocketAddrV4, path: String) -> Option<UpnpInfo> {
    let get = async {
        let mut s = TcpStream::connect(addr).await.ok()?;
        let req = format!(
            "GET {path} HTTP/1.0\r\nHost: {addr}\r\nAccept: text/xml, application/xml\r\n\
             Connection: close\r\n\r\n"
        );
        s.write_all(req.as_bytes()).await.ok()?;
        let mut buf = Vec::with_capacity(16 * 1024);
        let mut chunk = [0u8; 8192];
        loop {
            let n = s.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            if buf.len() + n > MAX_HEAD + MAX_DESCRIPTION {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Some(buf)
    };
    let resp = tokio::time::timeout(FETCH_TIMEOUT, get).await.ok()??;
    parse_description(&http_body(&resp)?)
}

/// Searches, then fetches the description of each device that answered.
pub(crate) async fn lookup(
    addrs: &[Ipv4Addr],
    known: &Arc<HashSet<Ipv4Addr>>,
    multicast_if: Option<Ipv4Addr>,
    tx: &Tx,
) {
    // Fetches queue behind each other: stop waiting for them at some point.
    let cap = WINDOW + FETCH_TIMEOUT * 2;
    let _ = tokio::time::timeout(cap, search(addrs, known, multicast_if, tx)).await;
}

async fn search(
    addrs: &[Ipv4Addr],
    known: &Arc<HashSet<Ipv4Addr>>,
    multicast_if: Option<Ipv4Addr>,
    tx: &Tx,
) {
    let Ok(sock) = udp_socket(multicast_if, 2) else {
        return;
    };
    let start = Instant::now();
    let multicast = multicast_if.is_some();
    if multicast {
        let _ = sock.send_to(M_SEARCH, (GROUP, PORT)).await;
    }
    send_each(&sock, unicast_search(), addrs, PORT).await;

    let sem = Arc::new(Semaphore::new(FETCHES));
    let mut fetches: JoinSet<(Ipv4Addr, Option<UpnpInfo>)> = JoinSet::new();
    // Per device: the locations tried, and whether one worked.
    let mut tried: HashMap<Ipv4Addr, (Vec<String>, bool)> = HashMap::new();
    let mut buf = vec![0u8; 9000];
    let mut packets = 0;
    let mut resent = false;
    let end = start + WINDOW;
    loop {
        let listening = packets <= MAX_PACKETS && Instant::now() < end;
        if !listening && fetches.is_empty() {
            break;
        }
        let until = if resent { end } else { start + RESEND_AFTER };
        tokio::select! {
            r = recv_one(&sock, &mut buf, until), if listening => {
                let Some((n, from)) = r else {
                    if !resent {
                        resent = true;
                        if multicast {
                            let _ = sock.send_to(M_SEARCH, (GROUP, PORT)).await;
                        }
                    }
                    continue;
                };
                packets += 1;
                if !known.contains(&from) {
                    continue;
                }
                let Some(loc) = parse_response(&buf[..n]) else {
                    continue;
                };
                let entry = tried.entry(from).or_default();
                if entry.1 || entry.0.len() >= TRIES || entry.0.contains(&loc) {
                    continue;
                }
                let Some((addr, path)) = check_location(&loc, from, known) else {
                    continue;
                };
                entry.0.push(loc);
                let sem = sem.clone();
                fetches.spawn(async move {
                    let _permit = sem.acquire_owned().await.ok();
                    (from, fetch_description(addr, path).await)
                });
            }
            Some(r) = fetches.join_next(), if !fetches.is_empty() => {
                if let Ok((from, Some(info))) = r {
                    tried.entry(from).or_default().1 = true;
                    if let Some(m) = info.mac {
                        let _ = tx.send((from, Finding::Mac(m, crate::MacSource::Upnp))).await;
                    } else if let Some(m) = info.serial_mac {
                        let _ = tx
                            .send((from, Finding::Mac(m, crate::MacSource::UpnpSerial)))
                            .await;
                    }
                    let _ = tx.send((from, Finding::Upnp(info))).await;
                }
            }
            else => break,
        }
    }
}
