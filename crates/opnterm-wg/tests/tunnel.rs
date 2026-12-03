// SPDX-License-Identifier: GPL-3.0-or-later
//! The data path against an in-process peer: this crate on the other side
//! too, as the endpoint, with a TCP echo server behind it. Everything runs
//! over 127.0.0.1; no TUN device, no root.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use opnterm_core::secret::Secret;
use opnterm_wg::dns::Via;
use opnterm_wg::keys;
use opnterm_wg::{Status, Tunnel, TunnelConfig, WgError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const ECHO_PORT: u16 = 7;
const SERVER_IP: &str = "10.99.0.1";

fn decode(k: &Secret) -> [u8; 32] {
    *keys::decode(k.expose()).unwrap()
}

fn public(k: &Secret) -> [u8; 32] {
    *keys::decode(&keys::public_key(k).unwrap()).unwrap()
}

fn config(
    private: &Secret,
    peer_public: [u8; 32],
    address: &str,
    allowed: &str,
    endpoint: Option<String>,
) -> TunnelConfig {
    TunnelConfig {
        private_key: keys::decode(private.expose()).unwrap(),
        peer_public_key: peer_public,
        preshared_key: None,
        endpoint,
        bind: Some("127.0.0.1:0".parse().unwrap()),
        addresses: vec![address.parse().unwrap()],
        allowed_ips: vec![allowed.parse().unwrap()],
        dns: Vec::new(),
        persistent_keepalive: None,
        mtu: 1420,
        handshake_timeout: Duration::from_secs(5),
    }
}

/// The endpoint: accepts connections on the echo port and sends back
/// whatever arrives. `client_public` is the device key it lets in.
async fn endpoint(server_key: &Secret, client_public: [u8; 32]) -> Tunnel {
    Tunnel::start(config(
        server_key,
        client_public,
        &format!("{SERVER_IP}/32"),
        "10.99.0.2/32",
        None,
    ))
    .await
    .unwrap()
}

async fn echo_forever(server: std::sync::Arc<Tunnel>) {
    loop {
        let Ok(mut s) = server.accept(ECHO_PORT).await else {
            return;
        };
        tokio::spawn(async move {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match s.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        if s.write_all(&buf[..n]).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
    }
}

struct Pair {
    client: Tunnel,
    server: std::sync::Arc<Tunnel>,
}

async fn pair() -> Pair {
    let (client_key, server_key) = (keys::generate(), keys::generate());
    let server = std::sync::Arc::new(endpoint(&server_key, public(&client_key)).await);
    tokio::spawn(echo_forever(server.clone()));
    let client = Tunnel::start(config(
        &client_key,
        public(&server_key),
        "10.99.0.2/32",
        "10.99.0.0/24",
        Some(server.local_addr().to_string()),
    ))
    .await
    .unwrap();
    Pair { client, server }
}

fn echo_addr() -> SocketAddr {
    format!("{SERVER_IP}:{ECHO_PORT}").parse().unwrap()
}

/// Bytes that are not all the same, so reordering would show.
fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 + i / 251) as u8).collect()
}

