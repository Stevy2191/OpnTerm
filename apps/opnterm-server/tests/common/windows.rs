// SPDX-License-Identifier: AGPL-3.0-or-later
//! A TLS listener on 127.0.0.1 in place of a Windows host: it has a
//! certificate, and answers every request with a server error. Enough for
//! all that happens before signing in.

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const CERT: &[u8] = include_bytes!("../../../../crates/opnterm-winrm/tests/fixtures/a.crt.der");
const KEY: &[u8] = include_bytes!("../../../../crates/opnterm-winrm/tests/fixtures/a.key.der");

pub struct Windows {
    pub port: u16,
    /// Its certificate's SHA-256.
    pub fingerprint: String,
    /// Requests it got: something was sent after the certificate.
    requests: Arc<AtomicUsize>,
}

impl Windows {
    pub fn start() -> Windows {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(CERT.to_vec())],
                PrivateKeyDer::from(PrivatePkcs8KeyDer::from(KEY.to_vec())),
            )
            .unwrap();
        let config = Arc::new(config);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let (config, count) = (config.clone(), count.clone());
                std::thread::spawn(move || {
                    let tls = ServerConnection::new(config).unwrap();
                    let mut s = StreamOwned::new(tls, c);
                    if matches!(s.read(&mut [0; 4096]), Ok(n) if n > 0) {
                        count.fetch_add(1, Ordering::SeqCst);
                        let _ = s.write_all(
                            b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                });
            }
        });
        Windows {
            port,
            fingerprint: Sha256::digest(CERT)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            requests,
        }
    }

    pub fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}
