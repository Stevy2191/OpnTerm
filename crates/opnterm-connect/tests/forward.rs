// SPDX-License-Identifier: GPL-3.0-or-later
//! Port forwards against the Docker SSH server (`tests/fixtures`). The
//! service reached through them is that container's own sshd on
//! 127.0.0.1:2222, which answers with an `SSH-2.0-` banner. These tests
//! never use sshd-pausable: it is only for the dropped-connection test.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_connect::{CredentialPrompter, ForwardWatch, Opened, Target, open};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::forward::{ForwardState, ForwardStatus, NOT_APPROVED, PortForward};
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionInput, TermSize};
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};
/// The container's sshd, as the server sees it.
const INSIDE_PORT: u16 = 2222;

/// Trusts the host key; never asked for credentials (they are saved).
struct Trusting;

impl Prompter for Trusting {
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

impl CredentialPrompter for Trusting {
    fn ask_credentials(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }
    /// Forwards that need approval were approved before.
    fn forward_trusted(&self, _: HostId, _: &PortForward) -> bool {
        true
    }
}

/// Trusts the host key; refuses to start forwards that need approval and
/// records what it was asked about.
#[derive(Default)]
struct Refusing {
    asked: std::sync::Mutex<Vec<Vec<PortForward>>>,
}

impl Prompter for Refusing {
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

impl CredentialPrompter for Refusing {
    fn ask_credentials(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }
    fn approve_forwards(
        &self,
        host_name: &str,
        _: HostId,
        forwards: &[PortForward],
    ) -> BoxFuture<'static, bool> {
        assert_eq!(host_name, "h");
        self.asked.lock().unwrap().push(forwards.to_vec());
        Box::pin(async { false })
    }
}

fn target(forwards: Vec<PortForward>) -> Target {
    fn v<T>(value: T) -> Sourced<T> {
        Sourced {
            value,
            source: Source::App,
        }
    }
    let credential = Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "c".into(),
        username: "opnterm".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: Secret::from("opnterm"),
        },
    };
    Target::Remote {
        host: Host {
            id: HostId::new(),
            workspace: WorkspaceId::new(),
            folder: None,
            name: "h".into(),
            protocol: Protocol::Ssh,
            address: "127.0.0.1".into(),
            port: Some(2222),
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        },
        settings: EffectiveSettings {
            credential: v(ResolvedCredential::Saved(credential)),
            device_profile: v(DeviceProfile::Auto),
            route: v(Route::Direct),
            algorithms: v(AlgorithmPolicy::modern()),
            keepalive_secs: v(30),
            scrollback: v(10_000),
            font_size: v(13.0),
            log_session: v(false),
            tmux: v(false),
            sudo_autofill: v(false),
            metrics: v(true),
            jump_host: v(None),
            serial_line: v(Default::default()),
            proxy_command: v(None),
            network: v(None),
            ignore_mounts: v(Vec::new()),
            keepalive_max_misses: v(3),
            agent_forwarding: v(false),
            use_agent: v(false),
            command_history: v(true),
            on_drop: v(opnterm_core::model::OnDrop::ShowReconnect),
            on_exit: v(opnterm_core::model::OnExit::CloseTab),
            startup_snippet: v(None),
            config_save: v(None),
            su_autofill: v(false),
            status_check_secs: v(None),
            main_mount: v(None),
            container_alerts: v(true),
            job_alerts: v(false),
        },
        known_hosts: Vec::new(),
        command: None,
        forwards,
        jumps: Ok(Vec::new()),
        dialer: Default::default(),
    }
}

async fn open_with(forwards: Vec<PortForward>) -> Opened {
    open(&target(forwards), SIZE, Arc::new(Trusting))
        .await
        .expect("connect to the Docker sshd on 2222")
}

