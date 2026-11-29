// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use opnterm_core::session::{CloseReason, SessionEvent, SessionInput, TermSize};
use opnterm_telnet::Negotiator;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;
const ECHO: u8 = 1;
const SGA: u8 = 3;
const TTYPE: u8 = 24;
const NAWS: u8 = 31;

fn size() -> TermSize {
    TermSize {
        cols: 80,
        rows: 24,
        px_width: 0,
        px_height: 0,
    }
}

fn neg() -> Negotiator {
    Negotiator::new("xterm-256color", size())
}

#[test]
fn do_naws_replies_will_and_size() {
    let mut n = neg();
    let (term, reply) = n.on_bytes(&[IAC, DO, NAWS]);
    assert!(term.is_empty());
    assert_eq!(
        reply,
        [IAC, WILL, NAWS, IAC, SB, NAWS, 0, 80, 0, 24, IAC, SE]
    );
    // Not repeated.
    let (_, again) = n.on_bytes(&[IAC, DO, NAWS]);
    assert!(again.is_empty());
    assert_eq!(
        n.resize(TermSize {
            cols: 100,
            rows: 30,
            ..size()
        }),
        [IAC, SB, NAWS, 0, 100, 0, 30, IAC, SE]
    );
}

#[test]
fn resize_before_naws_agreed_is_empty() {
    let mut n = neg();
    assert!(n.resize(size()).is_empty());
}

#[test]
fn ttype_send_replies_is() {
    let mut n = neg();
    let (_, r) = n.on_bytes(&[IAC, DO, TTYPE]);
    assert_eq!(r, [IAC, WILL, TTYPE]);
    let (_, r) = n.on_bytes(&[IAC, SB, TTYPE, 1, IAC, SE]);
    let mut want = vec![IAC, SB, TTYPE, 0];
    want.extend_from_slice(b"xterm-256color");
    want.extend_from_slice(&[IAC, SE]);
    assert_eq!(r, want);
}

#[test]
fn unknown_option_refused() {
    let mut n = neg();
    assert_eq!(n.on_bytes(&[IAC, DO, 99]).1, [IAC, WONT, 99]);
    assert_eq!(n.on_bytes(&[IAC, WILL, 99]).1, [IAC, DONT, 99]);
    assert!(n.on_bytes(&[IAC, WILL, 99]).1.is_empty());
}

#[test]
fn sga_and_echo_accepted() {
    let mut n = neg();
    assert_eq!(n.on_bytes(&[IAC, WILL, SGA]).1, [IAC, DO, SGA]);
    assert_eq!(n.on_bytes(&[IAC, DO, SGA]).1, [IAC, WILL, SGA]);
    assert_eq!(n.on_bytes(&[IAC, WILL, ECHO]).1, [IAC, DO, ECHO]);
}

#[test]
fn iac_iac_unescaped() {
    let mut n = neg();
    let (term, reply) = n.on_bytes(&[b'a', IAC, IAC, b'b']);
    assert_eq!(term, [b'a', 255, b'b']);
    assert!(reply.is_empty());
}

#[test]
fn split_iac_across_reads() {
    let mut n = neg();
    let (t1, r1) = n.on_bytes(&[b'x', IAC]);
    assert_eq!(t1, b"x");
    assert!(r1.is_empty());
    let (t2, r2) = n.on_bytes(&[DO, NAWS, b'y']);
    assert_eq!(t2, b"y");
    assert_eq!(r2, [IAC, WILL, NAWS, IAC, SB, NAWS, 0, 80, 0, 24, IAC, SE]);
}

#[test]
fn split_subnegotiation_across_reads() {
    let mut n = neg();
    n.on_bytes(&[IAC, DO, TTYPE]);
    assert!(n.on_bytes(&[IAC, SB, TTYPE]).1.is_empty());
    assert!(n.on_bytes(&[1, IAC]).1.is_empty());
    assert!(!n.on_bytes(&[SE]).1.is_empty());
}

#[test]
fn oversized_subnegotiation_discarded() {
    let mut n = neg();
    let mut v = vec![IAC, SB, 200];
    v.extend(std::iter::repeat_n(7u8, 5000));
    v.extend_from_slice(&[IAC, SE, b'o', b'k']);
    let (term, reply) = n.on_bytes(&v);
    assert_eq!(term, b"ok");
    assert!(reply.is_empty());
}

#[test]
fn cr_becomes_cr_nul() {
    let n = neg();
    assert_eq!(n.encode_input(b"a\rb"), [b'a', b'\r', 0, b'b']);
    assert_eq!(n.encode_input(&[255]), [255, 255]);
}

#[test]
fn binary_mode_sends_raw_cr() {
    let mut n = neg();
    n.on_bytes(&[IAC, DO, 0]);
    n.on_bytes(&[IAC, WILL, 0]);
    assert_eq!(n.encode_input(b"a\r"), [b'a', b'\r']);
}

#[test]
fn server_cr_nul_collapses() {
    let mut n = neg();
    assert_eq!(n.on_bytes(b"a\r\0b").0, b"a\rb");
    assert_eq!(n.on_bytes(b"\r").0, b"\r");
    assert_eq!(n.on_bytes(b"\0z").0, b"z");
}

#[test]
fn will_echo_disables_local_echo() {
    let mut n = neg();
    assert!(n.local_echo());
    n.on_bytes(&[IAC, WILL, ECHO]);
    assert!(!n.local_echo());
    n.on_bytes(&[IAC, WONT, ECHO]);
    assert!(n.local_echo());
}

#[tokio::test]
async fn session_pump_negotiates_and_closes_once() {
    let (client, mut server) = tokio::io::duplex(4096);
    let mut h = opnterm_telnet::start(client, size()).await;
    server
        .write_all(&[IAC, DO, NAWS, b'h', b'i'])
        .await
        .unwrap();
    let mut buf = [0u8; 12];
    server.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf, [IAC, WILL, NAWS, IAC, SB, NAWS, 0, 80, 0, 24, IAC, SE]);
    match h.events.recv().await.unwrap() {
        SessionEvent::Data(d) => assert_eq!(&d[..], b"hi"),
        e => panic!("{e:?}"),
    }
    h.input
        .send(SessionInput::Data(b"\r".to_vec().into()))
        .await
        .unwrap();
    let mut b2 = [0u8; 2];
    server.read_exact(&mut b2).await.unwrap();
    assert_eq!(b2, [b'\r', 0]);
    h.input.send(SessionInput::Close).await.unwrap();
    assert_eq!(
        h.events.recv().await.unwrap(),
        SessionEvent::Closed {
            reason: CloseReason::Exited(None)
        }
    );
    assert!(h.events.recv().await.is_none());
}

#[tokio::test]
async fn remote_close_reported() {
    let (client, server) = tokio::io::duplex(64);
    let mut h = opnterm_telnet::start(client, size()).await;
    drop(server);
    assert_eq!(
        h.events.recv().await.unwrap(),
        SessionEvent::Closed {
            reason: CloseReason::RemoteClosed
        }
    );
    assert!(h.events.recv().await.is_none());
}

#[tokio::test]
#[ignore = "needs docker"]
async fn login_prompt_from_busybox() {
    let mut h = opnterm_telnet::connect_tcp("127.0.0.1", 2323, size())
        .await
        .unwrap();
    let mut out = Vec::new();
    let r = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(ev) = h.events.recv().await {
            if let SessionEvent::Data(d) = ev {
                out.extend_from_slice(&d);
                if String::from_utf8_lossy(&out).contains("login:") {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(r, Ok(true), "output: {:?}", String::from_utf8_lossy(&out));
}
