// SPDX-License-Identifier: GPL-3.0-or-later
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use opnterm_metrics::{CheckError, tcp_check, tcp_check_addrs};
use tokio::net::{TcpListener, TcpSocket};

const T: Duration = Duration::from_secs(2);

#[tokio::test]
async fn tcp_check_up_and_down() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let took = tcp_check("127.0.0.1", port, T).await.unwrap();
    assert!(took < T);
    // A name resolves too.
    tcp_check("localhost", port, T).await.unwrap();

    // IPv6, with and without brackets, where the machine has it.
    if let Ok(v6) = TcpListener::bind("[::1]:0").await {
        let p6 = v6.local_addr().unwrap().port();
        tcp_check("::1", p6, T).await.unwrap();
        tcp_check("[::1]", p6, T).await.unwrap();
    }

    // Nothing listens on the port any more: refused, at once.
    drop(listener);
    let start = Instant::now();
    assert_eq!(
        tcp_check("127.0.0.1", port, T).await,
        Err(CheckError::Refused)
    );
    assert!(start.elapsed() < T);

    // A name that cannot exist (where DNS hangs, the timeout ends it).
    assert!(matches!(
        tcp_check("no-such-host.invalid", 22, T).await,
        Err(CheckError::Resolve(_) | CheckError::TimedOut)
    ));
}

/// A local address that accepts no more connections and does not answer:
/// a listener with the smallest backlog that never accepts, filled up, so
/// the kernel drops further SYNs like an unreachable host does. (A
/// TEST-NET address such as 192.0.2.1 is not reliable: sandboxes and CI
/// networks may refuse it at once.) `None` when this network stack keeps
/// accepting; the listener must be kept alive.
async fn silent_addr() -> Option<(SocketAddr, tokio::net::TcpListener)> {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(1).unwrap();
    let addr = listener.local_addr().unwrap();
    let timeout = Duration::from_millis(200);
    for _ in 0..64 {
        let start = Instant::now();
        match tcp_check_addrs(&[addr], timeout).await {
            Ok(_) => continue, // still filling the queue
            Err(CheckError::TimedOut) => {
                let took = start.elapsed();
                assert!(took >= timeout, "{took:?}");
                assert!(took < Duration::from_secs(1), "{took:?}");
                return Some((addr, listener));
            }
            Err(e) => panic!("unexpected {e}"),
        }
    }
    eprintln!("note: the accept queue never filled up on this network stack; skipping");
    None
}

#[tokio::test]
async fn tcp_check_times_out() {
    let Some((addr, _keep)) = silent_addr().await else {
        return;
    };
    let start = Instant::now();
    let r = tcp_check("127.0.0.1", addr.port(), Duration::from_millis(300)).await;
    assert_eq!(r, Err(CheckError::TimedOut));
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn silent_first_address_does_not_hide_the_next() {
    let live = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live_addr = live.local_addr().unwrap();

    // A refused first address: the next one is tried at once.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed.local_addr().unwrap();
    drop(closed);
    let start = Instant::now();
    tcp_check_addrs(&[closed_addr, live_addr], T).await.unwrap();
    assert!(start.elapsed() < Duration::from_millis(200));
    // Every address refused: the last error.
    assert_eq!(
        tcp_check_addrs(&[closed_addr, closed_addr], T).await,
        Err(CheckError::Refused)
    );

    // A silent first address (stale AAAA, broken IPv6): the next one is
    // tried 250 ms later and wins, long before the 3 s timeout.
    let Some((silent, _keep)) = silent_addr().await else {
        return;
    };
    let start = Instant::now();
    tcp_check_addrs(&[silent, live_addr], Duration::from_secs(3))
        .await
        .unwrap();
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(250), "{took:?}");
    assert!(took < Duration::from_secs(1), "{took:?}");
}