fn free_port() -> u16 {
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn wait_for(watch: &mut ForwardWatch, f: impl Fn(&[ForwardStatus]) -> bool) {
    tokio::time::timeout(Duration::from_secs(10), watch.wait_for(|s| f(s)))
        .await
        .expect("forward state not reached")
        .expect("forwards gone");
}

/// Reads the start of what the service sends.
async fn banner(mut s: TcpStream) -> String {
    let mut buf = [0u8; 8];
    tokio::time::timeout(Duration::from_secs(10), s.read_exact(&mut buf))
        .await
        .expect("no banner")
        .expect("read banner");
    String::from_utf8_lossy(&buf).into_owned()
}

/// Asks the SOCKS forward on `port` for `host:dest`; returns the reply code.
async fn socks(port: u16, host: &str, dest: u16) -> (TcpStream, u8) {
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    c.write_all(&[5, 1, 0]).await.unwrap();
    let mut m = [0u8; 2];
    c.read_exact(&mut m).await.unwrap();
    assert_eq!(m, [5, 0]);
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&dest.to_be_bytes());
    c.write_all(&req).await.unwrap();
    let mut rep = [0u8; 10];
    c.read_exact(&mut rep).await.unwrap();
    (c, rep[1])
}

#[tokio::test]
#[ignore = "needs docker"]
async fn local_and_socks_forwards_reach_a_service_on_the_server() {
    let (local, proxy) = (free_port(), free_port());
    let o = open_with(vec![
        PortForward::local(local, "127.0.0.1", INSIDE_PORT),
        PortForward::socks(proxy),
    ])
    .await;
    let mut watch = o.forwards.clone().expect("forwards running");
    wait_for(&mut watch, |s| {
        s.iter().all(|f| f.state == ForwardState::Listening)
    })
    .await;

    let c = TcpStream::connect((Ipv4Addr::LOCALHOST, local))
        .await
        .unwrap();
    wait_for(&mut watch, |s| s[0].connections == 1).await;
    assert_eq!(banner(c).await, "SSH-2.0-");
    wait_for(&mut watch, |s| s[0].connections == 0).await;

    // "localhost" is resolved by the server: it is the container itself.
    let (c, code) = socks(proxy, "localhost", INSIDE_PORT).await;
    assert_eq!(code, 0);
    assert_eq!(banner(c).await, "SSH-2.0-");

    // Nothing listens on port 1 inside the container.
    let (_c, code) = socks(proxy, "127.0.0.1", 1).await;
    assert_eq!(code, 5, "connection refused");
    wait_for(&mut watch, |s| {
        s[1].last_error.as_deref() == Some("the server could not connect to 127.0.0.1:1")
    })
    .await;
    let _ = o.session.input.send(SessionInput::Close).await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn a_port_in_use_fails_only_that_forward() {
    let taken = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    let good = free_port();
    let mut o = open_with(vec![
        PortForward::local(taken_port, "127.0.0.1", INSIDE_PORT),
        PortForward::local(good, "127.0.0.1", INSIDE_PORT),
    ])
    .await;
    let watch = o.forwards.clone().unwrap();
    let states: Vec<ForwardState> = watch.borrow().iter().map(|s| s.state.clone()).collect();
    assert_eq!(
        states,
        [
            ForwardState::Failed(format!("port {taken_port} is already in use")),
            ForwardState::Listening,
        ]
    );
    let c = TcpStream::connect((Ipv4Addr::LOCALHOST, good))
        .await
        .unwrap();
    assert_eq!(banner(c).await, "SSH-2.0-");
    // The shell still works.
    o.session
        .input
        .send(SessionInput::Data(b"echo fwd-$((40+2))\n".to_vec().into()))
        .await
        .unwrap();
    let mut out = Vec::new();
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(ev) = o.session.events.recv().await {
            if let opnterm_core::session::SessionEvent::Data(d) = ev {
                out.extend_from_slice(&d);
                if String::from_utf8_lossy(&out).contains("fwd-42") {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(found, Ok(true));
    let _ = o.session.input.send(SessionInput::Close).await;
    drop(taken);
}

#[tokio::test]
#[ignore = "needs docker"]
async fn closing_the_tab_frees_the_port() {
    let port = free_port();
    let o = open_with(vec![PortForward::local(port, "127.0.0.1", INSIDE_PORT)]).await;
    let mut watch = o.forwards.clone().unwrap();
    wait_for(&mut watch, |s| s[0].state == ForwardState::Listening).await;
    let mut open_conn = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    wait_for(&mut watch, |s| s[0].connections == 1).await;

    // Closing a tab drops its session handle.
    drop(o.session);
    wait_for(&mut watch, |s| s[0].state == ForwardState::Stopped).await;
    // The watch closes once everything has stopped.
    tokio::time::timeout(Duration::from_secs(10), async {
        while watch.changed().await.is_ok() {}
    })
    .await
    .expect("forwards did not finish");

    // The forwarded connection was closed (the banner may still be there).
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), open_conn.read_to_end(&mut rest))
        .await
        .expect("connection still open");
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("port freed");
}

/// Echoes every connection on this computer; returns its port.
async fn echo_here() -> u16 {
    let l = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = c.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

#[tokio::test]
#[ignore = "needs docker"]
async fn remote_forward_brings_server_connections_back_here() {
    let echo = echo_here().await;
    // A port inside the container (its own network: any number is free).
    let server_port = 20_000 + free_port() % 20_000;
    // A local forward to that server port makes the round trip from here:
    // this computer -> server:server_port -> back to this computer's echo.
    let local = free_port();
    let o = open_with(vec![
        PortForward::remote(server_port, "127.0.0.1", echo),
        PortForward::local(local, "127.0.0.1", server_port),
        // sshd itself listens on 2222 there.
        PortForward::remote(INSIDE_PORT, "127.0.0.1", echo),
    ])
    .await;
    let mut watch = o.forwards.clone().expect("forwards running");
    let states: Vec<ForwardState> = watch.borrow().iter().map(|s| s.state.clone()).collect();
    assert_eq!(
        states,
        [
            ForwardState::Listening,
            ForwardState::Listening,
            ForwardState::Failed(opnterm_ssh::forward::remote_refused(INSIDE_PORT)),
        ]
    );

    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, local))
        .await
        .unwrap();
    c.write_all(b"round trip").await.unwrap();
    let mut buf = [0u8; 10];
    tokio::time::timeout(Duration::from_secs(10), c.read_exact(&mut buf))
        .await
        .expect("no echo")
        .unwrap();
    assert_eq!(&buf, b"round trip");
    wait_for(&mut watch, |s| s[0].connections == 1).await;
    drop(c);
    wait_for(&mut watch, |s| s[0].connections == 0).await;

    // Closing the tab closes the server port: the local forward then finds
    // nothing listening there.
    drop(o.session);
    wait_for(&mut watch, |s| s[0].state == ForwardState::Stopped).await;
    let again = open_with(vec![PortForward::local(local, "127.0.0.1", server_port)]).await;
    let mut w2 = again.forwards.clone().unwrap();
    wait_for(&mut w2, |s| s[0].state == ForwardState::Listening).await;
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, local))
        .await
        .unwrap();
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), c.read_to_end(&mut rest)).await;
    assert!(rest.is_empty());
    wait_for(&mut w2, |s| {
        s[0].last_error.as_deref()
            == Some(&format!(
                "the server could not connect to 127.0.0.1:{server_port}"
            ))
    })
    .await;
    let _ = again.session.input.send(SessionInput::Close).await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn forwards_that_open_the_network_start_only_when_approved() {
    let echo = echo_here().await;
    let (plain, open_port, server_port) = (free_port(), free_port(), 20_000 + free_port() % 20_000);
    let mut open_fwd = PortForward::local(open_port, "127.0.0.1", INSIDE_PORT);
    open_fwd.allow_others = true;
    let remote = PortForward::remote(server_port, "127.0.0.1", echo);
    let refusing = Arc::new(Refusing::default());
    let o = open(
        &target(vec![
            PortForward::local(plain, "127.0.0.1", INSIDE_PORT),
            open_fwd.clone(),
            remote.clone(),
        ]),
        SIZE,
        refusing.clone(),
    )
    .await
    .expect("connect to the Docker sshd on 2222");
    // Asked once, about the two that need approval.
    assert_eq!(
        *refusing.asked.lock().unwrap(),
        vec![vec![open_fwd, remote]]
    );
    let watch = o.forwards.clone().unwrap();
    let states: Vec<ForwardState> = watch.borrow().iter().map(|s| s.state.clone()).collect();
    assert_eq!(
        states,
        [
            ForwardState::Listening,
            ForwardState::Failed(NOT_APPROVED.into()),
            ForwardState::Failed(NOT_APPROVED.into()),
        ]
    );
    // The plain forward works; the refused one opened nothing here.
    let c = TcpStream::connect((Ipv4Addr::LOCALHOST, plain))
        .await
        .unwrap();
    assert_eq!(banner(c).await, "SSH-2.0-");
    assert!(std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, open_port)).is_ok());
    let _ = o.session.input.send(SessionInput::Close).await;
}
