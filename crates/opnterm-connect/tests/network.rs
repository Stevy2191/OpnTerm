// SPDX-License-Identifier: GPL-3.0-or-later
//! Connections through a WireGuard network. The endpoint is an in-process
//! peer (`opnterm-wg` on the other side) at 10.99.0.1 that relays its port 22
//! to the Docker SSH server on 127.0.0.1:2222 and echoes on port 7. The tests
//! marked "needs docker" use that server; the others need nothing.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_connect::{
    ConnectError, CredentialPrompter, Dialer, NetworkError, NetworkManager, NetworkStatus, Target,
    TestStep, open, open_sftp, test_network, worth_retrying,
};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::forward::{ForwardState, PortForward};
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::jump::JumpHop;
use opnterm_core::model::*;
use opnterm_core::network::{Network, NetworkKey};
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use opnterm_wg::{Tunnel, TunnelConfig, keys};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};
/// The endpoint's address inside the network.
const PEER: &str = "10.99.0.1";
/// The Docker SSH server, as this computer and the container see it.
const SSHD: &str = "127.0.0.1:2222";

/// Trusts host keys and proxy commands; counts the commands it ran.
#[derive(Default)]
struct Trusting {
    commands: AtomicUsize,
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
}

impl CredentialPrompter for Trusting {
    fn ask_credentials(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }
    fn forward_trusted(&self, _: HostId, _: &PortForward) -> bool {
        true
    }
    fn command_trusted(&self, _: &str) -> bool {
        self.commands.fetch_add(1, Ordering::SeqCst);
        true
    }
}

