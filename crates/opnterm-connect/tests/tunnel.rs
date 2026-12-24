// SPDX-License-Identifier: GPL-3.0-or-later
//! Tunnels against the Docker SSH server (`tests/fixtures`), reached through
//! a local relay that a test can cut, so a dropped connection is simulated
//! without pausing a shared container. The forwarded service is that
//! container's own sshd (it answers with an `SSH-2.0-` banner).

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_connect::{CredentialPrompter, Fetched, Target, TargetSource, TunnelHandle, tunnel};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::forward::{ForwardState, PortForward, TunnelPhase, TunnelReport};
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// The container's sshd, as the server sees it, and as this computer does.
const INSIDE_PORT: u16 = 2222;
const SERVER: (Ipv4Addr, u16) = (Ipv4Addr::LOCALHOST, 2222);

/// Relays connections to the Docker sshd until cut.
struct Relay {
    port: u16,
    open: Arc<Mutex<Vec<JoinHandle<()>>>>,
    refuse: Arc<Mutex<bool>>,
    _accept: JoinHandle<()>,
}

impl Relay {
    async fn start() -> Relay {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let open = Arc::new(Mutex::new(Vec::new()));
        let refuse = Arc::new(Mutex::new(false));
        let (o, r) = (open.clone(), refuse.clone());
        let accept = tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                if *r.lock().unwrap() {
                    drop(client);
                    continue;
                }
                let relay = tokio::spawn(async move {
                    if let Ok(mut server) = TcpStream::connect(SERVER).await {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                    }
                });
                o.lock().unwrap().push(relay);
            }
        });
        Relay {
            port,
            open,
            refuse,
            _accept: accept,
        }
    }

    /// Drops every relayed connection, like a network that went away.
    fn cut(&self) {
        for t in self.open.lock().unwrap().drain(..) {
            t.abort();
        }
    }

    /// While true, new connections are closed at once (the server is down).
    fn refuse(&self, on: bool) {
        *self.refuse.lock().unwrap() = on;
    }
}

/// Answers every question the first sign-in may ask, and remembers the host
/// key it trusted (the app saves it; the next target includes it).
struct Trusting {
    trusted: Arc<Mutex<Vec<KnownHostEntry>>>,
}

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
    fn host_key_verified(&self, entry: &KnownHostEntry) {
        self.trusted.lock().unwrap().push(entry.clone());
    }
}

impl CredentialPrompter for Trusting {
    fn ask_credentials(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { Some(("opnterm".into(), Secret::from("opnterm"))) })
    }
}

fn target(
    port: u16,
    credential: ResolvedCredential,
    known_hosts: Vec<KnownHostEntry>,
    forwards: Vec<PortForward>,
) -> Target {
    fn v<T>(value: T) -> Sourced<T> {
        Sourced {
            value,
            source: Source::App,
        }
    }
    Target::Remote {
        host: Host {
            id: HostId::new(),
            workspace: WorkspaceId::new(),
            folder: None,
            name: "h".into(),
            protocol: Protocol::Ssh,
            address: "127.0.0.1".into(),
            port: Some(port),
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        },
        settings: EffectiveSettings {
            credential: v(credential),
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
        known_hosts,
        command: None,
        forwards,
        jumps: Ok(Vec::new()),
        dialer: Default::default(),
    }
}

fn password(pw: &str) -> ResolvedCredential {
    ResolvedCredential::Saved(Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "c".into(),
        username: "opnterm".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: Secret::from(pw),
        },
    })
}

/// Gives each reconnect the same host, with the keys trusted so far.
struct Hosts {
    port: u16,
    credential: ResolvedCredential,
    forwards: Vec<PortForward>,
    trusted: Arc<Mutex<Vec<KnownHostEntry>>>,
}

impl TargetSource for Hosts {
    fn fetch(&self) -> BoxFuture<'static, Fetched> {
        let t = target(
            self.port,
            self.credential.clone(),
            self.trusted.lock().unwrap().clone(),
            self.forwards.clone(),
        );
        Box::pin(async move { Fetched::Target(Box::new(t)) })
    }
}

fn start(
    relay: &Relay,
    credential: ResolvedCredential,
    forwards: Vec<PortForward>,
) -> TunnelHandle {
    let trusted = Arc::new(Mutex::new(Vec::new()));
    let first = target(relay.port, credential.clone(), Vec::new(), forwards.clone());
    let prompter = Arc::new(Trusting {
        trusted: trusted.clone(),
    });
    let source = Arc::new(Hosts {
        port: relay.port,
        credential,
        forwards,
        trusted,
    });
    let (handle, run) = tunnel(first, prompter, source);
    tokio::spawn(run);
    handle
}

