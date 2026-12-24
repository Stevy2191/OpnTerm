// SPDX-License-Identifier: GPL-3.0-or-later
//! Jump hosts against the Docker fixtures (`tests/fixtures`). The jump host
//! is the sshd-modern container (127.0.0.1:2222 from here). Behind it, as
//! it sees them: its own sshd on 127.0.0.1:2222, and the Telnet fixture at
//! `telnetd:2323` on the compose network, which this computer reaches only
//! through the jump host by that name.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_connect::{ConnectError, CredentialPrompter, Target, open, test_connection};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::jump::{JumpError, JumpHop};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_ssh::client::{Prompter, SshError};
use opnterm_ssh::known_hosts::HostKeyStatus;

const SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};

/// Trusts every host key, answers credential questions with the fixture's
/// account, and records whose questions it was asked.
struct Recording {
    /// Prompter titles: "" for the target, else the jump host's name.
    label: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Recording {
    fn new() -> Arc<Self> {
        Arc::new(Recording {
            label: String::new(),
            asked: Arc::default(),
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl Prompter for Recording {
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

impl CredentialPrompter for Recording {
    fn ask_credentials(
        &self,
        host: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("{}|{}", self.label, host.name));
        Box::pin(async { Some(("opnterm".into(), Secret::from("opnterm"))) })
    }

    fn for_hop(&self, name: &str) -> Option<Arc<dyn CredentialPrompter>> {
        Some(Arc::new(Recording {
            label: name.to_string(),
            asked: self.asked.clone(),
        }))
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

fn settings(credential: ResolvedCredential) -> EffectiveSettings {
    fn v<T>(value: T) -> Sourced<T> {
        Sourced {
            value,
            source: Source::App,
        }
    }
    EffectiveSettings {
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

/// The jump host as this computer reaches it.
fn bastion(name: &str, credential: ResolvedCredential) -> JumpHop {
    JumpHop {
        host: host(name, Protocol::Ssh, "127.0.0.1", 2222),
        settings: settings(credential),
    }
}

/// The container's own sshd, as the jump host sees it.
fn inside(name: &str) -> JumpHop {
    JumpHop {
        host: host(name, Protocol::Ssh, "127.0.0.1", 2222),
        settings: settings(password("opnterm")),
    }
}

fn target(to: Host, credential: ResolvedCredential, jumps: Vec<JumpHop>) -> Target {
    Target::Remote {
        host: to,
        settings: settings(credential),
        known_hosts: Vec::new(),
        command: None,
        forwards: Vec::new(),
        jumps: Ok(jumps),
        dialer: Default::default(),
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

#[tokio::test]
#[ignore = "needs docker"]
async fn ssh_through_one_and_two_jump_hosts() {
    for jumps in [
        vec![bastion("bastion", password("opnterm"))],
        vec![bastion("edge", password("opnterm")), inside("bastion")],
    ] {
        let hops = jumps.len();
        let t = target(
            host("box", Protocol::Ssh, "127.0.0.1", 2222),
            password("opnterm"),
            jumps,
        );
        let mut o = open(&t, SIZE, Recording::new()).await.expect("open");
        o.session
            .input
            .send(SessionInput::Data(b"echo hops-$((40+2))\n".to_vec().into()))
            .await
            .unwrap();
        expect(&mut o.session, "hops-42").await;
        let _ = o.session.input.send(SessionInput::Close).await;
        test_connection(&t, Recording::new())
            .await
            .unwrap_or_else(|e| panic!("{hops} hops: {e}"));
    }
}

#[tokio::test]
#[ignore = "needs docker"]
async fn telnet_through_a_jump_host() {
    // `telnetd` is a name only the jump host can resolve.
    let t = target(
        host("switch", Protocol::Telnet, "telnetd", 2323),
        ResolvedCredential::AskEveryTime,
        vec![bastion("bastion", password("opnterm"))],
    );
    let mut o = open(&t, SIZE, Recording::new()).await.expect("open");
    expect(&mut o.session, "login").await;
    let _ = o.session.input.send(SessionInput::Close).await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn each_hop_asks_its_own_questions() {
    let p = Recording::new();
    let t = target(
        host("box", Protocol::Ssh, "127.0.0.1", 2222),
        ResolvedCredential::AskEveryTime,
        vec![bastion("bastion", ResolvedCredential::AskEveryTime)],
    );
    let o = open(&t, SIZE, p.clone()).await.expect("open");
    // The jump host's question is titled with its name; then the target's.
    assert_eq!(p.asked(), ["bastion|bastion", "|box"]);
    drop(o);
}

#[tokio::test]
#[ignore = "needs docker"]
async fn errors_name_the_jump_host() {
    // Its sign-in is refused.
    let t = target(
        host("box", Protocol::Ssh, "127.0.0.1", 2222),
        password("opnterm"),
        vec![bastion("bastion", password("wrong"))],
    );
    let e = open(&t, SIZE, Recording::new()).await.err().unwrap();
    assert_eq!(
        e,
        ConnectError::Jump {
            host: "bastion".into(),
            error: Box::new(ConnectError::Ssh(SshError::AuthFailed)),
        }
    );
    assert_eq!(e.to_string(), "authentication failed (at bastion)");

    // It cannot reach the host behind it.
    let t = target(
        host("box", Protocol::Ssh, "127.0.0.1", 1),
        password("opnterm"),
        vec![bastion("bastion", password("opnterm"))],
    );
    let e = open(&t, SIZE, Recording::new()).await.err().unwrap();
    assert_eq!(
        e.to_string(),
        "the server could not connect to 127.0.0.1:1 (at bastion)"
    );

    // The chain could not be worked out: nothing connects.
    let t = Target::Remote {
        host: host("box", Protocol::Ssh, "127.0.0.1", 2222),
        settings: settings(password("opnterm")),
        known_hosts: Vec::new(),
        command: None,
        forwards: Vec::new(),
        jumps: Err(JumpError::TooMany),
        dialer: Default::default(),
    };
    let e = open(&t, SIZE, Recording::new()).await.err().unwrap();
    assert!(
        e.to_string()
            .starts_with("cannot connect through a jump host"),
        "{e}"
    );
}

/// Gives a reconnecting tunnel the same target.
struct Same(Target);

impl opnterm_connect::TargetSource for Same {
    fn fetch(&self) -> BoxFuture<'static, opnterm_connect::Fetched> {
        let t = self.0.clone();
        Box::pin(async move { opnterm_connect::Fetched::Target(Box::new(t)) })
    }
}

#[tokio::test]
#[ignore = "needs docker"]
async fn a_tunnel_forwards_through_a_jump_host() {
    use opnterm_core::forward::{ForwardState, PortForward, TunnelPhase};
    use tokio::io::AsyncReadExt;
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    // The forward reaches the Telnet fixture, which only the jump host's
    // network has, from the box behind the jump host.
    let mut t = target(
        host("box", Protocol::Ssh, "127.0.0.1", 2222),
        password("opnterm"),
        vec![bastion("bastion", password("opnterm"))],
    );
    if let Target::Remote { forwards, .. } = &mut t {
        *forwards = vec![PortForward::local(port, "telnetd", 2323)];
    }
    let (handle, run) = opnterm_connect::tunnel(t.clone(), Recording::new(), Arc::new(Same(t)));
    tokio::spawn(run);
    let mut watch = handle.subscribe();
    tokio::time::timeout(
        Duration::from_secs(20),
        watch.wait_for(|r| {
            r.phase == TunnelPhase::Running
                && r.forwards
                    .iter()
                    .all(|f| f.state == ForwardState::Listening)
        }),
    )
    .await
    .expect("tunnel running")
    .expect("tunnel alive");
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    // Telnet starts with option negotiation (IAC = 255).
    let mut first = [0u8; 1];
    tokio::time::timeout(Duration::from_secs(10), s.read_exact(&mut first))
        .await
        .expect("no reply")
        .unwrap();
    assert_eq!(first[0], 255);
    handle.stop();
}
