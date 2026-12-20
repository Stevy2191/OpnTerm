// SPDX-License-Identifier: GPL-3.0-or-later
//! The Windows questions on hand-built packets and on local pretend
//! servers: what they read, what they refuse to read, and that they stop.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use opnterm_scan::smb::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const NOW: i64 = 1_800_000_000_000;

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

fn av(id: u16, value: &[u8]) -> Vec<u8> {
    let mut v = id.to_le_bytes().to_vec();
    v.extend_from_slice(&(value.len() as u16).to_le_bytes());
    v.extend_from_slice(value);
    v
}

fn filetime(unix_ms: i64) -> [u8; 8] {
    (((unix_ms + 11_644_473_600_000) * 10_000) as u64).to_le_bytes()
}

/// A type 2 message with a 56-byte head and the given pairs.
fn challenge(version: (u8, u8, u16), pairs: &[Vec<u8>]) -> Vec<u8> {
    let list: Vec<u8> = pairs.concat();
    let mut m = b"NTLMSSP\0".to_vec();
    m.extend_from_slice(&2u32.to_le_bytes());
    m.extend_from_slice(&[0, 0, 0, 0, 56, 0, 0, 0]); // target name
    m.extend_from_slice(&0xE289_8215u32.to_le_bytes()); // flags, with version
    m.extend_from_slice(&[7; 8]); // server challenge
    m.extend_from_slice(&[0; 8]);
    m.extend_from_slice(&(list.len() as u16).to_le_bytes());
    m.extend_from_slice(&(list.len() as u16).to_le_bytes());
    m.extend_from_slice(&56u32.to_le_bytes());
    m.extend_from_slice(&[version.0, version.1]);
    m.extend_from_slice(&version.2.to_le_bytes());
    m.extend_from_slice(&[0, 0, 0, 15]);
    m.extend(list);
    m
}

/// The SMB2 reply around it: length header, 64-byte header, 8 bytes of
/// session-setup fields, the token.
fn reply(token: &[u8]) -> Vec<u8> {
    let mut m = b"\xFESMB".to_vec();
    m.resize(64, 0);
    m[8..12].copy_from_slice(&0xC000_0016u32.to_le_bytes());
    m.extend_from_slice(&[
        9,
        0,
        0,
        0,
        72,
        0,
        token.len() as u8,
        (token.len() >> 8) as u8,
    ]);
    m.extend_from_slice(token);
    let mut out = vec![0];
    out.extend_from_slice(&(m.len() as u32).to_be_bytes()[1..]);
    out.extend(m);
    out
}

fn windows_packet() -> Vec<u8> {
    reply(&challenge(
        (10, 0, 26100),
        &[
            av(1, &utf16("SHIPPING-01")),
            av(2, &utf16("OFFICE")),
            av(7, &filetime(NOW + 240_000)),
            av(0, &[]),
        ],
    ))
}

#[test]
fn reads_a_windows_challenge() {
    let info = parse_challenge(&windows_packet(), NOW).unwrap();
    assert_eq!(info.computer.as_deref(), Some("SHIPPING-01"));
    assert_eq!(info.domain.as_deref(), Some("OFFICE"));
    assert_eq!(info.version, Some((10, 0, 26100)));
    assert_eq!(info.clock_skew_ms, Some(240_000));
    assert_eq!(info.smb1, None);
}

#[test]
fn a_pc_without_a_domain_has_none() {
    let p = reply(&challenge(
        (10, 0, 19045),
        &[av(1, &utf16("Desk-PC")), av(2, &utf16("DESK-pc"))],
    ));
    let info = parse_challenge(&p, NOW).unwrap();
    assert_eq!(info.computer.as_deref(), Some("Desk-PC"));
    assert_eq!(info.domain, None);
}

#[test]
fn samba_has_build_zero() {
    let p = reply(&challenge((6, 1, 0), &[av(1, &utf16("FILES"))]));
    assert_eq!(parse_challenge(&p, NOW).unwrap().version, Some((6, 1, 0)));
}

fn smb1(index: u16) -> Vec<u8> {
    let mut m = b"\xFFSMB\x72".to_vec();
    m.resize(32, 0);
    m.push(17);
    m.extend_from_slice(&index.to_le_bytes());
    m.resize(m.len() + 34, 0);
    let mut out = vec![0];
    out.extend_from_slice(&(m.len() as u32).to_be_bytes()[1..]);
    out.extend(m);
    out
}

#[test]
fn smb1_answers() {
    assert_eq!(parse_smb1_reply(&smb1(0)), Some(true));
    assert_eq!(parse_smb1_reply(&smb1(0xFFFF)), Some(false));
    assert_eq!(parse_smb1_reply(&reply(b"")), Some(false));
    assert_eq!(parse_smb1_reply(b"HTTP/1.1 400"), None);
    assert_eq!(parse_smb1_reply(&smb1(0)[..20]), None);
}

#[test]
fn broken_packets_give_none() {
    let good = windows_packet();
    for n in 0..good.len() {
        // Partial or none; the point is not to panic.
        let _ = parse_challenge(&good[..n], NOW);
    }
    // The cut that loses only the end marker still gives the names.
    assert!(parse_challenge(&good[..good.len() - 4], NOW).is_some());
    // Lengths and offsets past the end.
    let mut c = challenge((10, 0, 1), &[av(1, &utf16("A"))]);
    c[44..48].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        parse_challenge(&c, NOW),
        Some(SmbInfo {
            version: Some((10, 0, 1)),
            ..SmbInfo::default()
        })
    );
    let mut c = challenge((10, 0, 1), &[av(1, &utf16("A"))]);
    c[40..42].copy_from_slice(&u16::MAX.to_le_bytes());
    // A length past the end reads what is there.
    assert_eq!(
        parse_challenge(&c, NOW).unwrap().computer.as_deref(),
        Some("A")
    );
    let mut c = challenge((10, 0, 1), &[]);
    c.extend_from_slice(&[1, 0, 0xFF, 0xFF, 0, 0]);
    c[40] = 6;
    // A name that claims more than is left is not read.
    let info = parse_challenge(&c, NOW).unwrap();
    assert_eq!(info.computer, None);
    assert_eq!(info.version, Some((10, 0, 1)));
    assert_eq!(parse_challenge(&vec![0xFF; 64 * 1024], NOW), None);
    assert_eq!(parse_challenge(&[], NOW), None);
    assert_eq!(parse_smb1_reply(&vec![0xFF; 64 * 1024]), None);
}

