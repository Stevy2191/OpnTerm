// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading a WinRM listener's certificate, so a person can accept it.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_rustls::TlsConnector;

use crate::error::no_answer;
use crate::{Dial, WinRmError};

/// The known-hosts algorithm of a certificate. The entry's fingerprint is the
/// certificate's SHA-256 in lower-case hex.
pub const CERT_ALGORITHM: &str = "x509-sha256";

const TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Accepts any certificate and keeps its fingerprint. The server still has to
/// prove that it holds the certificate's key.
#[derive(Debug)]
struct Recorder {
    provider: Arc<CryptoProvider>,
    seen: Mutex<Option<String>>,
}

impl ServerCertVerifier for Recorder {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(hex(&Sha256::digest(end_entity)));
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Reads the listener's certificate and sends nothing else. Gives its
/// SHA-256, 64 lower-case hex digits.
pub async fn certificate(dial: &dyn Dial, address: &str) -> Result<String, WinRmError> {
    tokio::time::timeout(TIMEOUT, read(dial, address))
        .await
        .unwrap_or(Err(WinRmError::NoAnswer { https: true }))
}

async fn read(dial: &dyn Dial, address: &str) -> Result<String, WinRmError> {
    let io = |text: String| WinRmError::Io(text);
    let name = ServerName::try_from(crate::tunnel::bare(address).to_owned())
        .map_err(|_| io(format!("{address} is not a host name or an IP address.")))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let recorder = Arc::new(Recorder {
        provider: provider.clone(),
        seen: Mutex::new(None),
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| io(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(recorder.clone())
        .with_no_client_auth();
    let stream = dial.dial().await.map_err(|e| {
        if no_answer(&e) {
            WinRmError::NoAnswer { https: true }
        } else {
            io(e.to_string())
        }
    })?;
    let mut tls = TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await
        .map_err(|e| io(format!("The host's certificate can't be read: {e}")))?;
    // Only a goodbye; the certificate is already known.
    let _ = tls.shutdown().await;
    let seen = recorder
        .seen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    seen.ok_or_else(|| io("The host showed no certificate.".into()))
}
