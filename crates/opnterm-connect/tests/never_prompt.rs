// SPDX-License-Identifier: GPL-3.0-or-later
//! Background sign-ins (the Dashboard's metrics probes) never ask anything
//! and never trust a new host key.
//!
//! The tests marked "needs docker" use the sshd fixtures of
//! `tests/fixtures/compose.yml` (127.0.0.1:2222, and the keyboard-
//! interactive-only server on 2224; opnterm / opnterm).
//!
//! The test marked "needs vendor-like sshds" also wants three copies of
//! that sshd, same host key and user, started by hand:
//!
//! - 127.0.0.1:2240 with `ForceCommand` set to a script that prints
//!   `% Invalid input detected at '^' marker.` (a switch CLI);
//! - 127.0.0.1:2241 with `MaxSessions 0` (refuses every session channel);
//! - 127.0.0.1:2242 with `ForceCommand /bin/false` (closes at once).
//!
//! e.g. `sshd -f sshd_config -o Port=2241 -o MaxSessions=0 -o PidFile=…`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::future::BoxFuture;
use opnterm_connect::{
    ConnectError, CredentialPrompter, ExecOutput, NeverPrompt, Target, exec_error, open_client,
    probe_error, probe_output, run_probe,
};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_metrics::{HostStatus, PROBE_COMMAND, ProbeError, parse_probe};
use opnterm_ssh::client::{Prompter, SshAuth, SshClient, SshConnectOptions, SshError};
use opnterm_ssh::known_hosts::HostKeyStatus;

/// [`NeverPrompt`], counting what it was asked.
#[derive(Default)]
struct Counting {
    inner: NeverPrompt,
    keyboard: AtomicUsize,
    host_keys: AtomicUsize,
    verified: AtomicUsize,
    credentials: AtomicUsize,
}

impl Prompter for Counting {
    fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        self.keyboard.fetch_add(1, Ordering::SeqCst);
        self.inner.keyboard_interactive(name, instructions, prompts)
    }
    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool> {
        self.host_keys.fetch_add(1, Ordering::SeqCst);
        self.inner.confirm_host_key(status)
    }
    fn host_key_verified(&self, entry: &KnownHostEntry) {
        self.verified.fetch_add(1, Ordering::SeqCst);
        self.inner.host_key_verified(entry);
    }
}

impl CredentialPrompter for Counting {
    fn ask_credentials(
        &self,
        host: &Host,
        hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        self.credentials.fetch_add(1, Ordering::SeqCst);
        self.inner.ask_credentials(host, hint)
    }
    fn command_trusted(&self, command: &str) -> bool {
        self.inner.command_trusted(command)
    }
}

/// Trusts every host key, to learn the fixture's key.
struct TrustAll;

impl Prompter for TrustAll {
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

impl CredentialPrompter for TrustAll {
    fn ask_credentials(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }
}

fn block<T>(f: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(f)
}

fn host(port: u16) -> Host {
    Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: "h".into(),
        protocol: Protocol::Ssh,
        address: "127.0.0.1".into(),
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
        tmux: v(false),
        sudo_autofill: v(false),
        metrics: v(true),
        jump_host: v(None),
        proxy_command: v(None),
    }
}

