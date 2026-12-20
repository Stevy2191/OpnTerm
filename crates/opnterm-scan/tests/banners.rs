// SPDX-License-Identifier: GPL-3.0-or-later
//! Banners for the device-type guess: the SSH version line and the HTTP
//! `Server` header, title and realm, on recorded and hostile input, with
//! fuzz loops (no panic on 100,000 random and mutated inputs), and read
//! from local servers the way a scan reads them.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use opnterm_scan::banner::*;
use opnterm_scan::names::{Finding, apply};
use opnterm_scan::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A small deterministic random generator for the fuzz loops.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = self.below(max + 1);
        (0..n).map(|_| self.next() as u8).collect()
    }

    /// `seed` with a few bytes changed, cut, inserted or repeated.
    fn mutate(&mut self, seed: &[u8]) -> Vec<u8> {
        let mut v = seed.to_vec();
        for _ in 0..=self.below(4) {
            match self.below(4) {
                0 if !v.is_empty() => {
                    let i = self.below(v.len());
                    v[i] = self.next() as u8;
                }
                1 if !v.is_empty() => {
                    let i = self.below(v.len());
                    v.truncate(i);
                }
                2 => {
                    let i = self.below(v.len() + 1);
                    v.insert(i, self.next() as u8);
                }
                _ if !v.is_empty() => {
                    let i = self.below(v.len());
                    let j = (i + self.below(16)).min(v.len());
                    let piece = v[i..j].to_vec();
                    v.splice(i..i, piece);
                }
                _ => {}
            }
        }
        v
    }
}

/// Runs `f` on 100,000 inputs: half random, half mutated `seeds`.
fn fuzz(seeds: &[&[u8]], max: usize, mut f: impl FnMut(&[u8])) {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for i in 0..100_000 {
        let input = if i % 2 == 0 {
            rng.bytes(max)
        } else {
            let s = seeds[rng.below(seeds.len())];
            rng.mutate(s)
        };
        f(&input);
    }
}

// ---- SSH ----

#[test]
fn ssh_banners() {
    assert_eq!(
        parse_ssh_banner(b"SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5\r\n").as_deref(),
        Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5")
    );
    assert_eq!(
        parse_ssh_banner(b"SSH-2.0-Cisco-1.25\n").as_deref(),
        Some("SSH-2.0-Cisco-1.25")
    );
    assert_eq!(
        parse_ssh_banner(b"SSH-1.99-Cisco-1.25\r\n").as_deref(),
        Some("SSH-1.99-Cisco-1.25")
    );
    // Lines before the version line are allowed (RFC 4253 4.2).
    assert_eq!(
        parse_ssh_banner(b"Welcome!\r\nAuthorised use only\r\nSSH-2.0-dropbear_2022.83\r\n")
            .as_deref(),
        Some("SSH-2.0-dropbear_2022.83")
    );
    // Cut short, without its line end: still read.
    assert_eq!(
        parse_ssh_banner(b"SSH-2.0-ROSSSH").as_deref(),
        Some("SSH-2.0-ROSSSH")
    );
    // Not SSH.
    assert_eq!(parse_ssh_banner(b"220 ftp.example.com FTP ready\r\n"), None);
    assert_eq!(parse_ssh_banner(b"HTTP/1.1 400 Bad Request\r\n"), None);
    assert_eq!(parse_ssh_banner(b""), None);
    assert_eq!(parse_ssh_banner(b"SSH-\r\n"), None);
    // Control characters and bytes over 0x7f are not kept.
    let b = parse_ssh_banner(b"SSH-2.0-Evil\x1b[31m\xff\xfeX\x00Y\r\n").unwrap();
    assert!(b.chars().all(|c| c.is_ascii_graphic() || c == ' '), "{b:?}");
    // Only the first 255 bytes are looked at.
    let mut long = b"SSH-2.0-".to_vec();
    long.extend(std::iter::repeat_n(b'A', 10_000));
    assert!(parse_ssh_banner(&long).unwrap().len() <= MAX_SSH_BANNER);
    let mut late = vec![b'x'; 300];
    late.extend_from_slice(b"\nSSH-2.0-Late\r\n");
    assert_eq!(parse_ssh_banner(&late), None);
}

