// SPDX-License-Identifier: GPL-3.0-or-later
//! "Only when away": the direct try first, the network when that fails.
//!
//! The in-process peer (`opnterm-wg` on the other side) takes this
//! computer's own address (the one its default route leaves from) as its
//! address inside the network, so one address and port is reached both
//! ways: directly, it is whatever listens on this computer; through the
//! network, the peer relays it where the test says. That way the two paths
//! can lead to different machines, as at a café whose 192.168.1.10 is not
//! the one at home. The tests marked "needs docker" use the SSH servers of
//! `tests/fixtures/compose.yml`: 2222 (the "home" host) and 2223 (another
//! machine, with another host key).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_connect::{
    ConnectError, CredentialPrompter, Dialer, NetworkManager, NetworkStatus, Opened, Target, Way,
    last_route, network_changed, open, tcp_check_via, worth_retrying,
};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::forward::PortForward;
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::model::*;
use opnterm_core::network::{Network, NetworkKey, UseNetwork};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::KnownHostEntry;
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
/// The "home" SSH server.
const HOME_SSHD: u16 = 2222;
/// Another machine, with a different host key.
const OTHER_SSHD: u16 = 2223;

/// Trusts host keys (and counts the times it was asked).
#[derive(Default)]
struct Asking {
    asked: AtomicUsize,
}

impl Prompter for Asking {
    fn keyboard_interactive(
        &self,
        _: String,
        _: String,
        _: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        Box::pin(async { None })
    }
    fn confirm_host_key(&self, _: HostKeyStatus) -> BoxFuture<'static, bool> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { true })
    }
}

impl CredentialPrompter for Asking {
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
        true
    }
}

fn host(protocol: Protocol, port: u16) -> Host {
    Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: "nas".into(),
        protocol,
        address: here().to_string(),
        port: Some(port),
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn settings() -> EffectiveSettings {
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
    }
}

fn target(to: Host, known_hosts: Vec<KnownHostEntry>, dialer: Dialer) -> Target {
    Target::Remote {
        host: to,
        settings: settings(),
        known_hosts,
        command: None,
        forwards: Vec::new(),
        jumps: Ok(Vec::new()),
        dialer,
    }
}

/// Copies both ways between a connection inside the network and `to`.
async fn relay(mut inside: opnterm_wg::WgStream, to: SocketAddr) {
    if let Ok(mut out) = tokio::net::TcpStream::connect(to).await {
        let _ = tokio::io::copy_bidirectional(&mut inside, &mut out).await;
    }
}

/// This computer's address that its default route leaves from (nothing is
/// sent to find it): the address both ways lead to. Docker publishes the
/// fixtures' ports on it too.
fn here() -> Ipv4Addr {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    s.connect("192.0.2.1:9").expect("a default route");
    match s.local_addr().unwrap().ip() {
        IpAddr::V4(ip) => ip,
        IpAddr::V6(_) => unreachable!(),
    }
}

