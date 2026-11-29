// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_connect::{ConnectError, CredentialPrompter, Target, open, test_connection};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionInput, TermSize};
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;

const SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};

struct FakePrompter {
    creds: Option<(String, Secret)>,
    asked: AtomicUsize,
}

impl FakePrompter {
    fn new(creds: Option<(&str, &str)>) -> Arc<Self> {
        Arc::new(Self {
            creds: creds.map(|(u, p)| (u.to_string(), Secret::from(p))),
            asked: AtomicUsize::new(0),
        })
    }
}

impl Prompter for FakePrompter {
    fn keyboard_interactive(
        &self,
        _: String,
        _: String,
        _: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        Box::pin(async { None })
    }
    fn confirm_host_key(&self, _: HostKeyStatus) -> BoxFuture<'static, bool> {
        Box::pin(async { true })
    }
}

impl CredentialPrompter for FakePrompter {
    fn ask_credentials(
        &self,
        _host: &Host,
        _hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let c = self.creds.clone();
        Box::pin(async move { c })
    }
}

fn cred(kind: CredentialKind) -> Credential {
    Credential {
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "c".into(),
        username: "opnterm".into(),
        domain: None,
        kind,
    }
}

fn host(protocol: Protocol, address: &str, port: u16) -> Host {
    Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: "h".into(),
        protocol,
        address: address.into(),
        port: Some(port),
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn settings(c: ResolvedCredential) -> EffectiveSettings {
    fn v<T>(value: T) -> Sourced<T> {
        Sourced {
            value,
            source: Source::App,
        }
    }
    EffectiveSettings {
        credential: v(c),
        device_profile: v(DeviceProfile::Auto),
        route: v(Route::Direct),
        algorithms: v(AlgorithmPolicy::modern()),
        keepalive_secs: v(30),
        scrollback: v(10_000),
        font_size: v(13.0),
        log_session: v(false),
    }
}

fn remote(h: Host, c: ResolvedCredential) -> Target {
    Target::Remote {
        host: h,
        settings: settings(c),
    }
}

#[tokio::test]
async fn rdp_not_available_yet() {
    let t = remote(
        host(Protocol::Rdp, "127.0.0.1", 3389),
        ResolvedCredential::AskEveryTime,
    );
    let p = FakePrompter::new(None);
    let e = open(&t, SIZE, p.clone()).await.err().unwrap();
    assert_eq!(e, ConnectError::NotAvailableYet(Protocol::Rdp));
    assert_eq!(p.asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn missing_saved_credential_error() {
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 1),
        ResolvedCredential::MissingSaved(CredentialId::new()),
    );
    let e = open(&t, SIZE, FakePrompter::new(None)).await.err().unwrap();
    assert_eq!(e, ConnectError::MissingSavedCredential);
}

#[tokio::test]
async fn ask_every_time_cancel_never_connects() {
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 1),
        ResolvedCredential::AskEveryTime,
    );
    let p = FakePrompter::new(None);
    let e = open(&t, SIZE, p.clone()).await.err().unwrap();
    assert_eq!(e, ConnectError::Cancelled);
    assert_eq!(p.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn closed_port_is_io_error() {
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 1),
        ResolvedCredential::Saved(cred(CredentialKind::VaultPassword {
            password: Secret::from("x"),
        })),
    );
    let e = open(&t, SIZE, FakePrompter::new(None)).await.err().unwrap();
    assert!(
        matches!(e, ConnectError::Ssh(_) | ConnectError::Io(_)),
        "{e:?}"
    );
}

#[tokio::test]
async fn local_opens_shell() {
    let mut o = open(&Target::Local, SIZE, FakePrompter::new(None))
        .await
        .unwrap();
    assert!(o.new_known_host.is_none());
    o.session
        .input
        .send(SessionInput::Data("echo o''k\n".into()))
        .await
        .unwrap();
    let mut out = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !out.contains("ok") {
        match tokio::time::timeout_at(deadline, o.session.events.recv()).await {
            Ok(Some(SessionEvent::Data(d))) => out.push_str(&String::from_utf8_lossy(&d)),
            other => panic!("unexpected {other:?}; got {out:?}"),
        }
    }
    let _ = o.session.input.send(SessionInput::Close).await;
}

fn pw_target(port: u16, pw: &str) -> Target {
    remote(
        host(Protocol::Ssh, "127.0.0.1", port),
        ResolvedCredential::Saved(cred(CredentialKind::VaultPassword {
            password: Secret::from(pw),
        })),
    )
}

#[tokio::test]
#[ignore = "needs docker"]
async fn saved_password_ssh_opens() {
    let mut o = open(&pw_target(2222, "opnterm"), SIZE, FakePrompter::new(None))
        .await
        .unwrap();
    assert!(o.new_known_host.is_some());
    o.session
        .input
        .send(SessionInput::Data("echo o''k\n".into()))
        .await
        .unwrap();
    let mut out = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !out.contains("ok") {
        match tokio::time::timeout_at(deadline, o.session.events.recv()).await {
            Ok(Some(SessionEvent::Data(d))) => out.push_str(&String::from_utf8_lossy(&d)),
            other => panic!("unexpected {other:?}; got {out:?}"),
        }
    }
    let _ = o.session.input.send(SessionInput::Close).await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn ask_every_time_ssh_opens_and_test_connection() {
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 2222),
        ResolvedCredential::AskEveryTime,
    );
    let p = FakePrompter::new(Some(("opnterm", "opnterm")));
    test_connection(&t, p.clone()).await.unwrap();
    assert_eq!(p.asked.load(Ordering::SeqCst), 1);

    let bad = FakePrompter::new(Some(("opnterm", "nope")));
    let e = test_connection(&t, bad).await.err().unwrap();
    assert_eq!(
        e,
        ConnectError::Ssh(opnterm_ssh::client::SshError::AuthFailed)
    );
}

#[tokio::test]
#[ignore = "needs docker"]
async fn telnet_opens() {
    let t = remote(
        host(Protocol::Telnet, "127.0.0.1", 2323),
        ResolvedCredential::AskEveryTime,
    );
    let p = FakePrompter::new(None);
    let o = open(&t, SIZE, p.clone()).await.unwrap();
    assert_eq!(p.asked.load(Ordering::SeqCst), 0);
    let _ = o.session.input.send(SessionInput::Close).await;
    test_connection(&t, p).await.unwrap();
}