#[test]
fn ssh_fuzz() {
    fuzz(
        &[
            b"SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5\r\n",
            b"hello\r\nSSH-2.0-x\n",
        ],
        300,
        |b| {
            if let Some(s) = parse_ssh_banner(b) {
                assert!(s.starts_with("SSH-") && s.len() <= MAX_SSH_BANNER);
            }
        },
    );
}

// ---- HTTP ----

const SYNOLOGY: &[u8] = b"HTTP/1.1 200 OK\r\nServer: nginx\r\nContent-Type: text/html\r\n\
Content-Length: 120\r\n\r\n<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
<TITLE lang=\"en\">Synology&nbsp;DiskStation &amp; more</TITLE></head><body></body></html>";

#[test]
fn http_server_title_and_realm() {
    let i = parse_http(SYNOLOGY, 80).unwrap();
    assert_eq!(i.port, 80);
    assert_eq!(i.server.as_deref(), Some("nginx"));
    assert_eq!(i.title.as_deref(), Some("Synology DiskStation & more"));
    // A login: the realm, no title.
    let auth = b"HTTP/1.0 401 Unauthorized\r\nServer: Boa/0.94\r\n\
WWW-Authenticate: Basic realm=\"TP-LINK Wireless Router WR841N\"\r\n\r\n<title>401</title>";
    let i = parse_http(auth, 80).unwrap();
    assert_eq!(i.realm.as_deref(), Some("TP-LINK Wireless Router WR841N"));
    assert_eq!(i.title, None);
    let digest = b"HTTP/1.1 401 x\r\nWWW-Authenticate: Digest realm=NAS, nonce=\"1\"\r\n\r\n";
    assert_eq!(
        parse_http(digest, 80).unwrap().realm.as_deref(),
        Some("NAS")
    );
    // A redirect is not followed: its Server header is read.
    let redirect =
        b"HTTP/1.1 302 Found\r\nServer: cisco-IOS\r\nLocation: https://10.0.0.1/\r\n\r\n";
    let i = parse_http(redirect, 8080).unwrap();
    assert_eq!(i.server.as_deref(), Some("cisco-IOS"));
    assert_eq!(i.title, None);
    // Chunked bodies.
    let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
10\r\n<html><title>Rou\r\n9\r\nter</titl\r\n2\r\ne>\r\n0\r\n\r\n";
    assert_eq!(
        parse_http(chunked, 80).unwrap().title.as_deref(),
        Some("Router")
    );
    // Nothing useful, or not HTTP.
    assert_eq!(parse_http(b"HTTP/1.1 204 No Content\r\n\r\n", 80), None);
    assert_eq!(parse_http(b"SSH-2.0-OpenSSH_9.6\r\n", 80), None);
    assert_eq!(parse_http(b"HTTP/1.1 200 OK\r\nServer: x", 80), None);
}

#[test]
fn titles_in_odd_encodings_and_hostile_pages() {
    // Latin-1 bytes: replaced, not a failure.
    let t = html_title(b"<title>Caf\xe9 Router</title>").unwrap();
    assert!(t.starts_with("Caf") && t.ends_with("Router"), "{t}");
    // UTF-8, numeric references, bidi controls removed.
    assert_eq!(
        html_title("<title>Bo\u{202e}îte &#x41;&#66; &#9731;</title>".as_bytes()).as_deref(),
        Some("Boîte AB \u{2603}")
    );
    // Whitespace collapsed; not <titles>.
    assert_eq!(
        html_title(b"<title>\n  NAS\t\tLogin \r\n</title>").as_deref(),
        Some("NAS Login")
    );
    assert_eq!(html_title(b"<titles>x</titles>"), None);
    assert_eq!(html_title(b"<title></title>"), None);
    assert_eq!(html_title(b"no title here"), None);
    // Unclosed and very long: capped.
    let mut long = b"<title>".to_vec();
    long.extend(std::iter::repeat_n(b'A', 100_000));
    assert!(html_title(&long).unwrap().chars().count() <= MAX_HTTP_TEXT);
    // Unknown and broken references are left as written.
    assert_eq!(
        html_title(b"<title>a &bogus; &#xZZ; & b &#99999999;</title>").as_deref(),
        Some("a &bogus; &#xZZ; & b &#99999999;")
    );
    // A huge header block is refused.
    let mut big = b"HTTP/1.1 200 OK\r\n".to_vec();
    for i in 0..60 {
        big.extend_from_slice(format!("X-{i}: {}\r\n", "y".repeat(200)).as_bytes());
    }
    big.extend_from_slice(b"\r\n<title>x</title>");
    assert_eq!(parse_http(&big, 80), None);
}

