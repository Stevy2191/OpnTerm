// SPDX-License-Identifier: AGPL-3.0-or-later
//! A TLS listener on 127.0.0.1 in place of a Windows host: it has a
//! certificate, and answers every request with a server error, or refuses
//! every login. Enough for all that happens up to signing in.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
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
    /// Logins it refused.
    refused: Arc<AtomicUsize>,
}

/// Reads one request: its headers.
fn request(s: &mut impl Read) -> Option<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        s.read_exact(&mut b).ok()?;
        head.push(b[0]);
    }
    let head = String::from_utf8(head).ok()?;
    let length = head.lines().find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse().ok())?
    });
    s.read_exact(&mut vec![0; length.unwrap_or(0)]).ok()?;
    Some(head)
}

/// Refuses the login of every NTLM sign-in on `s`, and counts them.
fn refuse(s: &mut (impl Read + Write), refused: &AtomicUsize) {
    // "NTLMSSP", type 2: no target, NTLM with session security, a challenge.
    let mut challenge = b"NTLMSSP\0\x02\0\0\0".to_vec();
    challenge.extend([0; 8]);
    challenge.extend(0xE288_8235u32.to_le_bytes());
    challenge.extend([7; 8]);
    challenge.extend([0; 24]);
    let challenge = STANDARD.encode(challenge);
    while let Some(head) = request(s) {
        let token = head.lines().find_map(|l| {
            let (name, value) = l.split_once(':')?;
            name.eq_ignore_ascii_case("authorization").then_some(())?;
            STANDARD.decode(value.trim().split_once(' ')?.1).ok()
        });
        let offer = match token.as_deref().and_then(|t| t.get(8)) {
            Some(1) => format!("Negotiate {challenge}"),
            Some(3) => {
                refused.fetch_add(1, Ordering::SeqCst);
                "Negotiate".into()
            }
            _ => "Negotiate".into(),
        };
        let answer = format!(
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: {offer}\r\nContent-Length: 0\r\n\r\n"
        );
        if s.write_all(answer.as_bytes())
            .and_then(|()| s.flush())
            .is_err()
        {
            return;
        }
    }
}

impl Windows {
    pub fn start() -> Windows {
        Self::with(false)
    }

    /// Refuses every login.
    #[allow(dead_code)]
    pub fn refusing() -> Windows {
        Self::with(true)
    }

    fn with(refusing: bool) -> Windows {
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
        let refused = Arc::new(AtomicUsize::new(0));
        let logins = refused.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let (config, count) = (config.clone(), count.clone());
                let logins = logins.clone();
                std::thread::spawn(move || {
                    let tls = ServerConnection::new(config).unwrap();
                    let mut s = StreamOwned::new(tls, c);
                    if refusing {
                        return refuse(&mut s, &logins);
                    }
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
            refused,
        }
    }

    #[allow(dead_code)]
    pub fn refused(&self) -> usize {
        self.refused.load(Ordering::SeqCst)
    }

    pub fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}
