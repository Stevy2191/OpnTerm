// SPDX-License-Identifier: GPL-3.0-or-later
//! Banners that tell what a device is, read from the devices the scan
//! found, on their own address, for the device-type guess:
//!
//! - **SSH**: the version line an SSH server sends first
//!   (`SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13`). It is read on the port
//!   probe's own connection, sending nothing, at most [`MAX_SSH_BANNER`]
//!   bytes within [`BANNER_WAIT`], stopping at the first complete line, on
//!   port 22 and open ports above 1024 not known to wait for the client
//!   ([`wants_banner`]), so tarpits on well-known ports cannot slow a scan.
//! - **HTTP**: the `Server` header, the page `<title>` and a Basic-auth
//!   realm from `GET /` on open ports 80 and 8080 (plain HTTP only; HTTPS
//!   pages are not read). One request per port, no redirects followed, at
//!   most [`MAX_HTTP`] bytes within [`HTTP_TIMEOUT`] (what came by then is
//!   still read), a few at a time, all within [`HTTP_STAGE`].
//!
//! Everything read is untrusted: the parsers are bounded and fuzz-tested,
//! text is cleaned ([`clean_text`]) and nothing is logged.

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::names::{Finding, Tx, clean_text};

/// The most bytes read for an SSH banner (RFC 4253 caps the line at 255).
pub const MAX_SSH_BANNER: usize = 255;
/// How long the port probe waits for a server to speak first.
pub const BANNER_WAIT: Duration = Duration::from_millis(600);
/// The most bytes read of an HTTP response, head and body.
pub const MAX_HTTP: usize = 32 * 1024;
/// The largest HTTP response head looked at.
const MAX_HEAD: usize = 8 * 1024;
/// How long one HTTP request may take, connection included.
pub const HTTP_TIMEOUT: Duration = Duration::from_millis(2500);
/// How long the whole HTTP stage of a scan may take.
pub const HTTP_STAGE: Duration = Duration::from_secs(10);
/// HTTP requests at once.
const HTTP_AT_ONCE: usize = 8;
/// The longest `Server` header, title or realm kept, in characters.
pub const MAX_HTTP_TEXT: usize = 128;
/// Ports asked for a web page: plain HTTP only.
pub const HTTP_PORTS: [u16; 2] = [80, 8080];

/// Ports whose servers wait for the client to speak (web, TLS, RDP, SMB,
/// printers and the like): no banner is waited for there.
pub fn waits_for_client(port: u16) -> bool {
    matches!(
        port,
        53 | 80
            | 81
            | 88
            | 111
            | 135
            | 139
            | 389
            | 443
            | 444
            | 445
            | 515
            | 548
            | 554
            | 631
            | 1433
            | 1521
            | 1883
            | 1900
            | 2049
            | 3000
            | 3128
            | 3306
            | 3389
            | 5000
            | 5001
            | 5060
            | 5432
            | 5900
            | 5985
            | 6379
            | 7000
            | 5357
            | 7070
            | 8000
            | 8006
            | 8008
            | 8009
            | 8080
            | 8081
            | 8123
            | 8443
            | 8883
            | 8888
            | 9000
            | 9090
            | 9100
            | 10000
            | 32400
            | 62078
    )
}

/// Whether the port probe waits for a banner on this open port: port 22,
/// and ports above 1024 not known to wait for the client.
pub fn wants_banner(port: u16) -> bool {
    port == 22 || (port > 1024 && !waits_for_client(port))
}

/// The SSH version line in what a server sent first: the first line that
/// starts with `SSH-` (servers may send other lines before it), cleaned,
/// at most [`MAX_SSH_BANNER`] characters. `None` when there is none.
pub fn parse_ssh_banner(b: &[u8]) -> Option<String> {
    let b = &b[..b.len().min(MAX_SSH_BANNER)];
    let mut rest = b;
    while !rest.is_empty() {
        let end = rest.iter().position(|&c| c == b'\n');
        let line = &rest[..end.unwrap_or(rest.len())];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.starts_with(b"SSH-") {
            // Printable ASCII only, as RFC 4253 asks.
            let text: String = line
                .iter()
                .map(|&c| {
                    if c.is_ascii_graphic() || c == b' ' {
                        c as char
                    } else {
                        ' '
                    }
                })
                .collect();
            return clean_text(&text, MAX_SSH_BANNER).filter(|t| t.len() > 4);
        }
        match end {
            Some(e) => rest = &rest[e + 1..],
            None => break,
        }
    }
    None
}