#[test]
fn http_fuzz() {
    let auth: &[u8] = b"HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"a\"\r\n\r\n";
    let chunked: &[u8] =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n<titl\r\n9\r\ne>x</title\r\n0\r\n\r\n";
    fuzz(&[SYNOLOGY, auth, chunked], 600, |b| {
        if let Some(i) = parse_http(b, 80) {
            for t in [&i.server, &i.title, &i.realm].into_iter().flatten() {
                assert!(t.chars().count() <= MAX_HTTP_TEXT);
            }
        }
    });
    fuzz(
        &[b"<title>Synology &amp; &#x41;</title>", b"<TITLE a=b>x"],
        400,
        |b| {
            if let Some(t) = html_title(b) {
                assert!(!t.is_empty() && t.chars().count() <= MAX_HTTP_TEXT);
            }
        },
    );
}

#[test]
fn http_findings_apply_per_port() {
    let mut d = Device::new(Ipv4Addr::LOCALHOST);
    let a = HttpInfo {
        port: 80,
        server: Some("lighttpd".into()),
        ..HttpInfo::default()
    };
    assert!(apply(&mut d, Finding::Http(a.clone())));
    assert!(!apply(&mut d, Finding::Http(a)));
    assert!(!apply(&mut d, Finding::Http(HttpInfo::default())));
    let b = HttpInfo {
        port: 80,
        title: Some("Router".into()),
        ..HttpInfo::default()
    };
    assert!(apply(&mut d, Finding::Http(b)));
    assert_eq!(d.http.len(), 1);
    assert_eq!(d.http[0].title.as_deref(), Some("Router"));
    let c = HttpInfo {
        port: 8080,
        server: Some("Jetty".into()),
        ..HttpInfo::default()
    };
    assert!(apply(&mut d, Finding::Http(c)));
    assert_eq!(
        d.http.iter().map(|h| h.port).collect::<Vec<_>>(),
        [80, 8080]
    );
}

#[test]
fn which_ports_get_a_banner_wait() {
    // Port 22 and unlisted ports above 1024 only.
    assert!(wants_banner(22));
    assert!(wants_banner(2222));
    assert!(!wants_banner(23));
    assert!(!wants_banner(21));
    assert!(!wants_banner(80));
    assert!(!wants_banner(3389));
    assert!(!wants_banner(8080));
    assert!(!wants_banner(9100));
    assert!(waits_for_client(443));
}

#[test]
fn a_false_title_tag_does_not_stop_the_search() {
    assert_eq!(
        html_title(b"<titlebar>x</titlebar><title>Real</title>").as_deref(),
        Some("Real")
    );
    assert_eq!(html_title(b"<titles><titlebar>"), None);
}

// ---- Live, on local servers ----

#[tokio::test]
async fn ssh_banner_is_read_on_the_probe_connection() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        s.write_all(b"SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5\r\n")
            .await
            .unwrap();
        // Nothing is sent to it.
        let mut buf = [0u8; 16];
        tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf))
            .await
            .map(|r| r.unwrap_or(0))
            .unwrap_or(0)
    });
    let (state, banner) = probe(addr, Duration::from_millis(500), true).await;
    assert_eq!(state, PortState::Open);
    assert_eq!(
        banner.as_deref(),
        Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5")
    );
    assert_eq!(server.await.unwrap(), 0, "the probe sent nothing");
}

#[tokio::test]
async fn silent_port_gives_no_banner_in_time() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let start = std::time::Instant::now();
    let (state, banner) = probe(addr, Duration::from_millis(500), true).await;
    assert_eq!((state, banner), (PortState::Open, None));
    assert!(start.elapsed() < BANNER_WAIT + Duration::from_millis(400));
    drop(listener);
}

