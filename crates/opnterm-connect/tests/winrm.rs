// SPDX-License-Identifier: GPL-3.0-or-later
//! Connecting to PowerShell hosts, against a TLS listener that is not
//! Windows: up to the first request, which it never answers well.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use opnterm_connect::script::{ScriptEnd, run_host_script};
use opnterm_connect::{
    ConnectError, CredentialPrompter, NeverPrompt, Target, WinRmError, test_connection,
};
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, resolve};
use opnterm_core::jump::JumpHop;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::scripts::{ScriptKind, new_script};
use opnterm_core::secret::Secret;
use opnterm_run::host::PlanError;
use opnterm_ssh::client::{Prompter, SshError};
use opnterm_ssh::known_hosts::HostKeyStatus;
use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

const CERT: &[u8] = include_bytes!("../../opnterm-winrm/tests/fixtures/a.crt.der");
const KEY: &[u8] = include_bytes!("../../opnterm-winrm/tests/fixtures/a.key.der");

/// Says yes or no to certificates and passwords, and records the questions.
struct Person {
    yes: bool,
    asked: Mutex<Vec<HostKeyStatus>>,
    verified: Mutex<Vec<KnownHostEntry>>,
    logins: Mutex<Vec<Option<String>>>,
}

fn person(yes: bool) -> Arc<Person> {
    Arc::new(Person {
        yes,
        asked: Mutex::default(),
        verified: Mutex::default(),
        logins: Mutex::default(),
    })
}

impl Prompter for Person {
    fn keyboard_interactive(
        &self,
        _: String,
        _: String,
        _: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        Box::pin(async { None })
    }
    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool> {
        self.asked.lock().unwrap().push(status);
        let yes = self.yes;
        Box::pin(async move { yes })
    }
    fn host_key_verified(&self, entry: &KnownHostEntry) {
        self.verified.lock().unwrap().push(entry.clone());
    }
}

impl CredentialPrompter for Person {
    fn ask_credentials(
        &self,
        _: &Host,
        hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        self.logins.lock().unwrap().push(hint);
        let login = self
            .yes
            .then(|| ("CORP\\admin".to_string(), Secret::from("made-up")));
        Box::pin(async move { login })
    }
}

/// What a listener got on each connection: who called, and the first bytes
/// (inside TLS for HTTPS).
type Got = Arc<Mutex<Vec<(SocketAddr, Vec<u8>)>>>;

/// Answers every request with a server error.
async fn listener(https: bool) -> (u16, Got) {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(CERT.to_vec())],
            PrivateKeyDer::from(PrivatePkcs8KeyDer::from(KEY.to_vec())),
        )
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = Got::default();
    let keep = got.clone();
    tokio::spawn(async move {
        loop {
            let (tcp, from) = listener.accept().await.unwrap();
            let bytes = if https {
                match acceptor.accept(tcp).await {
                    Ok(tls) => serve(tls).await,
                    Err(_) => Vec::new(),
                }
            } else {
                serve(tcp).await
            };
            keep.lock().unwrap().push((from, bytes));
        }
    });
    (port, got)
}

async fn serve(mut stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin) -> Vec<u8> {
    let mut chunk = vec![0; 1024];
    let n = stream.read(&mut chunk).await.unwrap_or(0);
    chunk.truncate(n);
    let answer = b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let _ = stream.write_all(answer).await;
    let _ = stream.shutdown().await;
    chunk
}

fn workspace() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Lab".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn credential(kind: CredentialKind) -> CredentialChoice {
    CredentialChoice::Own(Box::new(Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "c".into(),
        username: "admin".into(),
        domain: None,
        kind,
    }))
}

fn windows(port: u16) -> Host {
    let settings = HostSettings {
        credential: credential(CredentialKind::VaultPassword {
            password: "made-up".into(),
        }),
        ..Default::default()
    };
    Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: "win-01".into(),
        protocol: Protocol::WinRm,
        address: "127.0.0.1".into(),
        port: Some(port),
        order_key: OrderKey::first(),
        settings,
    }
}

fn settings(host: &Host) -> EffectiveSettings {
    resolve(host, &[], &workspace(), &[])
}

fn target(host: Host, known_hosts: Vec<KnownHostEntry>, jumps: Vec<JumpHop>) -> Target {
    Target::Remote {
        settings: settings(&host),
        host,
        known_hosts,
        command: None,
        forwards: Vec::new(),
        jumps: Ok(jumps),
        dialer: Default::default(),
    }
}

fn requests(got: &Got) -> usize {
    let got = got.lock().unwrap();
    got.iter().filter(|(_, b)| b.starts_with(b"POST")).count()
}