/// Reads what the server sends first on `stream`, sending nothing: at
/// most [`MAX_SSH_BANNER`] bytes, until the first line ends or `wait`
/// passes. The SSH version line, if that is what came.
pub async fn read_ssh_banner(stream: &mut TcpStream, wait: Duration) -> Option<String> {
    let mut buf = [0u8; MAX_SSH_BANNER];
    let mut n = 0;
    let read = async {
        while n < buf.len() {
            match stream.read(&mut buf[n..]).await {
                Ok(0) | Err(_) => break,
                Ok(k) => {
                    n += k;
                    // A complete first line, SSH or not: no need to wait.
                    if buf[..n].contains(&b'\n') {
                        break;
                    }
                }
            }
        }
    };
    let _ = tokio::time::timeout(wait, read).await;
    parse_ssh_banner(&buf[..n])
}

/// What a device's web server says about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpInfo {
    pub port: u16,
    /// The `Server` header (`lighttpd`, `App-webs/`).
    pub server: Option<String>,
    /// The page's `<title>`, from a `200` response only.
    pub title: Option<String>,
    /// The realm of a Basic or Digest login (`TP-LINK Wireless Router`).
    pub realm: Option<String>,
}

impl HttpInfo {
    pub fn is_empty(&self) -> bool {
        self.server.is_none() && self.title.is_none() && self.realm.is_none()
    }
}

/// Reads the `Server` header, the realm of a login and, for a `200`, the
/// page title from an HTTP response (possibly cut short at [`MAX_HTTP`]).
/// Redirects are not followed: their `Server` header is still read.
/// `None` when it is not an HTTP response or says nothing useful.
pub fn parse_http(resp: &[u8], port: u16) -> Option<HttpInfo> {
    let resp = &resp[..resp.len().min(MAX_HTTP)];
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Response::new(&mut headers);
    let head = match r.parse(resp) {
        Ok(httparse::Status::Complete(n)) if n <= MAX_HEAD => n,
        _ => return None,
    };
    let header = |name: &str| {
        r.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| String::from_utf8_lossy(h.value).into_owned())
    };
    let server = header("server").and_then(|s| clean_text(&s, MAX_HTTP_TEXT));
    let realm = header("www-authenticate").and_then(|v| realm_of(&v));
    let title = if r.code == Some(200) {
        let body = &resp[head..];
        let chunked =
            header("transfer-encoding").is_some_and(|v| v.trim().eq_ignore_ascii_case("chunked"));
        let dechunked = if chunked {
            crate::names::ssdp::dechunk(body)
        } else {
            None
        };
        html_title(dechunked.as_deref().unwrap_or(body))
    } else {
        None
    };
    let info = HttpInfo {
        port,
        server,
        title,
        realm,
    };
    (!info.is_empty()).then_some(info)
}

/// The realm of a `WWW-Authenticate` value: `Basic realm="NAS"` → `NAS`.
fn realm_of(v: &str) -> Option<String> {
    let lower = v.to_ascii_lowercase();
    let i = lower.find("realm=")? + 6;
    let rest = &v[i..];
    let value = match rest.strip_prefix('"') {
        Some(q) => &q[..q.find('"').unwrap_or(q.len())],
        None => &rest[..rest.find([',', ' ']).unwrap_or(rest.len())],
    };
    clean_text(value, MAX_HTTP_TEXT)
}