/// A pretend server: `serve` gets every connection.
async fn server<F, Fut>(serve: F) -> SocketAddr
where
    F: Fn(tokio::net::TcpStream) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let serve = Arc::new(serve);
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(serve.clone()(s));
        }
    });
    addr
}

async fn frame(s: &mut tokio::net::TcpStream) -> Option<Vec<u8>> {
    let mut h = [0u8; 4];
    s.read_exact(&mut h).await.ok()?;
    let mut b = vec![0u8; u32::from_be_bytes([0, h[1], h[2], h[3]]) as usize];
    s.read_exact(&mut b).await.ok()?;
    Some(b)
}

#[tokio::test]
async fn a_silent_server_is_given_up() {
    let addr = server(|s| async move {
        let _s = s;
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await;
    let t = Instant::now();
    assert_eq!(ask(addr).await, None);
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn endless_data_is_cut_off() {
    let addr = server(|mut s| async move {
        let chunk = vec![0xFFu8; 8192];
        while s.write_all(&chunk).await.is_ok() {}
    })
    .await;
    let t = Instant::now();
    assert_eq!(ask(addr).await, None);
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn no_login_is_sent() {
    let seen: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let log = seen.clone();
    let addr = server(move |mut s| {
        let log = log.clone();
        async move {
            let Some(first) = frame(&mut s).await else {
                return;
            };
            log.lock().unwrap().push(first.clone());
            if first.starts_with(b"\xFESMB") {
                // NEGOTIATE reply, then the challenge after SESSION_SETUP.
                let _ = s.write_all(&reply(b"")).await;
                if let Some(second) = frame(&mut s).await {
                    log.lock().unwrap().push(second);
                    let _ = s.write_all(&windows_packet()).await;
                }
                // Wait for more: a login would show here.
                while let Some(more) = frame(&mut s).await {
                    log.lock().unwrap().push(more);
                }
            } else {
                let _ = s.write_all(&smb1(0xFFFF)).await;
            }
        }
    })
    .await;
    let info = ask(addr).await.unwrap();
    assert_eq!(info.computer.as_deref(), Some("SHIPPING-01"));
    assert_eq!(info.smb1, Some(false));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let seen = seen.lock().unwrap();
    assert!(seen.len() >= 3, "{} messages", seen.len());
    for m in seen.iter() {
        if let Some(i) = m.windows(8).position(|w| w == b"NTLMSSP\0") {
            let kind = u32::from_le_bytes(m[i + 8..i + 12].try_into().unwrap());
            assert_eq!(kind, 1, "only a type 1 message is ever sent");
        }
    }
}

#[tokio::test]
async fn a_closed_smb1_answer_means_off_when_smb2_answered() {
    // Connection 1 gets its SMB2 reply, then nothing more; connection 2
    // closes at once: it speaks SMB2, and SMB1 is off.
    let addr = server(|mut s| async move {
        if let Some(first) = frame(&mut s).await
            && first.starts_with(b"\xFESMB")
        {
            let _ = s.write_all(&reply(b"")).await;
        }
    })
    .await;
    let info = ask(addr).await.unwrap();
    assert_eq!(info.smb1, Some(false));
    assert_eq!(info.computer, None);
}

#[tokio::test]
async fn a_service_that_closes_on_everything_says_nothing_about_smb1() {
    // Not an SMB server at all (or one that hangs up): nothing is known,
    // and certainly not that "old file sharing is off".
    let addr = server(|s| async move { drop(s) }).await;
    assert_eq!(ask(addr).await, None);
}

#[test]
fn a_version_is_read_only_after_the_fixed_head() {
    // A target-info offset of 48 puts the list where the version would
    // be: those bytes are not a version.
    let mut c = challenge((10, 0, 1), &[av(1, &utf16("A"))]);
    c[44..48].copy_from_slice(&48u32.to_le_bytes());
    assert_eq!(parse_challenge(&c, NOW).and_then(|i| i.version), None);
    // At 56, as Windows sends it, it is read.
    let c = challenge((10, 0, 1), &[av(1, &utf16("A"))]);
    assert_eq!(parse_challenge(&c, NOW).unwrap().version, Some((10, 0, 1)));
}

#[test]
fn a_finding_names_the_device_and_ranks_before_netbios() {
    use opnterm_scan::names::{Finding, NameSource, apply, best_name};
    let mut d = opnterm_scan::Device::new("127.0.0.1".parse().unwrap());
    apply(
        &mut d,
        Finding::Names(NameSource::NetBios, vec!["OLDNAME".into()]),
    );
    let info = parse_challenge(&windows_packet(), NOW).unwrap();
    assert!(apply(&mut d, Finding::Smb(info.clone())));
    assert!(!apply(&mut d, Finding::Smb(info)));
    assert_eq!(best_name(&d.names), Some("SHIPPING-01"));
    assert_eq!(NameSource::Windows.label(), "Windows");
}
