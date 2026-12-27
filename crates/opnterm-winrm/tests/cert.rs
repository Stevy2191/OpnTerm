// SPDX-License-Identifier: GPL-3.0-or-later
mod common;

use std::net::SocketAddr;
use std::sync::Arc;

use common::TestDial;
use opnterm_winrm::tunnel::Tunnel;
use opnterm_winrm::{WinRmError, WinRmOptions, certificate, client};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;

const CERT_A: &[u8] = include_bytes!("fixtures/a.crt.der");
const KEY_A: &[u8] = include_bytes!("fixtures/a.key.der");
const CERT_B: &[u8] = include_bytes!("fixtures/b.crt.der");
const KEY_B: &[u8] = include_bytes!("fixtures/b.key.der");

fn fingerprint(cert: &[u8]) -> String {
    Sha256::digest(cert)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A TLS server; for each connection, reports what came after the handshake.
async fn server(cert: &[u8], key: &[u8]) -> (SocketAddr, mpsc::UnboundedReceiver<Vec<u8>>) {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert.to_vec())],
            PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.to_vec())),
        )
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            if let Ok(mut tls) = acceptor.accept(tcp).await {
                let mut chunk = [0; 1024];
                if let Ok(n) = tls.read(&mut chunk).await {
                    got.extend(&chunk[..n]);
                }
            }
            tx.send(got).unwrap();
        }
    });
    (address, rx)
}

fn options(pin: Option<String>) -> WinRmOptions {
    WinRmOptions {
        address: "win-01".into(),
        port: 5986,
        https: true,
        username: "CORP\\admin".into(),
        domain: None,
        password: "made-up".into(),
        pin,
    }
}

#[tokio::test]
async fn reads_the_fingerprint_and_sends_no_http() {
    let (address, mut received) = server(CERT_A, KEY_A).await;
    let dial = TestDial::new(address);
    let seen = certificate(&*dial, "win-01").await.unwrap();
    assert_eq!(seen, fingerprint(CERT_A));
    assert_eq!(received.recv().await.unwrap(), b"");
    assert_eq!(dial.calls(), 1);
}

#[tokio::test]
async fn a_changed_certificate_gets_no_password() {
    let (address, _keep) = server(CERT_A, KEY_A).await;
    let dial = TestDial::new(address);
    let pin = certificate(&*dial, "win-01").await.unwrap();
    let (changed, mut received) = server(CERT_B, KEY_B).await;
    *dial.to.lock().unwrap() = changed;

    let options = options(Some(pin));
    let tunnel = Tunnel::start(dial.clone(), "win-01", 5986).unwrap();
    let client = client::build(&options, &tunnel).unwrap();
    let error = client::open(&client, &options, &tunnel, client::pool())
        .await
        .err();
    assert_eq!(error, Some(WinRmError::CertificateChanged));
    assert_eq!(received.recv().await.unwrap(), b"");
}

/// So the test above can't pass because nothing works at all.
#[tokio::test]
async fn the_accepted_certificate_gets_a_request() {
    let (address, mut received) = server(CERT_A, KEY_A).await;
    let options = options(Some(fingerprint(CERT_A)));
    let tunnel = Tunnel::start(TestDial::new(address), "win-01", 5986).unwrap();
    let client = client::build(&options, &tunnel).unwrap();
    let opened = client::open(&client, &options, &tunnel, client::pool()).await;
    assert!(matches!(opened.err(), Some(WinRmError::Io(_))));
    assert!(received.recv().await.unwrap().starts_with(b"POST /wsman"));
}

#[tokio::test]
async fn https_without_a_certificate_is_refused() {
    let dial = TestDial::new(([127, 0, 0, 1], 9).into());
    let tunnel = Tunnel::start(dial.clone(), "win-01", 5986).unwrap();
    assert!(client::build(&options(None), &tunnel).is_err());
    assert_eq!(dial.calls(), 0);
}

#[tokio::test]
async fn nothing_listening_is_no_answer() {
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed = free.local_addr().unwrap();
    drop(free);
    let dial = TestDial::new(closed);
    let missing = WinRmError::NoAnswer { https: true };
    assert_eq!(certificate(&*dial, "win-01").await, Err(missing.clone()));
    let options = options(Some(fingerprint(CERT_A)));
    let tunnel = Tunnel::start(dial, "win-01", 5986).unwrap();
    let client = client::build(&options, &tunnel).unwrap();
    let opened = client::open(&client, &options, &tunnel, client::pool()).await;
    assert_eq!(opened.err(), Some(missing));
}

/// The library takes an address only the way a URL writes it.
#[tokio::test]
async fn any_spelling_of_an_address_reaches_the_host() {
    for spelling in ["WIN-01", "FD00:0::1", "[fd00::1]", "::ffff:192.0.2.1"] {
        let (address, mut received) = server(CERT_A, KEY_A).await;
        let mut options = options(Some(fingerprint(CERT_A)));
        options.address = spelling.into();
        let tunnel = Tunnel::start(TestDial::new(address), spelling, 5986).unwrap();
        let client = client::build(&options, &tunnel).unwrap();
        let opened = client::open(&client, &options, &tunnel, client::pool()).await;
        let got = received.try_recv();
        assert!(got.is_ok(), "{spelling}: {:?}", opened.err());
    }
}

/// A server that answers every request with one HTTP response.
async fn http_server(response: &'static str) -> SocketAddr {
    use tokio::io::AsyncWriteExt;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let _ = tcp.read(&mut [0; 8192]).await;
            let _ = tcp.write_all(response.as_bytes()).await;
        }
    });
    address
}

#[tokio::test]
async fn a_host_without_ntlm_says_so() {
    let address = http_server(
        "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Kerberos\r\nContent-Length: 0\r\n\r\n",
    )
    .await;
    let mut options = options(None);
    (options.https, options.port) = (false, 5985);
    let tunnel = Tunnel::start(TestDial::new(address), "win-01", 5985).unwrap();
    let client = client::build(&options, &tunnel).unwrap();
    let opened = client::open(&client, &options, &tunnel, client::pool()).await;
    assert_eq!(opened.err(), Some(WinRmError::NtlmOff));
}
