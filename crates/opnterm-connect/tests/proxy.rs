// SPDX-License-Identifier: GPL-3.0-or-later
//! Proxy commands (ProxyCommand). The tests marked "needs docker" connect to
//! the Docker SSH server (`tests/fixtures`) through a command that relays
//! with bash's `/dev/tcp`; the others need no server.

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

/// Relays its input and output to `%h:%p`, like `nc %h %p`.
const RELAY: &str = "exec bash -c 'exec 3<>/dev/tcp/%h/%p; cat <&3 & exec cat >&3'";

/// Trusts host keys; answers the command question with `approve`.
struct Asker {
    approve: bool,
    trusted: bool,
    asked: AtomicUsize,
}

impl Asker {
    fn new(approve: bool, trusted: bool) -> Arc<Self> {
        Arc::new(Self {
            approve,
            trusted,
            asked: AtomicUsize::new(0),
        })
    }
}

impl Prompter for Asker {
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

impl CredentialPrompter for Asker {
    fn ask_credentials(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }
    fn command_trusted(&self, _: &str) -> bool {
        self.trusted
    }
    fn approve_command(&self, host: &str, _: &str) -> BoxFuture<'static, bool> {
        assert_eq!(host, "proxied");
        self.asked.fetch_add(1, Ordering::SeqCst);
        let a = self.approve;
        Box::pin(async move { a })
    }
}

fn target(protocol: Protocol, address: &str, port: u16, command: &str) -> Target {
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
            name: "proxied".into(),
            protocol,
            address: address.into(),
            port: Some(port),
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
            proxy_command: v(Some(command.to_string())),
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
        forwards: Vec::new(),
        jumps: Ok(Vec::new()),
        dialer: Default::default(),
    }
}

#[tokio::test]
async fn a_command_that_is_not_approved_never_runs() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let cmd = format!("touch {}", marker.display());
    let asker = Asker::new(false, false);
    let r = test_connection(&target(Protocol::Ssh, "127.0.0.1", 22, &cmd), asker.clone()).await;
    assert_eq!(r, Err(ConnectError::CommandNotApproved));
    assert_eq!(asker.asked.load(Ordering::SeqCst), 1);
    assert!(!marker.exists());
    // Telnet hosts too.
    let r = test_connection(
        &target(Protocol::Telnet, "127.0.0.1", 23, &cmd),
        asker.clone(),
    )
    .await;
    assert_eq!(r, Err(ConnectError::CommandNotApproved));
    assert!(!marker.exists());
}

#[tokio::test]
async fn a_failing_command_says_why() {
    let asker = Asker::new(true, false);
    let r = test_connection(
        &target(
            Protocol::Ssh,
            "127.0.0.1",
            22,
            "echo 'gw: no route to host' >&2; exit 1",
        ),
        asker,
    )
    .await;
    let e = r.unwrap_err().to_string();
    assert!(
        e.ends_with("(the proxy command said: gw: no route to host)"),
        "{e}"
    );
}

#[tokio::test]
async fn unsafe_values_never_reach_the_shell() {
    let asker = Asker::new(true, false);
    let r = test_connection(
        &target(Protocol::Ssh, "db;touch /tmp/x", 22, "nc %h %p"),
        asker,
    )
    .await;
    assert_eq!(
        r,
        Err(ConnectError::ProxyCommand(
            "the host address has characters that cannot be passed to a command".into()
        ))
    );
    let r = test_connection(
        &target(Protocol::Ssh, "db", 22, "nc %h %p %n"),
        Asker::new(true, false),
    )
    .await;
    assert!(matches!(r, Err(ConnectError::ProxyCommand(_))), "{r:?}");
}

#[tokio::test]
#[ignore = "needs docker"]
async fn ssh_runs_through_the_command() {
    let asker = Asker::new(true, false);
    let mut o = open(
        &target(Protocol::Ssh, "127.0.0.1", 2222, RELAY),
        SIZE,
        asker.clone(),
    )
    .await
    .expect("connect through the relay");
    assert_eq!(asker.asked.load(Ordering::SeqCst), 1);
    o.session
        .input
        .send(SessionInput::Data(
            b"echo proxied-$((6*7))\n".to_vec().into(),
        ))
        .await
        .unwrap();
    let mut out = Vec::new();
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(ev) = o.session.events.recv().await {
            if let SessionEvent::Data(d) = ev {
                out.extend_from_slice(&d);
                if String::from_utf8_lossy(&out).contains("proxied-42") {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(found, Ok(true));
    let _ = o.session.input.send(SessionInput::Close).await;

    // Approved before: nothing is asked.
    let trusted = Asker::new(false, true);
    test_connection(
        &target(Protocol::Ssh, "127.0.0.1", 2222, RELAY),
        trusted.clone(),
    )
    .await
    .expect("trusted command");
    assert_eq!(trusted.asked.load(Ordering::SeqCst), 0);
}