#[tokio::test]
async fn an_unknown_certificate_is_asked_about_and_no_sends_nothing() {
    let (port, got) = listener(true).await;
    let no = person(false);
    let error = test_connection(&target(windows(port), vec![], vec![]), no.clone())
        .await
        .unwrap_err();
    assert_eq!(error, ConnectError::Ssh(SshError::HostKeyRejected));
    let asked = no.asked.lock().unwrap().clone();
    let [
        HostKeyStatus::Unknown {
            host,
            port: at,
            algorithm,
            fingerprint,
            other_key_types,
        },
    ] = &asked[..]
    else {
        panic!("{asked:?}");
    };
    assert_eq!((host.as_str(), *at), ("127.0.0.1", port));
    assert_eq!(algorithm, "x509-sha256");
    assert_eq!(fingerprint.len(), 64);
    assert!(other_key_types.is_empty());
    assert!(no.verified.lock().unwrap().is_empty());
    assert_eq!(requests(&got), 0);
}

#[tokio::test]
async fn a_trusted_certificate_is_reported_before_signing_in_and_not_asked_again() {
    let (port, got) = listener(true).await;
    let yes = person(true);
    let error = test_connection(&target(windows(port), vec![], vec![]), yes.clone())
        .await
        .unwrap_err();
    assert!(matches!(error, ConnectError::WinRm(_)), "{error:?}");
    let saved = yes.verified.lock().unwrap().clone();
    assert_eq!(saved.len(), 1);
    let before = requests(&got);
    assert!(before > 0);

    let again = person(false);
    let error = test_connection(&target(windows(port), saved, vec![]), again.clone())
        .await
        .unwrap_err();
    assert!(matches!(error, ConnectError::WinRm(_)), "{error:?}");
    assert!(again.asked.lock().unwrap().is_empty());
    assert!(requests(&got) > before);
}

#[tokio::test]
async fn a_changed_certificate_is_a_changed_key() {
    let (port, got) = listener(true).await;
    let old = KnownHostEntry {
        host: "127.0.0.1".into(),
        port,
        algorithm: "x509-sha256".into(),
        fingerprint_sha256: "00".repeat(32),
    };
    let yes = person(true);
    let error = test_connection(&target(windows(port), vec![old], vec![]), yes.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(&error, ConnectError::Ssh(SshError::HostKeyMismatch { expected, .. })
            if *expected == "00".repeat(32)),
        "{error:?}"
    );
    assert!(yes.asked.lock().unwrap().is_empty());
    assert_eq!(requests(&got), 0);
    // In words, for the phone and script runs.
    let words = opnterm_connect::winrm_error_text(&error);
    assert!(words.contains("different certificate"), "{words}");
    assert!(!words.contains("host key"), "{words}");
}

#[tokio::test]
async fn http_asks_nothing_about_certificates() {
    let (port, got) = listener(false).await;
    let mut host = windows(port);
    host.settings.winrm = WinRmLink::Http;
    let no = person(false);
    let error = test_connection(&target(host, vec![], vec![]), no.clone())
        .await
        .unwrap_err();
    assert!(matches!(error, ConnectError::WinRm(_)), "{error:?}");
    assert!(no.asked.lock().unwrap().is_empty());
    assert!(requests(&got) > 0);
}

#[tokio::test]
async fn nothing_listening_says_so() {
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let error = test_connection(&target(windows(port), vec![], vec![]), person(true))
        .await
        .unwrap_err();
    let missing = WinRmError::NoAnswer { https: true };
    assert_eq!(error, ConnectError::WinRm(missing));
}

#[tokio::test]
async fn a_missing_password_is_asked_for_and_a_key_is_refused() {
    let (port, got) = listener(true).await;
    let mut host = windows(port);
    host.settings.credential = credential(CredentialKind::VaultPassword {
        password: "".into(),
    });
    let no = person(false);
    let error = test_connection(&target(host.clone(), vec![], vec![]), no.clone())
        .await
        .unwrap_err();
    assert_eq!(error, ConnectError::Cancelled);
    assert_eq!(*no.logins.lock().unwrap(), [Some("admin".to_string())]);

    host.settings.credential = credential(CredentialKind::VaultKey {
        private_key: "made up".into(),
        passphrase: None,
    });
    let error = test_connection(&target(host, vec![], vec![]), person(true))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "PowerShell hosts sign in with a password."
    );
    assert!(got.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_proxy_command_and_a_shared_host_are_refused() {
    let (port, got) = listener(true).await;
    let mut host = windows(port);
    host.settings.proxy_command = Inheritable::Value(Some("nc %h %p".into()));
    let error = test_connection(&target(host, vec![], vec![]), person(true))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "PowerShell hosts can't use a proxy command yet. In the host's settings, set Proxy command to None."
    );

    let mut host = windows(port);
    host.workspace = WorkspaceId(opnterm_proto::sharing::guest_workspace(HostId::new().0));
    let error = test_connection(&target(host, vec![], vec![]), person(true))
        .await
        .unwrap_err();
    assert_eq!(error, ConnectError::ServerOnly);
    assert!(got.lock().unwrap().is_empty());
}