fn free_port() -> u16 {
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn wait_for(
    watch: &mut watch::Receiver<TunnelReport>,
    what: &str,
    f: impl Fn(&TunnelReport) -> bool,
) -> TunnelReport {
    let found = tokio::time::timeout(Duration::from_secs(20), async {
        watch.wait_for(|r| f(r)).await.map(|r| r.clone())
    })
    .await;
    match found {
        Ok(Ok(r)) => r,
        _ => panic!("{what} not reached; last: {:?}", watch.borrow()),
    }
}

fn running(r: &TunnelReport) -> bool {
    r.phase == TunnelPhase::Running
        && r.forwards
            .iter()
            .all(|f| f.state == ForwardState::Listening)
}

async fn banner(port: u16) -> String {
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    let mut buf = [0u8; 8];
    tokio::time::timeout(Duration::from_secs(10), s.read_exact(&mut buf))
        .await
        .expect("no banner")
        .expect("read banner");
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
#[ignore = "needs docker"]
async fn a_tunnel_reconnects_after_the_connection_drops() {
    let relay = Relay::start().await;
    let port = free_port();
    let handle = start(
        &relay,
        password("opnterm"),
        vec![PortForward::local(port, "127.0.0.1", INSIDE_PORT)],
    );
    let mut watch = handle.subscribe();
    wait_for(&mut watch, "running", running).await;
    assert_eq!(banner(port).await, "SSH-2.0-");

    // The network goes away and the server cannot be reached for a while.
    relay.refuse(true);
    relay.cut();
    let r = wait_for(&mut watch, "retrying", |r| {
        matches!(r.phase, TunnelPhase::Retrying { .. })
    })
    .await;
    assert!(r.forwards.iter().all(|f| f.state == ForwardState::Stopped));
    // Its port is free while it is down.
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("port freed while down");
    // A failed attempt waits longer than the one before.
    let first_delay = match r.phase {
        TunnelPhase::Retrying { delay_secs, .. } => delay_secs,
        _ => unreachable!(),
    };
    wait_for(
        &mut watch,
        "a longer wait",
        |r| matches!(r.phase, TunnelPhase::Retrying { delay_secs, .. } if delay_secs > first_delay),
    )
    .await;

    // The network comes back: it signs in again with no questions (the
    // host key trusted the first time is known now) and forwards again.
    relay.refuse(false);
    handle.nudge();
    wait_for(&mut watch, "running again", running).await;
    assert_eq!(banner(port).await, "SSH-2.0-");

    handle.stop();
    wait_for(&mut watch, "stopped", |r| {
        r.phase == TunnelPhase::Stopped { reason: None }
    })
    .await;
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("port freed after stop");
}

#[tokio::test]
#[ignore = "needs docker"]
async fn a_rejected_sign_in_is_not_retried() {
    let relay = Relay::start().await;
    let handle = start(
        &relay,
        password("wrong"),
        vec![PortForward::local(free_port(), "127.0.0.1", INSIDE_PORT)],
    );
    let mut watch = handle.subscribe();
    let r = wait_for(&mut watch, "stopped", |r| !r.phase.active()).await;
    assert_eq!(
        r.phase,
        TunnelPhase::Stopped {
            reason: Some("the server rejected the sign-in".into())
        }
    );
}

#[tokio::test]
#[ignore = "needs docker"]
async fn a_reconnect_never_asks_for_a_password() {
    let relay = Relay::start().await;
    let port = free_port();
    // Asked every time: the first sign-in asks (the user is there).
    let handle = start(
        &relay,
        ResolvedCredential::AskEveryTime,
        vec![PortForward::local(port, "127.0.0.1", INSIDE_PORT)],
    );
    let mut watch = handle.subscribe();
    wait_for(&mut watch, "running", running).await;
    relay.cut();
    // Signing in again would need the password: it stops and says so.
    let r = wait_for(&mut watch, "stopped", |r| !r.phase.active()).await;
    match r.phase {
        TunnelPhase::Stopped { reason: Some(why) } => {
            assert!(why.contains("needs a password"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("port freed");
}

#[tokio::test]
#[ignore = "needs docker"]
async fn dropping_the_handle_stops_the_tunnel() {
    let relay = Relay::start().await;
    let port = free_port();
    let handle = start(
        &relay,
        password("opnterm"),
        vec![
            PortForward::local(port, "127.0.0.1", INSIDE_PORT),
            PortForward::socks(free_port()),
        ],
    );
    let mut watch = handle.subscribe();
    wait_for(&mut watch, "running", running).await;
    drop(handle);
    wait_for(&mut watch, "stopped", |r| !r.phase.active()).await;
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("port freed");
}
