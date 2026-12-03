// SPDX-License-Identifier: GPL-3.0-or-later
//! [`NetworkManager`] against an in-process endpoint (this crate on the
//! other side), over 127.0.0.1: start on demand, idle stop, status, and a
//! network changed while a connection is open.

use std::sync::Arc;
use std::time::Duration;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::network::{Network, NetworkKey};
use opnterm_core::secret::Secret;
use opnterm_wg::{NetworkManager, NetworkStatus, Tunnel, TunnelConfig, WgError, WgStream, keys};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

const ECHO_PORT: u16 = 7;

fn public(k: &Secret) -> String {
    keys::public_key(k).unwrap()
}

/// The endpoint at 10.99.0.1, letting in `client_public`, with an echo
/// server behind it.
async fn endpoint(server_key: &Secret, client_public: &str) -> Arc<Tunnel> {
    let server = Arc::new(
        Tunnel::start(TunnelConfig {
            private_key: keys::decode(server_key.expose()).unwrap(),
            peer_public_key: *keys::decode(client_public).unwrap(),
            preshared_key: None,
            endpoint: None,
            bind: Some("127.0.0.1:0".parse().unwrap()),
            addresses: vec!["10.99.0.1/32".parse().unwrap()],
            allowed_ips: vec!["10.99.0.2/32".parse().unwrap()],
            dns: Vec::new(),
            persistent_keepalive: None,
            mtu: 1420,
            handshake_timeout: Duration::from_secs(5),
        })
        .await
        .unwrap(),
    );
    let s = server.clone();
    tokio::spawn(async move {
        while let Ok(mut c) = s.accept(ECHO_PORT).await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                while let Ok(n @ 1..) = c.read(&mut buf).await {
                    if c.write_all(&buf[..n]).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    server
}

/// The network as an import makes it from a `.conf`.
fn network(client_key: &Secret, server_public: &str, endpoint: &str) -> (Network, NetworkKey) {
    let text = format!(
        "[Interface]\nPrivateKey = {}\nAddress = 10.99.0.2/32\n\n\
         [Peer]\nPublicKey = {server_public}\nEndpoint = {endpoint}\nAllowedIPs = 10.99.0.0/24\n",
        client_key.expose()
    );
    let (network, key) = opnterm_wg::config::parse(&text)
        .unwrap()
        .into_network(WorkspaceId::new(), "Home");
    (network, key.unwrap())
}

async fn setup() -> (Arc<Tunnel>, Network, NetworkKey) {
    let (client_key, server_key) = (keys::generate(), keys::generate());
    let server = endpoint(&server_key, &public(&client_key)).await;
    let (net, key) = network(
        &client_key,
        &public(&server_key),
        &server.local_addr().to_string(),
    );
    (server, net, key)
}

async fn echo(s: &mut WgStream, data: &[u8]) {
    s.write_all(data).await.unwrap();
    let mut back = vec![0u8; data.len()];
    tokio::time::timeout(Duration::from_secs(10), s.read_exact(&mut back))
        .await
        .expect("echo in time")
        .unwrap();
    assert_eq!(back, data);
}

async fn wait_for(
    status: &mut watch::Receiver<NetworkStatus>,
    within: Duration,
    what: impl Fn(&NetworkStatus) -> bool,
) -> NetworkStatus {
    let waited = tokio::time::timeout(within, async {
        status.wait_for(what).await.map(|s| s.clone())
    })
    .await;
    match waited {
        Ok(s) => s.unwrap(),
        Err(_) => panic!("status now {:?}", *status.borrow()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_stop_and_restart() {
    let (_server, net, key) = setup().await;
    let manager = NetworkManager::with_timeouts(Duration::from_secs(5), Duration::from_secs(1));
    let mut status = manager.status(net.id);
    assert_eq!(*status.borrow(), NetworkStatus::Stopped);

    let mut s = manager
        .dial(&net, &key, "10.99.0.1", ECHO_PORT)
        .await
        .unwrap();
    echo(&mut s, b"hello").await;
    let up = wait_for(
        &mut status,
        Duration::from_secs(3),
        |s| matches!(s, NetworkStatus::Up(st) if st.bytes_out > 0 && st.last_handshake.is_some()),
    )
    .await;
    let NetworkStatus::Up(stats) = up else {
        unreachable!()
    };
    assert!(stats.bytes_in > 0);

    // An open connection keeps it running past the idle time.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(matches!(*status.borrow(), NetworkStatus::Up(_)));
    echo(&mut s, b"still here").await;

    // Closed: it stops once idle.
    drop(s);
    wait_for(&mut status, Duration::from_secs(5), |s| {
        *s == NetworkStatus::Stopped
    })
    .await;

    // And starts again for the next connection.
    let mut s = manager
        .dial(&net, &key, "10.99.0.1", ECHO_PORT)
        .await
        .unwrap();
    echo(&mut s, b"again").await;
    wait_for(&mut status, Duration::from_secs(3), |s| {
        matches!(s, NetworkStatus::Up(_))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_handshake_is_a_failed_status() {
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let (net, key) = network(
        &keys::generate(),
        &public(&keys::generate()),
        &silent.local_addr().unwrap().to_string(),
    );
    let manager = NetworkManager::with_timeouts(Duration::from_secs(1), Duration::from_secs(60));
    let status = manager.status(net.id);
    let err = manager.dial(&net, &key, "10.99.0.1", 22).await.unwrap_err();
    assert!(matches!(err, WgError::NoHandshake { .. }), "{err}");
    assert_eq!(*status.borrow(), NetworkStatus::Failed(err.to_string()));

    // A host outside the network is refused without starting it.
    manager.stop(net.id).await;
    let err = manager
        .dial(&net, &key, "192.168.1.10", 22)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        WgError::OutsideAllowed("192.168.1.10".parse().unwrap())
    );
    assert_eq!(*status.borrow(), NetworkStatus::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_network_keeps_open_connections() {
    let (_server, mut net, key) = setup().await;
    let manager = NetworkManager::with_timeouts(Duration::from_secs(5), Duration::from_secs(60));
    let mut old = manager
        .dial(&net, &key, "10.99.0.1", ECHO_PORT)
        .await
        .unwrap();
    echo(&mut old, b"before").await;

    // Synced from another device: a keepalive was added.
    net.peer.persistent_keepalive = Some(25);
    let mut new = manager
        .dial(&net, &key, "10.99.0.1", ECHO_PORT)
        .await
        .unwrap();
    echo(&mut new, b"new tunnel").await;
    echo(&mut old, b"old tunnel still runs").await;

    // Stopping ends both.
    manager.stop(net.id).await;
    let mut buf = [0u8; 8];
    assert!(old.read(&mut buf).await.is_err());
    assert!(new.read(&mut buf).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_of_network_carries_on() {
    let (_server, net, key) = setup().await;
    let manager = NetworkManager::with_timeouts(Duration::from_secs(5), Duration::from_secs(60));
    let mut s = manager
        .dial(&net, &key, "10.99.0.1", ECHO_PORT)
        .await
        .unwrap();
    echo(&mut s, b"before").await;
    manager.network_changed();
    echo(&mut s, b"after").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn up_without_a_connection() {
    // Settings > Networks' Test: start and handshake, nothing connected.
    let (_server, net, key) = setup().await;
    let manager = NetworkManager::with_timeouts(Duration::from_secs(5), Duration::from_secs(1));
    let mut status = manager.status(net.id);
    manager.up(&net, &key).await.unwrap();
    assert!(matches!(*status.borrow(), NetworkStatus::Up(_)));
    // Nothing uses it: it stops once idle.
    wait_for(&mut status, Duration::from_secs(5), |s| {
        *s == NetworkStatus::Stopped
    })
    .await;

    // No endpoint answers: the reason, and a failed status.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let (net, key) = network(
        &keys::generate(),
        &public(&keys::generate()),
        &silent.local_addr().unwrap().to_string(),
    );
    let manager = NetworkManager::with_timeouts(Duration::from_secs(1), Duration::from_secs(60));
    let err = manager.up(&net, &key).await.unwrap_err();
    assert!(matches!(err, WgError::NoHandshake { .. }), "{err}");
    assert_eq!(
        *manager.status(net.id).borrow(),
        NetworkStatus::Failed(err.to_string())
    );
}