/// The text of the first `<title>` in an HTML page: any byte encoding
/// (invalid UTF-8 becomes U+FFFD), the common character references
/// decoded, cleaned, at most [`MAX_HTTP_TEXT`] characters.
pub fn html_title(body: &[u8]) -> Option<String> {
    let body = &body[..body.len().min(MAX_HTTP)];
    let mut from = 0;
    loop {
        let start = from + find_ci(&body[from..], b"<title")?;
        let after = &body[start + 6..];
        // `<title>` or `<title lang="en">`; not `<titles>` or `<titlebar>`,
        // after which the search goes on.
        if !matches!(after.first(), Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            from = start + 6;
            continue;
        }
        let open_end = after.iter().position(|&c| c == b'>')? + 1;
        let text = &after[open_end..];
        let end = find_ci(text, b"</title").unwrap_or(text.len().min(1024));
        let raw = String::from_utf8_lossy(&text[..end.min(4096)]);
        let decoded = decode_entities(&raw);
        return clean_text(&decoded, MAX_HTTP_TEXT).filter(|t| t != "\u{fffd}");
    }
}

/// The first place `needle` (lower-case ASCII) occurs in `hay`, ignoring
/// ASCII case.
fn find_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| {
        hay[i..i + needle.len()]
            .iter()
            .zip(needle)
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

/// Decodes `&amp;` `&lt;` `&gt;` `&quot;` `&apos;` `&#39;` `&nbsp;` and
/// numeric references; anything else is left as written.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.char_indices().take(12).find(|(_, c)| *c == ';');
        let Some((end, _)) = end else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16)
                .ok()
                .and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `GET /` from `addr` over plain HTTP/1.0, with the address as `Host`,
/// within [`HTTP_TIMEOUT`], reading at most [`MAX_HTTP`] bytes. Reading
/// stops when the server closes, when the body reaches its
/// `Content-Length`, or when the time is up; what came is read either way.
pub async fn fetch_http(addr: SocketAddrV4) -> Option<HttpInfo> {
    let deadline = tokio::time::Instant::now() + HTTP_TIMEOUT;
    let mut s = tokio::time::timeout_at(deadline, TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;
    let host = if addr.port() == 80 {
        addr.ip().to_string()
    } else {
        addr.to_string()
    };
    let req = format!(
        "GET / HTTP/1.0\r\nHost: {host}\r\nUser-Agent: OpnTerm\r\n\
         Accept: text/html\r\nConnection: close\r\n\r\n"
    );
    tokio::time::timeout_at(deadline, s.write_all(req.as_bytes()))
        .await
        .ok()?
        .ok()?;
    let mut buf = Vec::with_capacity(8 * 1024);
    let mut chunk = [0u8; 4096];
    // The response's full length, once its head says so.
    let mut full: Option<usize> = None;
    while buf.len() < MAX_HTTP {
        match tokio::time::timeout_at(deadline, s.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => buf.extend_from_slice(&chunk[..n.min(MAX_HTTP - buf.len())]),
            _ => break,
        }
        if full.is_none() {
            full = complete_length(&buf);
        }
        if full.is_some_and(|f| buf.len() >= f) {
            break;
        }
    }
    parse_http(&buf, addr.port())
}

/// The length of the whole response once its head is in and gives a
/// `Content-Length`.
fn complete_length(resp: &[u8]) -> Option<usize> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Response::new(&mut headers);
    let head = match r.parse(resp) {
        Ok(httparse::Status::Complete(n)) => n,
        _ => return None,
    };
    let len = r
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-length"))?;
    let len: usize = std::str::from_utf8(len.value).ok()?.trim().parse().ok()?;
    Some(head.saturating_add(len))
}

/// Asks each `(address, port)` for its web page, a few at a time; only
/// addresses in `known` (the devices found) are asked.
pub(crate) async fn http_lookup(
    targets: &[(Ipv4Addr, u16)],
    known: &Arc<HashSet<Ipv4Addr>>,
    tx: &Tx,
) {
    let sem = Arc::new(Semaphore::new(HTTP_AT_ONCE));
    let mut set = JoinSet::new();
    for &(addr, port) in targets {
        if !known.contains(&addr) || !HTTP_PORTS.contains(&port) {
            continue;
        }
        let sem = sem.clone();
        set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            (addr, fetch_http(SocketAddrV4::new(addr, port)).await)
        });
    }
    while let Some(r) = set.join_next().await {
        if let Ok((addr, Some(info))) = r {
            let _ = tx.send((addr, Finding::Http(info))).await;
        }
    }
}