/// Writes `data` and reads the echo back at the same time.
async fn round_trip(s: &mut opnterm_wg::WgStream, data: &[u8]) -> Vec<u8> {
    let (mut r, mut w) = tokio::io::split(s);
    let write = async {
        w.write_all(data).await.unwrap();
    };
    let read = async {
        let mut back = vec![0u8; data.len()];
        r.read_exact(&mut back).await.unwrap();
        back
    };
    let ((), back) = tokio::join!(write, read);
    back
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn echo_round_trip() {
    let p = pair().await;
    let mut s = p.client.connect(echo_addr()).await.unwrap();
    assert_eq!(*p.client.status().borrow(), Status::Up);
    assert_eq!(s.peer_addr(), echo_addr());
    assert_eq!(round_trip(&mut s, b"hello").await, b"hello");
    // More than the connection's buffers hold, so backpressure works.
    let big = pattern(3 * opnterm_wg::TCP_BUFFER + 12345);
    assert_eq!(round_trip(&mut s, &big).await, big);

    // A second connection at the same time.
    let mut t = p.client.connect(echo_addr()).await.unwrap();
    assert_eq!(round_trip(&mut t, b"second").await, b"second");
    assert_eq!(round_trip(&mut s, b"first again").await, b"first again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_ends_the_other_side() {
    let (client_key, server_key) = (keys::generate(), keys::generate());
    let server = endpoint(&server_key, public(&client_key)).await;
    let client = Tunnel::start(config(
        &client_key,
        public(&server_key),
        "10.99.0.2/32",
        "10.99.0.0/24",
        Some(server.local_addr().to_string()),
    ))
    .await
    .unwrap();
    let accepted = async { server.accept(ECHO_PORT).await.unwrap() };
    let (mut far, near) = tokio::join!(accepted, async {
        client.connect(echo_addr()).await.unwrap()
    });
    drop(near);
    let mut buf = [0u8; 8];
    let n = tokio::time::timeout(Duration::from_secs(15), far.read(&mut buf))
        .await
        .expect("the far side sees the close")
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_listening_is_refused() {
    let p = pair().await;
    let to: SocketAddr = format!("{SERVER_IP}:2222").parse().unwrap();
    assert_eq!(
        p.client.connect(to).await.unwrap_err(),
        WgError::Refused(to)
    );
    // The network is still fine.
    let mut s = p.client.connect(echo_addr()).await.unwrap();
    assert_eq!(round_trip(&mut s, b"still").await, b"still");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_handshake_times_out() {
    // A UDP port that takes packets and never answers.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let endpoint = silent.local_addr().unwrap().to_string();
    let key = keys::generate();
    let mut cfg = config(
        &key,
        public(&keys::generate()),
        "10.99.0.2/32",
        "10.99.0.0/24",
        Some(endpoint.clone()),
    );
    cfg.handshake_timeout = Duration::from_secs(1);
    let client = Tunnel::start(cfg).await.unwrap();
    let started = Instant::now();
    let err = client.connect(echo_addr()).await.unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(4), "never a hang");
    assert_eq!(
        err,
        WgError::NoHandshake {
            endpoint: endpoint.clone(),
            secs: 1
        }
    );
    assert_eq!(*client.status().borrow(), Status::Handshaking);
    // The handshake did go out (WireGuard's first message is 148 bytes).
    silent.set_nonblocking(true).unwrap();
    let mut buf = [0u8; 2048];
    assert_eq!(silent.recv(&mut buf).unwrap(), 148);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_key_reports() {
    // The endpoint has another device's key, not this one's.
    let (client_key, server_key) = (keys::generate(), keys::generate());
    let server = endpoint(&server_key, public(&keys::generate())).await;
    let mut cfg = config(
        &client_key,
        public(&server_key),
        "10.99.0.2/32",
        "10.99.0.0/24",
        Some(server.local_addr().to_string()),
    );
    cfg.handshake_timeout = Duration::from_secs(1);
    let client = Tunnel::start(cfg).await.unwrap();
    let err = client.connect(echo_addr()).await.unwrap_err();
    let msg = err.to_string();
    assert!(msg.starts_with("No handshake with 127.0.0.1:"), "{msg}");
    assert!(
        msg.contains("this device's public key is on the router"),
        "{msg}"
    );
    // The endpoint never let it in.
    assert_eq!(*server.status().borrow(), Status::Handshaking);

    // The same with the endpoint's key wrong on this side.
    let server = endpoint(&server_key, public(&client_key)).await;
    let mut cfg = config(
        &client_key,
        public(&keys::generate()),
        "10.99.0.2/32",
        "10.99.0.0/24",
        Some(server.local_addr().to_string()),
    );
    cfg.handshake_timeout = Duration::from_secs(1);
    let client = Tunnel::start(cfg).await.unwrap();
    assert!(matches!(
        client.connect(echo_addr()).await,
        Err(WgError::NoHandshake { .. })
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn roams_after_network_change() {
    let p = pair().await;
    let mut s = p.client.connect(echo_addr()).await.unwrap();
    assert_eq!(round_trip(&mut s, b"before").await, b"before");

    // The computer moved to another network: a new socket and port.
    let old = p.client.local_addr();
    let new = p.client.rebind().await.unwrap();
    assert_ne!(new.port(), old.port());

    // The same connection carries on; the endpoint follows the new port.
    let data = pattern(200_000);
    // Generous: this checks the connection survives, not how fast.
    let back = tokio::time::timeout(Duration::from_secs(30), round_trip(&mut s, &data))
        .await
        .expect("the connection survives the move");
    assert_eq!(back, data);
    assert_eq!(*p.client.status().borrow(), Status::Up);
    drop(p.server);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_network_fails_its_streams() {
    let p = pair().await;
    let mut s = p.client.connect(echo_addr()).await.unwrap();
    let status = p.client.status();
    drop(p.client);
    let mut status = status;
    tokio::time::timeout(
        Duration::from_secs(15),
        status.wait_for(|s| matches!(s, Status::Stopped(_))),
    )
    .await
    .unwrap()
    .unwrap();
    let err = s.write_all(b"x").await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::ConnectionAborted);
}

#[test]
fn a_network_record_makes_a_config() {
    use opnterm_core::ids::WorkspaceId;
    let conf = opnterm_wg::config::parse(include_str!("fixtures/wg-easy.conf")).unwrap();
    let (network, key) = conf.into_network(WorkspaceId::new(), "Home");
    let key = key.unwrap();
    let cfg = TunnelConfig::new(&network, &key).unwrap();
    assert_eq!(cfg.endpoint.as_deref(), Some("wg.example.org:51820"));
    assert_eq!(cfg.persistent_keepalive, None);
    assert!(cfg.preshared_key.is_some());
    assert_eq!(*cfg.private_key, decode(&key.private_key));

    let mut bad = key;
    bad.private_key = Secret::from("nope");
    let err = TunnelConfig::new(&network, &bad).err().unwrap();
    assert!(err.to_string().contains("this device's key"), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_allowed_ips_refused() {
    // An endpoint that never answers: a refusal must not wait for it.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    silent.set_nonblocking(true).unwrap();
    let mut cfg = config(
        &keys::generate(),
        public(&keys::generate()),
        "10.99.0.2/32",
        "10.99.0.0/24",
        Some(silent.local_addr().unwrap().to_string()),
    );
    cfg.dns = vec!["192.168.77.1".parse().unwrap()];
    let client = Tunnel::start(cfg).await.unwrap();
    // Only the first handshake has gone out so far.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut buf = [0u8; 2048];
    while silent.recv(&mut buf).is_ok() {}

    let started = Instant::now();
    let outside: SocketAddr = "192.168.5.5:22".parse().unwrap();
    let err = client.connect(outside).await.unwrap_err();
    assert_eq!(err, WgError::OutsideAllowed(outside.ip()));
    assert!(err.to_string().contains("AllowedIPs"), "{err}");
    let err = client
        .connect("[fd00::1]:22".parse().unwrap())
        .await
        .unwrap_err();
    assert!(matches!(err, WgError::OutsideAllowed(_)));
    assert!(client.allows("10.99.0.200".parse().unwrap()));
    assert!(!client.allows("10.99.1.1".parse().unwrap()));

    // UDP too, and a name server outside the network is not asked.
    let udp = client.bind_udp(None).unwrap();
    let e = udp.send_to(b"x", outside).await.unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
    let err = client.lookup("nas.lan").await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "Cannot look up nas.lan: the network's name server 192.168.77.1 \
         is not in its allowed addresses (AllowedIPs)"
    );
    assert!(started.elapsed() < Duration::from_secs(8));
    // Nothing but handshakes left this side: no data packet (type 4).
    while let Ok(n) = silent.recv(&mut buf) {
        assert_eq!(buf[0], 1, "only handshake initiations, {n} bytes");
    }
}

mod name_server {
    use super::*;
    use hickory_proto::op::{Message, MessageType, OpCode, ResponseCode};
    use hickory_proto::rr::rdata::{A, AAAA};
    use hickory_proto::rr::{RData, Record, RecordType};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Answers on the endpoint's side of the tunnel, port 53: `nas.lan`
    /// and `echo.lan`, "no such name" for the rest. Counts the queries.
    pub async fn serve(server: Arc<Tunnel>, asked: Arc<AtomicUsize>) {
        let socket = server.bind_udp(Some(53)).unwrap();
        let mut buf = vec![0u8; 4096];
        loop {
            let Ok((n, from)) = socket.recv_from(&mut buf).await else {
                return;
            };
            asked.fetch_add(1, Ordering::SeqCst);
            let Ok(q) = Message::from_vec(&buf[..n]) else {
                continue;
            };
            let mut reply = Message::new(q.metadata.id, MessageType::Response, OpCode::Query);
            let question = q.queries[0].clone();
            let name = question.name().to_ascii().to_lowercase();
            let a: Option<RData> = match (name.as_str(), question.query_type()) {
                ("nas.lan.", RecordType::A) => Some(RData::A(A("10.99.0.50".parse().unwrap()))),
                ("nas.lan.", RecordType::AAAA) => {
                    Some(RData::AAAA(AAAA("fd00::50".parse().unwrap())))
                }
                ("echo.lan.", RecordType::A) => Some(RData::A(A(SERVER_IP.parse().unwrap()))),
                ("echo.lan.", RecordType::AAAA) => None,
                _ => {
                    reply.metadata.response_code = ResponseCode::NXDomain;
                    None
                }
            };
            if let Some(rdata) = a {
                reply.add_answer(Record::from_rdata(question.name().clone(), 60, rdata));
            }
            reply.add_query(question);
            let _ = socket.send_to(&reply.to_vec().unwrap(), from).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dns_over_tunnel() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (client_key, server_key) = (keys::generate(), keys::generate());
    let server = Arc::new(endpoint(&server_key, public(&client_key)).await);
    let asked = Arc::new(AtomicUsize::new(0));
    tokio::spawn(name_server::serve(server.clone(), asked.clone()));
    tokio::spawn(echo_forever(server.clone()));
    let mut cfg = config(
        &client_key,
        public(&server_key),
        "10.99.0.2/32",
        "10.99.0.0/24",
        Some(server.local_addr().to_string()),
    );
    cfg.dns = vec![SERVER_IP.parse().unwrap()];
    let client = Tunnel::start(cfg).await.unwrap();

    // `nas.lan` is a name only the network knows.
    let r = client.lookup("nas.lan").await.unwrap();
    assert_eq!(r.via, Via::Network);
    assert_eq!(
        r.addrs,
        [
            "10.99.0.50".parse::<std::net::IpAddr>().unwrap(),
            "fd00::50".parse().unwrap()
        ]
    );
    assert_eq!(asked.load(Ordering::SeqCst), 2, "an A and an AAAA query");
    assert_eq!(client.lookup("NAS.lan.").await.unwrap().addrs.len(), 2);

    let err = client.lookup("missing.lan").await.unwrap_err();
    assert_eq!(err.to_string(), "Cannot look up missing.lan: no such host");
    assert!(matches!(
        client.lookup("not a name!").await,
        Err(WgError::Dns { .. })
    ));
    // An address is not looked up at all.
    let before = asked.load(Ordering::SeqCst);
    let r = client.lookup("10.99.0.7").await.unwrap();
    assert_eq!((r.via, r.addrs.len()), (Via::Address, 1));
    assert_eq!(asked.load(Ordering::SeqCst), before);

    // A name, then a connection to it.
    let ip = client.lookup("echo.lan").await.unwrap().addrs[0];
    let mut s = client
        .connect(SocketAddr::new(ip, ECHO_PORT))
        .await
        .unwrap();
    assert_eq!(round_trip(&mut s, b"by name").await, b"by name");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_name_server_is_reported() {
    // Inside the network, but nothing answers there.
    let (client_key, server_key) = (keys::generate(), keys::generate());
    let server = std::sync::Arc::new(endpoint(&server_key, public(&client_key)).await);
    let mut cfg = config(
        &client_key,
        public(&server_key),
        "10.99.0.2/32",
        "10.99.0.0/24",
        Some(server.local_addr().to_string()),
    );
    cfg.dns = vec!["10.99.0.9".parse().unwrap()];
    let client = Tunnel::start(cfg).await.unwrap();
    let started = Instant::now();
    let err = client.lookup("nas.lan").await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "Cannot look up nas.lan: the network's name servers did not answer"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_name_servers_the_computers_resolver_is_used() {
    let p = pair().await;
    let r = p.client.lookup("localhost").await.unwrap();
    assert_eq!(r.via, Via::System);
    assert!(r.addrs.iter().all(|a| a.is_loopback()), "{:?}", r.addrs);
}

const DISCARD_PORT: u16 = 9;

/// Reads and throws away (port 9), counting bytes; `pause` holds reading.
async fn discard_forever(
    server: std::sync::Arc<Tunnel>,
    pause: std::sync::Arc<tokio::sync::Notify>,
    hold: bool,
) {
    while let Ok(mut s) = server.accept(DISCARD_PORT).await {
        let pause = pause.clone();
        tokio::spawn(async move {
            if hold {
                pause.notified().await;
            }
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(1..) = s.read(&mut buf).await {}
            let _ = s.write_all(b"done").await;
        });
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn throughput_bounded_memory() {
    let p = pair().await;
    let pause = std::sync::Arc::new(tokio::sync::Notify::new());
    tokio::spawn(discard_forever(p.server.clone(), pause.clone(), true));
    let to: SocketAddr = format!("{SERVER_IP}:{DISCARD_PORT}").parse().unwrap();

    // Backpressure: the far side does not read, so a writer stops after
    // about two buffers (this side's send buffer and the far side's
    // receive buffer) instead of filling memory.
    let mut s = p.client.connect(to).await.unwrap();
    let chunk = vec![7u8; 64 * 1024];
    let mut written = 0usize;
    loop {
        match tokio::time::timeout(Duration::from_millis(1500), s.write(&chunk)).await {
            Ok(Ok(n)) => written += n,
            Ok(Err(e)) => panic!("{e}"),
            Err(_) => break,
        }
        assert!(
            written <= 4 * opnterm_wg::TCP_BUFFER,
            "{written} bytes taken"
        );
    }
    eprintln!("backpressure after {written} bytes");
    assert!(written >= opnterm_wg::TCP_BUFFER, "only {written} bytes");
    pause.notify_one();

    // Throughput one way (an SFTP transfer): about 20 MiB/s in a debug
    // build on a laptop. The bound only catches stalls, not slow machines.
    const MIB: usize = 1024 * 1024;
    let total = 64 * MIB;
    let started = Instant::now();
    let mut sent = 0;
    while sent < total {
        s.write_all(&chunk).await.unwrap();
        sent += chunk.len();
    }
    s.shutdown().await.unwrap();
    let mut done = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(60), s.read_exact(&mut done))
        .await
        .expect("all bytes read in time")
        .unwrap();
    let secs = started.elapsed().as_secs_f64();
    eprintln!("one way: {:.1} MiB/s", total as f64 / MIB as f64 / secs);
    assert!(secs < 30.0, "64 MiB took {secs:.1} s");
}

/// Both directions full on one connection, with an application that stops
/// reading while it writes (the echo server). It completes, but slowly:
/// smoltcp 0.14 can round its window down past bytes already sent and then
/// drops the ACKs it needs until a retransmit timeout (about 1 s) clears
/// it. One-way transfers are not affected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_ways_at_once_completes() {
    let p = pair().await;
    let mut e = p.client.connect(echo_addr()).await.unwrap();
    let data = pattern(4 * 1024 * 1024);
    let started = Instant::now();
    let back = tokio::time::timeout(Duration::from_secs(45), round_trip(&mut e, &data))
        .await
        .expect("echo in time");
    assert!(back == data);
    eprintln!(
        "both ways: 4 MiB in {:.1} s",
        started.elapsed().as_secs_f64()
    );
}