/// The peer, letting in `client_public`. Inside the network it has
/// [`here`]'s address; each port of `relays` goes to the address given on
/// this computer, and port 7 echoes.
async fn endpoint(
    server_key: &Secret,
    client_public: &str,
    relays: HashMap<u16, SocketAddr>,
) -> Arc<Tunnel> {
    let server = Arc::new(
        Tunnel::start(TunnelConfig {
            private_key: keys::decode(server_key.expose()).unwrap(),
            peer_public_key: *keys::decode(client_public).unwrap(),
            preshared_key: None,
            endpoint: None,
            bind: Some("127.0.0.1:0".parse().unwrap()),
            addresses: vec![format!("{}/32", here()).parse().unwrap()],
            allowed_ips: vec!["10.99.0.2/32".parse().unwrap()],
            dns: Vec::new(),
            persistent_keepalive: None,
            mtu: 1420,
            handshake_timeout: Duration::from_secs(5),
        })
        .await
        .unwrap(),
    );
    for (port, to) in relays {
        let s = server.clone();
        tokio::spawn(async move {
            while let Ok(c) = s.accept(port).await {
                tokio::spawn(relay(c, to));
            }
        });
    }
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

/// The remembered ways are one map per process: a test that forgets them
/// all (`network_changed`) runs alone, the others together.
static ROUTES: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

struct Setup {
    /// Shared, or held alone by the test that forgets the ways.
    _routes: RoutesGuard,
    _server: Arc<Tunnel>,
    manager: Arc<NetworkManager>,
    network: Network,
    key: NetworkKey,
}

#[allow(dead_code)]
enum RoutesGuard {
    Shared(tokio::sync::RwLockReadGuard<'static, ()>),
    Alone(tokio::sync::RwLockWriteGuard<'static, ()>),
}

impl Setup {
    /// A network "Home", used as `use_when` says, whose peer relays as
    /// `relays` says.
    async fn new(use_when: UseNetwork, relays: &[(u16, u16)]) -> Setup {
        let routes = RoutesGuard::Shared(ROUTES.read().await);
        Self::with(routes, use_when, relays).await
    }

    /// Like [`Self::new`], with no other test running meanwhile.
    async fn alone(use_when: UseNetwork, relays: &[(u16, u16)]) -> Setup {
        let routes = RoutesGuard::Alone(ROUTES.write().await);
        Self::with(routes, use_when, relays).await
    }

    async fn with(routes: RoutesGuard, use_when: UseNetwork, relays: &[(u16, u16)]) -> Setup {
        let relays = relays
            .iter()
            .map(|&(port, to)| (port, SocketAddr::from(([127, 0, 0, 1], to))))
            .collect();
        let (client_key, server_key) = (keys::generate(), keys::generate());
        let server = endpoint(&server_key, &keys::public_key(&client_key).unwrap(), relays).await;
        let text = format!(
            "[Interface]\nPrivateKey = {}\nAddress = 10.99.0.2/32\n\n\
             [Peer]\nPublicKey = {}\nEndpoint = {}\n\
             AllowedIPs = {}/32\n",
            client_key.expose(),
            keys::public_key(&server_key).unwrap(),
            server.local_addr(),
            here(),
        );
        let (mut network, key) = opnterm_wg::config::parse(&text)
            .unwrap()
            .into_network(WorkspaceId::new(), "Home");
        network.use_when = use_when;
        Setup {
            _routes: routes,
            _server: server,
            manager: Arc::new(NetworkManager::with_timeouts(
                Duration::from_secs(5),
                Duration::from_secs(60),
            )),
            network,
            key: key.unwrap(),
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

    fn last_route(&self, port: u16) -> Option<Way> {
        last_route(self.network.id, &here().to_string(), port)
    }
}

/// The home server's key, saved for [`here`] and `port`: what a
/// connection made at home left behind.
async fn home_key_at(port: u16) -> KnownHostEntry {
    let t = target(host(Protocol::Ssh, HOME_SSHD), Vec::new(), Dialer::Direct);
    let o = open(&t, SIZE, Arc::new(Asking::default()))
        .await
        .expect("the home server answers");
    let _ = o.session.input.send(SessionInput::Close).await;
    KnownHostEntry {
        port,
        ..o.new_known_host.expect("a new key")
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

/// Signs in, runs a command and closes; returns the network it went
/// through.
async fn shell_says_ok(t: &Target, prompter: Arc<Asking>) -> Opened {
    let mut o = open(t, SIZE, prompter).await.expect("open");
    o.session
        .input
        .send(SessionInput::Data("echo o''k\n".into()))
        .await
        .unwrap();
    expect(&mut o.session, "ok").await;
    let _ = o.session.input.send(SessionInput::Close).await;
    o
}

/// A port on this computer that nothing listens on.
fn closed_port() -> u16 {
    let l = std::net::TcpListener::bind((here(), 0)).unwrap();
    l.local_addr().unwrap().port()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs docker"]
async fn away_direct_on_lan() {
    // Both ways lead to the home server; the direct one wins.
    let s = Setup::new(UseNetwork::OnlyWhenAway, &[(HOME_SSHD, HOME_SSHD)]).await;
    let saved = home_key_at(HOME_SSHD).await;
    let t = target(host(Protocol::Ssh, HOME_SSHD), vec![saved], s.dialer());
    let p = Arc::new(Asking::default());
    let o = shell_says_ok(&t, p.clone()).await;
    assert_eq!(o.network, None);
    assert_eq!(o.new_known_host, None);
    assert_eq!(p.asked.load(Ordering::SeqCst), 0);
    // The network was never started.
    assert_eq!(s.status(), NetworkStatus::Stopped);
    assert_eq!(s.last_route(HOME_SSHD), Some(Way::Direct));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs docker"]
async fn away_falls_back_to_network() {
    // Nothing answers directly; the network leads home.
    let port = closed_port();
    let s = Setup::new(UseNetwork::OnlyWhenAway, &[(port, HOME_SSHD)]).await;
    let saved = home_key_at(port).await;
    let t = target(host(Protocol::Ssh, port), vec![saved], s.dialer());
    let p = Arc::new(Asking::default());
    let o = shell_says_ok(&t, p.clone()).await;
    assert_eq!(o.network.as_deref(), Some("Home"));
    assert_eq!(p.asked.load(Ordering::SeqCst), 0);
    assert!(
        matches!(s.status(), NetworkStatus::Up(_)),
        "{:?}",
        s.status()
    );
    assert_eq!(s.last_route(port), Some(Way::Network));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs docker"]
async fn away_wrong_key_uses_network() {
    // Directly, another machine answers at the address (its key is not the
    // saved one); the network leads home.
    let s = Setup::new(UseNetwork::OnlyWhenAway, &[(OTHER_SSHD, HOME_SSHD)]).await;
    let saved = home_key_at(OTHER_SSHD).await;
    let t = target(host(Protocol::Ssh, OTHER_SSHD), vec![saved], s.dialer());
    let p = Arc::new(Asking::default());
    let o = shell_says_ok(&t, p.clone()).await;
    assert_eq!(o.network.as_deref(), Some("Home"));
    // No warning and no question: the other machine's key was neither
    // reported as changed nor offered for trust, and the sign-in (after the
    // key check) went only to the home server.
    assert_eq!(p.asked.load(Ordering::SeqCst), 0);
    assert_eq!(o.new_known_host, None);
    assert_eq!(s.last_route(OTHER_SSHD), Some(Way::Network));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs docker"]
async fn away_no_saved_key_uses_network() {
    // The direct way would work, but the first trust is made through the
    // network.
    let s = Setup::new(UseNetwork::OnlyWhenAway, &[(HOME_SSHD, HOME_SSHD)]).await;
    let t = target(host(Protocol::Ssh, HOME_SSHD), Vec::new(), s.dialer());
    let p = Arc::new(Asking::default());
    let o = shell_says_ok(&t, p.clone()).await;
    assert_eq!(o.network.as_deref(), Some("Home"));
    assert_eq!(p.asked.load(Ordering::SeqCst), 1);
    assert_eq!(o.new_known_host.unwrap().host, here().to_string());
    // Not a race: nothing remembered.
    assert_eq!(s.last_route(HOME_SSHD), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn away_telnet_uses_network() {
    // Telnet has no host key: through the network even with "Only when
    // away". (The peer echoes on port 7.)
    let s = Setup::new(UseNetwork::OnlyWhenAway, &[]).await;
    let t = target(host(Protocol::Telnet, 7), Vec::new(), s.dialer());
    let mut o = open(&t, SIZE, Arc::new(Asking::default()))
        .await
        .expect("open");
    o.session
        .input
        .send(SessionInput::Data("through the network\r\n".into()))
        .await
        .unwrap();
    expect(&mut o.session, "through the network").await;
    assert_eq!(o.network.as_deref(), Some("Home"));
    assert!(
        matches!(s.status(), NetworkStatus::Up(_)),
        "{:?}",
        s.status()
    );
    let _ = o.session.input.send(SessionInput::Close).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs docker"]
async fn cache_cleared_on_network_change() {
    let s = Setup::alone(UseNetwork::OnlyWhenAway, &[(HOME_SSHD, HOME_SSHD)]).await;
    let saved = home_key_at(HOME_SSHD).await;
    let t = target(host(Protocol::Ssh, HOME_SSHD), vec![saved], s.dialer());
    let p = Arc::new(Asking::default());
    shell_says_ok(&t, p.clone()).await;
    assert_eq!(s.last_route(HOME_SSHD), Some(Way::Direct));
    // Remembered: the next connection goes the same way.
    let o = shell_says_ok(&t, p.clone()).await;
    assert_eq!(o.network, None);
    assert_eq!(s.last_route(HOME_SSHD), Some(Way::Direct));

    // Another Wi-Fi (or a wake): forgotten, and found again.
    network_changed();
    assert_eq!(s.last_route(HOME_SSHD), None);
    let o = shell_says_ok(&t, p).await;
    assert_eq!(o.network, None);
    assert_eq!(s.last_route(HOME_SSHD), Some(Way::Direct));
    assert_eq!(s.status(), NetworkStatus::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs docker"]
async fn always_skips_direct() {
    // The direct way would work, with the saved key; "Always" does not try
    // it.
    let s = Setup::new(UseNetwork::Always, &[(HOME_SSHD, HOME_SSHD)]).await;
    let saved = home_key_at(HOME_SSHD).await;
    let t = target(host(Protocol::Ssh, HOME_SSHD), vec![saved], s.dialer());
    let p = Arc::new(Asking::default());
    let o = shell_says_ok(&t, p.clone()).await;
    assert_eq!(o.network.as_deref(), Some("Home"));
    assert_eq!(p.asked.load(Ordering::SeqCst), 0);
    assert!(
        matches!(s.status(), NetworkStatus::Up(_)),
        "{:?}",
        s.status()
    );
    assert_eq!(s.last_route(HOME_SSHD), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_check_takes_either_way() {
    let s = Setup::new(UseNetwork::OnlyWhenAway, &[]).await;
    let wait = Duration::from_secs(10);
    // Something answers directly: up, and the network is not started.
    let listening = std::net::TcpListener::bind((here(), 0)).unwrap();
    let port = listening.local_addr().unwrap().port();
    tcp_check_via(&s.dialer(), &here().to_string(), port, wait)
        .await
        .expect("up directly");
    assert_eq!(s.status(), NetworkStatus::Stopped);
    // Nothing directly on port 7; the peer echoes there.
    tcp_check_via(&s.dialer(), &here().to_string(), 7, wait)
        .await
        .expect("up through the network");
    assert!(
        matches!(s.status(), NetworkStatus::Up(_)),
        "{:?}",
        s.status()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_ways_failing_names_both() {
    // Nothing answers directly, and the peer refuses the port.
    let s = Setup::new(UseNetwork::OnlyWhenAway, &[]).await;
    let port = closed_port();
    let saved = KnownHostEntry {
        host: here().to_string(),
        port,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: "SHA256:not-checked-here".into(),
    };
    let t = target(host(Protocol::Ssh, port), vec![saved], s.dialer());
    let e = open(&t, SIZE, Arc::new(Asking::default()))
        .await
        .err()
        .expect("neither way gets through");
    assert!(matches!(e, ConnectError::Paths { .. }), "{e:?}");
    let text = e.to_string();
    assert!(text.starts_with("directly: "), "{text}");
    assert!(text.contains("; Home (WireGuard): "), "{text}");
    // Retried as the network's failure would be.
    let ConnectError::Paths { network, .. } = &e else {
        unreachable!()
    };
    assert_eq!(worth_retrying(&e), worth_retrying(network));
    assert_eq!(s.last_route(port), None);
}