/// A jump host that connects on to wherever it is asked, and records from
/// which of its own addresses.
#[derive(Clone, Default)]
struct Jump(Arc<Mutex<Vec<SocketAddr>>>);

impl russh::server::Handler for Jump {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        _: &str,
        _: &str,
    ) -> Result<russh::server::Auth, Self::Error> {
        Ok(russh::server::Auth::Accept)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: russh::Channel<russh::server::Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: russh::server::ChannelOpenHandle,
        _: &mut russh::server::Session,
    ) -> Result<(), Self::Error> {
        let Ok(mut to) = TcpStream::connect((host, port as u16)).await else {
            return Ok(());
        };
        self.0.lock().unwrap().push(to.local_addr().unwrap());
        reply.accept().await;
        tokio::spawn(async move {
            let mut from = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
        });
        Ok(())
    }
}

async fn jump_host() -> (JumpHop, Jump, Arc<Mutex<usize>>) {
    let pair = KeypairData::Ed25519(Ed25519Keypair::from_seed(&[7; 32]));
    let config = Arc::new(russh::server::Config {
        keys: vec![PrivateKey::new(pair, "test").unwrap()],
        ..Default::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (jump, signed_in) = (Jump::default(), Arc::new(Mutex::new(0)));
    let (handler, count) = (jump.clone(), signed_in.clone());
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            *count.lock().unwrap() += 1;
            let (config, handler) = (config.clone(), handler.clone());
            tokio::spawn(async move {
                if let Ok(s) = russh::server::run_stream(config, tcp, handler).await {
                    let _ = s.await;
                }
            });
        }
    });
    let mut host = windows(port);
    (host.name, host.protocol) = ("bastion".into(), Protocol::Ssh);
    let hop = JumpHop {
        settings: settings(&host),
        host,
    };
    (hop, jump, signed_in)
}

#[tokio::test]
async fn every_connection_comes_from_the_jump_host() {
    let (port, got) = listener(true).await;
    let (hop, jump, signed_in) = jump_host().await;
    let error = test_connection(&target(windows(port), vec![], vec![hop]), person(true))
        .await
        .unwrap_err();
    assert!(matches!(error, ConnectError::WinRm(_)), "{error:?}");
    let callers: Vec<SocketAddr> = got.lock().unwrap().iter().map(|(from, _)| *from).collect();
    // The certificate, then the sign-in.
    assert!(callers.len() >= 2, "{callers:?}");
    assert_eq!(callers, *jump.0.lock().unwrap());
    assert_eq!(*signed_in.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_jump_host_that_gets_no_further_is_named() {
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let (hop, ..) = jump_host().await;
    let error = test_connection(&target(windows(port), vec![], vec![hop]), person(true))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, ConnectError::Jump { host, .. } if host == "bastion"),
        "{error:?}"
    );
}

/// Runs a PowerShell script on `target`: how it ended.
async fn script(target: &Target, sudo: bool, stopped: bool) -> ScriptEnd {
    let mut script = new_script(WorkspaceId::new(), "s", ScriptKind::PowerShell);
    script.body = "Get-Date".into();
    let (_keep, stop) = tokio::sync::watch::channel(stopped);
    let sudo = sudo.then(|| zeroize::Zeroizing::new("made-up".to_string()));
    let prompter = Arc::new(NeverPrompt::new());
    let values = Default::default();
    run_host_script(
        target,
        prompter,
        &script,
        &values,
        sudo.as_ref(),
        "ab12cd34",
        |_| {},
        stop,
    )
    .await
}

#[tokio::test]
async fn a_script_asks_nothing() {
    let (port, got) = listener(true).await;
    // No login saved.
    let mut nobody = windows(port);
    nobody.settings = HostSettings::default();
    let to = target(nobody, vec![], vec![]);
    let ScriptEnd::Failed(why) = script(&to, false, false).await else {
        panic!("it ran");
    };
    assert!(!why.is_empty());
    assert_eq!(requests(&got), 0);

    // A login, and a certificate nobody has trusted.
    let to = target(windows(port), vec![], vec![]);
    let ScriptEnd::Failed(why) = script(&to, false, false).await else {
        panic!("it ran");
    };
    assert!(why.contains("certificate isn't trusted yet"), "{why}");
    assert_eq!(requests(&got), 0);

    assert_eq!(
        script(&to, true, false).await,
        ScriptEnd::Failed(PlanError::SudoOnWindows.to_string())
    );
    assert_eq!(script(&to, false, true).await, ScriptEnd::Cancelled);
}