fn host(name: &str, protocol: Protocol, address: &str, port: u16) -> Host {
    Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: name.into(),
        protocol,
        address: address.into(),
        port: Some(port),
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn settings(proxy_command: Option<&str>) -> EffectiveSettings {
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
    EffectiveSettings {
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
        proxy_command: v(proxy_command.map(str::to_string)),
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
    }
}

fn target(to: Host, jumps: Vec<JumpHop>, dialer: Dialer, forwards: Vec<PortForward>) -> Target {
    Target::Remote {
        host: to,
        settings: settings(None),
        known_hosts: Vec::new(),
        command: None,
        forwards,
        jumps: Ok(jumps),
        dialer,
    }
}

/// Copies both ways between a connection inside the network and `to`.
async fn relay(mut inside: opnterm_wg::WgStream, to: &str) {
    if let Ok(mut out) = tokio::net::TcpStream::connect(to).await {
        let _ = tokio::io::copy_bidirectional(&mut inside, &mut out).await;
    }
}

/// The endpoint, letting in `client_public`: port 22 relays to the Docker
/// SSH server, port 7 echoes.
async fn endpoint(server_key: &Secret, client_public: &str) -> Arc<Tunnel> {
    let server = Arc::new(
        Tunnel::start(TunnelConfig {
            private_key: keys::decode(server_key.expose()).unwrap(),
            peer_public_key: *keys::decode(client_public).unwrap(),
            preshared_key: None,
            endpoint: None,
            bind: Some("127.0.0.1:0".parse().unwrap()),
            addresses: vec![format!("{PEER}/32").parse().unwrap()],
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
        while let Ok(c) = s.accept(22).await {
            tokio::spawn(relay(c, SSHD));
        }
    });
    let s = server.clone();
    tokio::spawn(async move {
        while let Ok(mut c) = s.accept(7).await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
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

/// The network as an import makes it from a `.conf`, named "Home".
fn network(
    client_key: &Secret,
    server_public: &str,
    endpoint: SocketAddr,
) -> (Network, NetworkKey) {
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

struct Setup {
    _server: Arc<Tunnel>,
    manager: Arc<NetworkManager>,
    network: Network,
    key: NetworkKey,
}

impl Setup {
    async fn new() -> Setup {
        let (client_key, server_key) = (keys::generate(), keys::generate());
        let server = endpoint(&server_key, &keys::public_key(&client_key).unwrap()).await;
        let (network, key) = network(
            &client_key,
            &keys::public_key(&server_key).unwrap(),
            server.local_addr(),
        );
        Setup {
            _server: server,
            manager: Arc::new(NetworkManager::with_timeouts(
                Duration::from_secs(5),
                Duration::from_secs(60),
            )),
            network,
            key,
        }
    }

    fn dialer(&self) -> Dialer {
        Dialer::Network {
            manager: self.manager.clone(),
            network: self.network.clone(),
            key: Some(self.key.clone()),
        }
    }

    fn status(&self) -> NetworkStatus {
        self.manager.status(self.network.id).borrow().clone()
    }
}

/// Reads the session until `want` shows up.
async fn expect(session: &mut SessionHandle, want: &str) {
    let mut out = String::new();
    let found = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(ev) = session.events.recv().await {
            if let SessionEvent::Data(d) = ev {
                out.push_str(&String::from_utf8_lossy(&d));
                if out.contains(want) {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(found, Ok(true), "{want:?} not seen in {out:?}");
}

async fn shell_says_ok(session: &mut SessionHandle) {
    session
        .input
        .send(SessionInput::Data("echo o''k\n".into()))
        .await
        .unwrap();
    expect(session, "ok").await;
    let _ = session.input.send(SessionInput::Close).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn telnet_through_network() {
    let s = Setup::new().await;
    // Port 7 echoes: what is typed comes back.
    let t = target(
        host("echo", Protocol::Telnet, PEER, 7),
        Vec::new(),
        s.dialer(),
        Vec::new(),
    );
    let mut o = open(&t, SIZE, Arc::new(Trusting::default()))
        .await
        .expect("open");
    o.session
        .input
        .send(SessionInput::Data("through the network\r\n".into()))
        .await
        .unwrap();
    expect(&mut o.session, "through the network").await;
    assert!(
        matches!(s.status(), NetworkStatus::Up(_)),
        "{:?}",
        s.status()
    );
    let _ = o.session.input.send(SessionInput::Close).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn errors_name_the_network() {
    // An endpoint that never answers.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let (network, key) = network(
        &keys::generate(),
        &keys::public_key(&keys::generate()).unwrap(),
        silent.local_addr().unwrap(),
    );
    let manager = Arc::new(NetworkManager::with_timeouts(
        Duration::from_secs(1),
        Duration::from_secs(60),
    ));
    let t = |key: Option<NetworkKey>, address: &str| {
        target(
            host("nas", Protocol::Ssh, address, 22),
            Vec::new(),
            Dialer::Network {
                manager: manager.clone(),
                network: network.clone(),
                key,
            },
            Vec::new(),
        )
    };
    let p = Arc::new(Trusting::default());

    let e = open(&t(Some(key.clone()), "10.99.0.5"), SIZE, p.clone())
        .await
        .err()
        .unwrap();
    let text = e.to_string();
    assert!(
        text.starts_with("Home (WireGuard): no handshake with 127.0.0.1:"),
        "{text}"
    );
    assert!(worth_retrying(&e));

    // No key on this device: refused before anything is sent.
    let e = open(&t(None, "10.99.0.5"), SIZE, p.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(
        e,
        ConnectError::Network {
            network: "Home".into(),
            error: NetworkError::NoKey
        }
    );
    assert!(e.to_string().contains("Settings, Networks"), "{e}");
    assert!(!worth_retrying(&e));

    // An address the network does not reach.
    let e = open(&t(Some(key), "192.168.1.10"), SIZE, p)
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("AllowedIPs"), "{e}");
    assert!(!worth_retrying(&e));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proxy_command_wins() {
    let s = Setup::new().await;
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let command = format!("touch {}", marker.display());
    let t = Target::Remote {
        host: host("proxied", Protocol::Ssh, PEER, 22),
        settings: settings(Some(&command)),
        known_hosts: Vec::new(),
        command: None,
        forwards: Vec::new(),
        jumps: Ok(Vec::new()),
        dialer: s.dialer(),
    };
    let p = Arc::new(Trusting::default());
    // The command makes the connection (and ends at once): the network is
    // never started.
    let e = open(&t, SIZE, p.clone()).await.err().unwrap();
    assert!(!matches!(e, ConnectError::Network { .. }), "{e:?}");
    assert!(marker.exists());
    assert_eq!(p.commands.load(Ordering::SeqCst), 1);
    assert_eq!(s.status(), NetworkStatus::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs docker"]
async fn ssh_through_network() {
    let s = Setup::new().await;
    let listen = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let local = listen.local_addr().unwrap().port();
    drop(listen);
    // A shell, with a local forward to the container's own sshd.
    let t = target(
        host("nas", Protocol::Ssh, PEER, 22),
        Vec::new(),
        s.dialer(),
        vec![PortForward::local(local, "127.0.0.1", 2222)],
    );
    let p = Arc::new(Trusting::default());
    let mut o = open(&t, SIZE, p.clone()).await.expect("open");
    // Its key is saved for the address inside the network.
    assert_eq!(o.new_known_host.as_ref().unwrap().host, PEER);

    let mut watch = o.forwards.clone().expect("forwards");
    tokio::time::timeout(
        Duration::from_secs(10),
        watch.wait_for(|f| f.iter().all(|f| f.state == ForwardState::Listening)),
    )
    .await
    .unwrap()
    .unwrap();
    let mut c = tokio::net::TcpStream::connect(("127.0.0.1", local))
        .await
        .unwrap();
    let mut banner = [0u8; 8];
    tokio::time::timeout(Duration::from_secs(10), c.read_exact(&mut banner))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&banner, b"SSH-2.0-");
    shell_says_ok(&mut o.session).await;

    // SFTP on its own connection through the same network.
    let (sftp, _) = open_sftp(&t, p).await.expect("sftp");
    let home = sftp.home().await.unwrap();
    sftp.list(&home).await.expect("the home folder lists");
    assert!(
        matches!(s.status(), NetworkStatus::Up(_)),
        "{:?}",
        s.status()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs docker"]
async fn jump_host_through_network() {
    let s = Setup::new().await;
    // The network carries the connection to the jump host; the host behind
    // it (the container's own sshd) is reached from there.
    let bastion = JumpHop {
        host: host("bastion", Protocol::Ssh, PEER, 22),
        settings: settings(None),
    };
    let t = target(
        host("box", Protocol::Ssh, "127.0.0.1", 2222),
        vec![bastion],
        s.dialer(),
        Vec::new(),
    );
    let mut o = open(&t, SIZE, Arc::new(Trusting::default()))
        .await
        .expect("open");
    shell_says_ok(&mut o.session).await;
    assert!(
        matches!(s.status(), NetworkStatus::Up(_)),
        "{:?}",
        s.status()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_reports_each_step() {
    let s = Setup::new().await;
    let run = |key: Option<NetworkKey>, host: Option<(&'static str, u16)>| {
        let (manager, network) = (s.manager.clone(), s.network.clone());
        async move {
            let mut steps = Vec::new();
            test_network(&manager, &network, key.as_ref(), host, |st| steps.push(st)).await;
            steps
        }
    };
    let ok = |st: &TestStep| st.result.is_ok();

    // The key, the handshake, and a host that answers (the echo port).
    let steps = run(Some(s.key.clone()), Some((PEER, 7))).await;
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert!(steps.iter().all(ok), "{steps:?}");
    assert_eq!(
        steps[1].what,
        format!("Handshake with {}", s.network.peer.endpoint)
    );
    assert_eq!(steps[2].what, format!("Connection to {PEER} port 7"));

    // A port nothing listens on: the last step says so.
    let steps = run(Some(s.key.clone()), Some((PEER, 9))).await;
    assert!(steps[1].result.is_ok());
    assert!(steps[2].result.is_err(), "{steps:?}");

    // No key on this device: it stops at once, the network not started.
    s.manager.stop(s.network.id).await;
    let steps = run(None, Some((PEER, 7))).await;
    assert_eq!(steps.len(), 1);
    assert!(
        steps[0]
            .result
            .as_ref()
            .unwrap_err()
            .contains("add this device")
    );
    assert_eq!(s.status(), NetworkStatus::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_stops_without_a_handshake() {
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let (network, key) = network(
        &keys::generate(),
        &keys::public_key(&keys::generate()).unwrap(),
        silent.local_addr().unwrap(),
    );
    let manager = NetworkManager::with_timeouts(Duration::from_secs(1), Duration::from_secs(60));
    let mut steps = Vec::new();
    test_network(&manager, &network, Some(&key), Some((PEER, 7)), |st| {
        steps.push(st)
    })
    .await;
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert!(
        steps[1]
            .result
            .as_ref()
            .unwrap_err()
            .starts_with("no handshake with 127.0.0.1:"),
        "{steps:?}"
    );
}