#[tokio::test]
async fn scan_reports_the_ssh_banner() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let _ = s.write_all(b"SSH-2.0-dropbear_2022.83\r\n").await;
        }
    });
    let opts = ScanOptions {
        connect_timeout: Duration::from_millis(300),
        ping_wait: Duration::from_millis(200),
        resolve_names: false,
        ..ScanOptions::default()
    }
    .with_ports(vec![port]);
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    scan(vec![Ipv4Addr::LOCALHOST], opts, tx).await;
    let mut last = None;
    while let Some(e) = rx.recv().await {
        last = Some(e);
    }
    let Some(ScanEvent::Finished { devices, .. }) = last else {
        panic!("{last:?}");
    };
    assert_eq!(
        devices[0].ssh_banner.as_deref(),
        Some("SSH-2.0-dropbear_2022.83")
    );
}

#[tokio::test]
async fn http_page_is_fetched_once_without_following_redirects() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = match listener.local_addr().unwrap() {
        SocketAddr::V4(a) => a,
        SocketAddr::V6(_) => unreachable!(),
    };
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut req = vec![0u8; 2048];
        let n = s.read(&mut req).await.unwrap();
        s.write_all(
            b"HTTP/1.1 301 Moved\r\nServer: mini_httpd/1.30\r\nLocation: http://evil.example/\r\n\r\n",
        )
        .await
        .unwrap();
        drop(s);
        // No second request comes.
        let again = tokio::time::timeout(Duration::from_millis(500), listener.accept()).await;
        (
            String::from_utf8_lossy(&req[..n]).into_owned(),
            again.is_err(),
        )
    });
    let info = fetch_http(SocketAddrV4::new(*addr.ip(), addr.port()))
        .await
        .unwrap();
    assert_eq!(info.server.as_deref(), Some("mini_httpd/1.30"));
    assert_eq!(info.title, None);
    let (req, no_second) = server.await.unwrap();
    assert!(req.starts_with("GET / HTTP/1.0\r\n"), "{req}");
    assert!(req.contains(&format!("Host: {addr}\r\n")), "{req}");
    assert!(no_second);
}

#[tokio::test]
async fn http_reads_at_most_the_cap() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut req = [0u8; 1024];
        let _ = s.read(&mut req).await;
        let _ = s
            .write_all(b"HTTP/1.1 200 OK\r\nServer: endless\r\n\r\n<title>Big</title>")
            .await;
        // An endless body: the client stops at its cap.
        let junk = vec![b'x'; 64 * 1024];
        for _ in 0..64 {
            if s.write_all(&junk).await.is_err() {
                break;
            }
        }
    });
    let info = fetch_http(addr).await.unwrap();
    assert_eq!(info.title.as_deref(), Some("Big"));
}

#[tokio::test]
async fn banner_read_stops_at_the_first_line() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        // Not SSH: a complete line, then silence.
        let _ = s.write_all(b"220 mail ready\r\n").await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let start = std::time::Instant::now();
    let (state, banner) = probe(addr, Duration::from_millis(500), true).await;
    assert_eq!((state, banner), (PortState::Open, None));
    assert!(start.elapsed() < BANNER_WAIT / 2, "{:?}", start.elapsed());
}

#[tokio::test]
async fn a_slow_page_is_still_read_when_the_time_is_up() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut req = [0u8; 1024];
        let _ = s.read(&mut req).await;
        // The head and title, then the connection hangs.
        let _ = s
            .write_all(b"HTTP/1.1 200 OK\r\nServer: tarpit\r\n\r\n<title>Slow</title>")
            .await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let start = std::time::Instant::now();
    let info = fetch_http(addr).await.unwrap();
    assert_eq!(info.server.as_deref(), Some("tarpit"));
    assert_eq!(info.title.as_deref(), Some("Slow"));
    assert!(start.elapsed() < HTTP_TIMEOUT + Duration::from_millis(500));
}

#[tokio::test]
async fn reading_stops_at_content_length() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut req = [0u8; 1024];
        let _ = s.read(&mut req).await;
        let body = b"<title>Done</title>";
        let head = format!(
            "HTTP/1.1 200 OK\r\nServer: keepalive\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let _ = s.write_all(head.as_bytes()).await;
        let _ = s.write_all(body).await;
        // Keeps the connection open.
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let start = std::time::Instant::now();
    let info = fetch_http(addr).await.unwrap();
    assert_eq!(info.title.as_deref(), Some("Done"));
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}