fn password(pw: &str) -> ResolvedCredential {
    ResolvedCredential::Saved(Credential {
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

fn target(port: u16, c: ResolvedCredential, known_hosts: Vec<KnownHostEntry>) -> Target {
    Target::Remote {
        host: host(port),
        settings: settings(c),
        known_hosts,
        command: None,
        forwards: Vec::new(),
        jumps: Ok(Vec::new()),
    }
}

/// The status a background probe shows after this failure.
fn status_of(e: &ConnectError) -> Option<HostStatus> {
    probe_error(e).status()
}

#[test]
fn never_prompts() {
    let p = NeverPrompt::new();
    let h = host(22);
    block(async {
        assert_eq!(p.ask_credentials(&h, Some("root".into())).await, None);
        assert_eq!(
            p.keyboard_interactive("".into(), "".into(), vec![("Password:".into(), false)])
                .await,
            None
        );
        assert!(
            !p.confirm_host_key(HostKeyStatus::Unknown {
                host: "127.0.0.1".into(),
                port: 22,
                algorithm: "ssh-ed25519".into(),
                fingerprint: "SHA256:x".into(),
                other_key_types: Vec::new(),
            })
            .await
        );
        assert!(!p.approve_command("h", "nc %h %p").await);
    });
    assert!(!p.command_trusted("nc %h %p"));
    let approved = NeverPrompt::with_command_check(Arc::new(|c: &str| c == "nc %h %p"));
    assert!(approved.command_trusted("nc %h %p"));
    assert!(!approved.command_trusted("other"));

    // A password to type (ask every time, or a password stripped by an
    // export): cancelled before any connection; "Needs sign-in once".
    for c in [
        ResolvedCredential::AskEveryTime,
        password(""),
        ResolvedCredential::MissingSaved(CredentialId::new()),
    ] {
        let counting = Arc::new(Counting::default());
        // Port 1 is closed: reaching it would be a network error instead.
        let e = block(open_client(&target(1, c, Vec::new()), counting.clone()))
            .err()
            .unwrap();
        assert_eq!(status_of(&e), Some(HostStatus::NeedsSignIn), "{e:?}");
    }

    // How each failure is shown.
    let cases = [
        (ConnectError::Cancelled, ProbeError::NeedsSignIn),
        (
            ConnectError::Ssh(SshError::AuthFailed),
            ProbeError::NeedsSignIn,
        ),
        (
            ConnectError::Ssh(SshError::HostKeyRejected),
            ProbeError::NeedsSignIn,
        ),
        (ConnectError::CommandNotApproved, ProbeError::NeedsSignIn),
        (
            ConnectError::Ssh(SshError::HostKeyMismatch {
                expected: "a".into(),
                got: "b".into(),
            }),
            ProbeError::HostKeyChanged,
        ),
        (
            ConnectError::Jump {
                host: "bastion".into(),
                error: Box::new(ConnectError::Ssh(SshError::HostKeyMismatch {
                    expected: "a".into(),
                    got: "b".into(),
                })),
            },
            ProbeError::HostKeyChanged,
        ),
        (
            ConnectError::Jump {
                host: "bastion".into(),
                error: Box::new(ConnectError::Cancelled),
            },
            ProbeError::NeedsSignIn,
        ),
        (
            ConnectError::Io("timed out".into()),
            ProbeError::Unreachable,
        ),
        (
            ConnectError::Ssh(SshError::Disconnected),
            ProbeError::Unreachable,
        ),
        (
            ConnectError::Ssh(SshError::NoCommonAlgorithm("kex".into())),
            ProbeError::NoCommonAlgorithm,
        ),
        (
            ConnectError::ProxyCommand("not found".into()),
            ProbeError::ProxyCommand,
        ),
        (
            ConnectError::NotAvailableYet(Protocol::Rdp),
            ProbeError::Failed,
        ),
    ];
    for (e, want) in cases {
        assert_eq!(probe_error(&e), want, "{e:?}");
    }
    assert_eq!(ProbeError::Unreachable.status(), None);
    assert_eq!(
        ProbeError::HostKeyChanged.status(),
        Some(HostStatus::HostKeyChanged)
    );
}

#[test]
fn probe_output_says_why_there_are_no_metrics() {
    let out = |stdout: &str, stderr: &str, status: Option<u32>| ExecOutput {
        stdout: stdout.as_bytes().to_vec(),
        stderr: stderr.as_bytes().to_vec(),
        status,
    };
    // A Linux shell: figures.
    let linux = probe_output(&out(
        "@@uptime\n100.5 50.0\n@@load\n0.1 0.2 0.3 1/2 3\n@@end\n",
        "",
        Some(0),
    ))
    .unwrap();
    assert_eq!(linux.uptime_secs, Some(100));
    // A switch CLI answering the command with an error, on stdout or
    // stderr; a non-Unix shell printing something else.
    for (stdout, stderr) in [
        ("% Invalid input detected at '^' marker.\n", ""),
        ("", "% Unrecognized command\n"),
        ("Welcome to EdgeSwitch\n(UBNT) >", ""),
        (
            "'LC_ALL' is not recognized as an internal or external command\r\n",
            "",
        ),
    ] {
        assert_eq!(
            probe_output(&out(stdout, stderr, Some(1))),
            Err(ProbeError::NoUnixShell),
            "{stdout:?} {stderr:?}"
        );
    }
    // Nothing at all: closed at once (with or without an exit status).
    for status in [None, Some(1), Some(0)] {
        assert_eq!(
            probe_output(&out("", " \r\n", status)),
            Err(ProbeError::CommandRefused)
        );
    }
    // An exec error on a live connection: refused; on a dead one: the
    // network (never parked).
    let refused = SshError::Io("the server refused to run the command".into());
    assert_eq!(exec_error(&refused, false), ProbeError::CommandRefused);
    assert_eq!(exec_error(&refused, true), ProbeError::Unreachable);
    assert_eq!(
        exec_error(&SshError::Disconnected, false),
        ProbeError::Unreachable
    );
    assert!(!ProbeError::Unreachable.lasting());
    assert!(ProbeError::CommandRefused.lasting() && ProbeError::NoUnixShell.lasting());
}

#[test]
fn unknown_host_key_skipped() {
    // Unit level: a verified key is never reported (nothing to save).
    let counting = Counting::default();
    let unknown = HostKeyStatus::Unknown {
        host: "10.0.0.9".into(),
        port: 22,
        algorithm: "ssh-ed25519".into(),
        fingerprint: "SHA256:x".into(),
        other_key_types: Vec::new(),
    };
    assert!(!block(counting.confirm_host_key(unknown)));
    assert_eq!(counting.verified.load(Ordering::SeqCst), 0);
}

/// The fixture's host key, learned with a prompter that trusts it.
async fn fixture_key(port: u16) -> KnownHostEntry {
    let (client, key) = open_client(
        &target(port, password("opnterm"), Vec::new()),
        Arc::new(TrustAll),
    )
    .await
    .unwrap();
    client.close().await;
    key.expect("a new key")
}

#[tokio::test]
#[ignore = "needs docker"]
async fn unknown_host_key_skipped_against_sshd() {
    // No known-hosts entry: refused without asking anyone, nothing reported
    // as verified (so nothing is saved), and the sign-in never happens.
    let counting = Arc::new(Counting::default());
    let e = open_client(
        &target(2222, password("opnterm"), Vec::new()),
        counting.clone(),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(e, ConnectError::Ssh(SshError::HostKeyRejected));
    assert_eq!(status_of(&e), Some(HostStatus::NeedsSignIn));
    assert_eq!(counting.host_keys.load(Ordering::SeqCst), 1);
    assert_eq!(counting.verified.load(Ordering::SeqCst), 0);

    // A changed key: "Host key changed", never trusted.
    let mut key = fixture_key(2222).await;
    let good = key.clone();
    key.fingerprint_sha256 = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into();
    let counting = Arc::new(Counting::default());
    let e = open_client(
        &target(2222, password("opnterm"), vec![key]),
        counting.clone(),
    )
    .await
    .err()
    .unwrap();
    assert!(
        matches!(e, ConnectError::Ssh(SshError::HostKeyMismatch { .. })),
        "{e:?}"
    );
    assert_eq!(status_of(&e), Some(HostStatus::HostKeyChanged));
    assert_eq!(counting.host_keys.load(Ordering::SeqCst), 0);
    assert_eq!(counting.verified.load(Ordering::SeqCst), 0);

    // The trusted key and the saved password: signs in, runs the probe,
    // and returns no new key to save.
    let counting = Arc::new(Counting::default());
    let (client, new_key) = open_client(
        &target(2222, password("opnterm"), vec![good.clone()]),
        counting.clone(),
    )
    .await
    .unwrap();
    assert!(new_key.is_none());
    let out = client.exec_output(PROBE_COMMAND).await.unwrap();
    let probe = parse_probe(&String::from_utf8_lossy(&out.stdout));
    assert!(probe.uptime_secs.is_some(), "{probe:?}");
    client.close().await;
    assert_eq!(counting.host_keys.load(Ordering::SeqCst), 0);
    assert_eq!(counting.keyboard.load(Ordering::SeqCst), 0);
    assert_eq!(counting.credentials.load(Ordering::SeqCst), 0);

    // A wrong saved password: refused, "Needs sign-in once", nothing asked.
    let counting = Arc::new(Counting::default());
    let e = open_client(
        &target(2222, password("nope"), vec![good]),
        counting.clone(),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(e, ConnectError::Ssh(SshError::AuthFailed));
    assert_eq!(status_of(&e), Some(HostStatus::NeedsSignIn));
    assert_eq!(counting.keyboard.load(Ordering::SeqCst), 0);
    assert_eq!(counting.credentials.load(Ordering::SeqCst), 0);
}

#[tokio::test]
#[ignore = "needs docker"]
async fn keyboard_interactive_prompt_is_cancelled() {
    // A server that asks its own questions: the answer is "cancel", the
    // sign-in fails, and the host shows "Needs sign-in once".
    let key = fixture_key(2224).await;
    let counting = Arc::new(Counting::default());
    let opts = SshConnectOptions {
        host: "127.0.0.1".into(),
        port: 2224,
        username: "opnterm".into(),
        auth: SshAuth::KeyboardInteractive,
        policy: AlgorithmPolicy::modern(),
        keepalive_secs: 0,
        known_hosts: vec![key],
    };
    let e = SshClient::connect_tcp(opts, counting.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(e, SshError::AuthFailed);
    assert_eq!(
        status_of(&ConnectError::Ssh(e)),
        Some(HostStatus::NeedsSignIn)
    );
    assert!(counting.keyboard.load(Ordering::SeqCst) >= 1);
    assert_eq!(counting.verified.load(Ordering::SeqCst), 0);
}

/// Signs in to the fixture on `port` with its trusted key and runs the
/// metrics probe as the Dashboard does.
async fn probe_on(port: u16) -> Result<opnterm_metrics::ProbeResult, ProbeError> {
    let key = fixture_key(port).await;
    let (client, new_key) = open_client(
        &target(port, password("opnterm"), vec![key]),
        Arc::new(Counting::default()),
    )
    .await
    .unwrap();
    assert!(new_key.is_none());
    let r = run_probe(&client, std::time::Duration::from_secs(10)).await;
    client.close().await;
    r
}

#[tokio::test]
#[ignore = "needs vendor-like sshds"]
async fn devices_without_a_unix_shell_say_why() {
    // A Linux shell: figures.
    let linux = probe_on(2222).await.unwrap();
    assert!(linux.found_anything(), "{linux:?}");
    // A switch CLI answering "% Invalid input": no Unix shell.
    assert_eq!(probe_on(2240).await, Err(ProbeError::NoUnixShell));
    // No session channels at all: the command is refused (the connection
    // is alive, so not a network failure).
    assert_eq!(probe_on(2241).await, Err(ProbeError::CommandRefused));
    // The command closes at once with nothing: refused too.
    assert_eq!(probe_on(2242).await, Err(ProbeError::CommandRefused));
    for e in [ProbeError::NoUnixShell, ProbeError::CommandRefused] {
        assert_eq!(e.status(), Some(HostStatus::NotSupported));
        assert!(e.host_answered() && e.lasting());
    }
}
