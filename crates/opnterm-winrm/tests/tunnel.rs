// SPDX-License-Identifier: GPL-3.0-or-later
mod common;

use std::net::SocketAddr;
use std::time::Duration;

use common::TestDial;
use opnterm_winrm::tunnel::Tunnel;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn echo() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let (mut r, mut w) = stream.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    address
}

/// The user, password and address of the tunnel's proxy URL.
fn parts(tunnel: &Tunnel) -> (String, String, String) {
    let url = tunnel.proxy_url();
    let rest = url.expose().strip_prefix("socks5h://").unwrap();
    let (login, address) = rest.split_once('@').unwrap();
    let (user, password) = login.split_once(':').unwrap();
    (user.into(), password.into(), address.into())
}

/// Signs in to the proxy; gives the stream and the sign-in's status byte.
async fn sign_in(address: &str, user: &str, password: &str) -> (TcpStream, u8) {
    let mut s = TcpStream::connect(address).await.unwrap();
    s.write_all(&[5, 1, 2]).await.unwrap();
    let mut reply = [0; 2];
    s.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply, [5, 2]);
    let mut m = vec![1, user.len() as u8];
    m.extend(user.as_bytes());
    m.push(password.len() as u8);
    m.extend(password.as_bytes());
    s.write_all(&m).await.unwrap();
    s.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[0], 1);
    (s, reply[1])
}

/// Asks for a connection; gives the reply's status byte.
async fn connect(s: &mut TcpStream, name: &str, port: u16) -> u8 {
    let mut m = vec![5, 1, 0, 3, name.len() as u8];
    m.extend(name.as_bytes());
    m.extend(port.to_be_bytes());
    s.write_all(&m).await.unwrap();
    let mut reply = [0; 10];
    s.read_exact(&mut reply).await.unwrap();
    reply[1]
}

#[tokio::test]
async fn the_right_password_reaches_the_host() {
    let dial = TestDial::new(echo().await);
    let tunnel = Tunnel::start(dial.clone(), "win-01", 5986).unwrap();
    let (user, password, address) = parts(&tunnel);
    assert_eq!(user, "opnterm");
    assert_eq!(password.len(), 32);
    assert!(address.starts_with("127.0.0.1:"));
    let (mut s, status) = sign_in(&address, &user, &password).await;
    assert_eq!(status, 0);
    assert_eq!(connect(&mut s, "WIN-01", 5986).await, 0);
    s.write_all(b"hello").await.unwrap();
    let mut back = [0; 5];
    s.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"hello");
    assert_eq!(dial.calls(), 1);
}

#[tokio::test]
async fn a_wrong_password_is_refused() {
    let dial = TestDial::new(echo().await);
    let tunnel = Tunnel::start(dial.clone(), "win-01", 5986).unwrap();
    let (user, _, address) = parts(&tunnel);
    let (mut s, status) = sign_in(&address, &user, &"0".repeat(32)).await;
    assert_ne!(status, 0);
    assert_eq!(s.read(&mut [0; 8]).await.unwrap(), 0);
    // A client that offers no password at all.
    let mut s = TcpStream::connect(&address).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut reply = [0; 2];
    s.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply, [5, 0xff]);
    assert_eq!(dial.calls(), 0);
}

#[tokio::test]
async fn another_address_is_refused() {
    let dial = TestDial::new(echo().await);
    let tunnel = Tunnel::start(dial.clone(), "win-01", 5986).unwrap();
    let (user, password, address) = parts(&tunnel);
    for (name, port) in [("win-02", 5986), ("win-01", 5985)] {
        let (mut s, _) = sign_in(&address, &user, &password).await;
        assert_eq!(connect(&mut s, name, port).await, 2);
    }
    assert_eq!(dial.calls(), 0);
}

#[tokio::test]
async fn a_failed_dial_is_kept() {
    // A port nothing listens on.
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed = free.local_addr().unwrap();
    drop(free);
    let tunnel = Tunnel::start(TestDial::new(closed), "win-01", 5986).unwrap();
    let (user, password, address) = parts(&tunnel);
    let (mut s, _) = sign_in(&address, &user, &password).await;
    assert_eq!(connect(&mut s, "win-01", 5986).await, 5);
    let failed = tunnel.dial_error().unwrap();
    assert_eq!(failed.kind(), std::io::ErrorKind::ConnectionRefused);
}

#[tokio::test]
async fn dropping_the_tunnel_closes_its_connections() {
    let tunnel = Tunnel::start(TestDial::new(echo().await), "win-01", 5986).unwrap();
    let (user, password, address) = parts(&tunnel);
    let (mut s, _) = sign_in(&address, &user, &password).await;
    assert_eq!(connect(&mut s, "win-01", 5986).await, 0);
    drop(tunnel);
    let end = tokio::time::timeout(Duration::from_secs(5), s.read(&mut [0; 8]))
        .await
        .expect("the connection stayed open");
    assert!(matches!(end, Ok(0) | Err(_)));
    assert!(TcpStream::connect(&address).await.is_err());
}
