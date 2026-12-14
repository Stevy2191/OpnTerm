// SPDX-License-Identifier: GPL-3.0-or-later
//! Integration tests against the `sshd-modern` fixture on 127.0.0.1:2222.

use bytes::Bytes;
use futures::future::BoxFuture;
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_ssh::client::{Prompter, SshAuth, SshClient, SshConnectOptions, SshError};
use opnterm_ssh::known_hosts::HostKeyStatus;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::{Instant, timeout};

const HOST: &str = "127.0.0.1";
const PORT: u16 = 2222;
/// The server `dropped_connection_times_out` pauses: its own container, so
/// the pause never cuts off other tests running at the same time.
const PAUSE_CONTAINER: &str = "opnterm-sshd-pausable";
const PAUSE_PORT: u16 = 2225;
const SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};

#[derive(Default)]
struct TestPrompter {
    accept_host: bool,
    kbd_answer: Option<String>,
    host_prompts: Mutex<Vec<HostKeyStatus>>,
    kbd_prompts: Mutex<Vec<Vec<(String, bool)>>>,
    verified: Mutex<Vec<KnownHostEntry>>,
}

impl TestPrompter {
    fn trusting() -> Arc<Self> {
        Arc::new(Self {
            accept_host: true,
            ..Default::default()
        })
    }
}

impl Prompter for TestPrompter {
    fn keyboard_interactive(
        &self,
        _name: String,
        _instructions: String,
        prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        let n = prompts.len();
        self.kbd_prompts.lock().unwrap().push(prompts);
        let answer = self.kbd_answer.clone();
        Box::pin(async move { answer.map(|a| (0..n).map(|_| Secret::from(a.as_str())).collect()) })
    }

    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool> {
        self.host_prompts.lock().unwrap().push(status);
        let accept = self.accept_host;
        Box::pin(async move { accept })
    }

    fn host_key_verified(&self, entry: &KnownHostEntry) {
        self.verified.lock().unwrap().push(entry.clone());
    }
}

fn opts(auth: SshAuth) -> SshConnectOptions {
    SshConnectOptions {
        host: HOST.to_string(),
        port: PORT,
        username: "opnterm".to_string(),
        auth,
        policy: AlgorithmPolicy::modern(),
        keepalive_secs: 30,
        known_hosts: Vec::new(),
        extras: Default::default(),
    }
}

fn password() -> SshAuth {
    SshAuth::Password(Secret::from("opnterm"))
}

fn fixture_key_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/keys/id_ed25519")
}

async fn connect(
    o: SshConnectOptions,
    p: Arc<dyn Prompter>,
) -> Result<(SshClient, Option<KnownHostEntry>), SshError> {
    timeout(Duration::from_secs(20), SshClient::connect_tcp(o, p))
        .await
        .expect("connect timed out")
}

/// Reads events until the accumulated output contains `needle`.
async fn read_until(h: &mut SessionHandle, needle: &str) -> String {
    let mut out = String::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !out.contains(needle) {
        match tokio::time::timeout_at(deadline, h.events.recv()).await {
            Ok(Some(SessionEvent::Data(d))) => out.push_str(&String::from_utf8_lossy(&d)),
            Ok(Some(SessionEvent::Closed { reason })) => {
                panic!("closed ({reason:?}) before {needle:?}; got {out:?}")
            }
            Ok(None) => panic!("events ended before {needle:?}; got {out:?}"),
            Err(_) => panic!("timed out waiting for {needle:?}; got {out:?}"),
        }
    }
    out
}

async fn send(h: &SessionHandle, s: &str) {
    h.input
        .send(SessionInput::Data(Bytes::copy_from_slice(s.as_bytes())))
        .await
        .unwrap();
}

/// Connects, opens a shell and checks `echo` round-trips.
async fn assert_shell_works(client: &SshClient) {
    let mut h = client
        .open_shell(SIZE, "xterm-256color", None)
        .await
        .unwrap();
    send(&h, "echo o''k\n").await;
    read_until(&mut h, "ok").await;
    h.input.send(SessionInput::Close).await.unwrap();
}

/// A variable the server does not accept becomes a notice in the tab; the
/// shell still opens.
#[tokio::test]
#[ignore = "needs docker"]
async fn env_refused_is_skipped() {
    let mut o = opts(password());
    o.extras.env = vec![("OPNTERM_NOT_ACCEPTED".into(), "1".into())];
    let (client, _) = connect(o, TestPrompter::trusting()).await.unwrap();
    let mut h = client
        .open_shell(SIZE, "xterm-256color", None)
        .await
        .unwrap();
    read_until(
        &mut h,
        "Server refused environment variable OPNTERM_NOT_ACCEPTED",
    )
    .await;
    send(&h, "echo o''k\n").await;
    read_until(&mut h, "ok").await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn password_auth_shell_echo() {
    let (client, _) = connect(opts(password()), TestPrompter::trusting())
        .await
        .unwrap();
    let mut h = client
        .open_shell(SIZE, "xterm-256color", None)
        .await
        .unwrap();
    send(&h, "echo o''k\n").await;
    read_until(&mut h, "ok").await;
    send(&h, "exit 3\n").await;
    let deadline = Instant::now() + Duration::from_secs(10);
    let reason = loop {
        match tokio::time::timeout_at(deadline, h.events.recv()).await {
            Ok(Some(SessionEvent::Data(_))) => continue,
            Ok(Some(SessionEvent::Closed { reason })) => break reason,
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(reason, CloseReason::Exited(Some(3)));
    // Exactly one Closed: the channel ends after it.
    let rest = timeout(Duration::from_secs(5), h.events.recv())
        .await
        .unwrap();
    assert!(rest.is_none(), "unexpected event after Closed: {rest:?}");
    client.close().await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn key_auth() {
    let pem = std::fs::read_to_string(fixture_key_path()).unwrap();
    let auth = SshAuth::Key {
        pem: Secret::from(pem),
        passphrase: Some(Secret::from("opnterm")),
    };
    let (client, _) = connect(opts(auth), TestPrompter::trusting()).await.unwrap();
    assert_shell_works(&client).await;
    client.close().await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn key_auth_wrong_passphrase_is_auth_failed() {
    let pem = std::fs::read_to_string(fixture_key_path()).unwrap();
    let auth = SshAuth::Key {
        pem: Secret::from(pem),
        passphrase: Some(Secret::from("nope")),
    };
    let err = connect(opts(auth), TestPrompter::trusting())
        .await
        .err()
        .expect("must fail");
    assert!(matches!(err, SshError::AuthFailed), "{err:?}");
}

/// Kills the agent when the test ends, pass or fail.
struct AgentGuard(Child);
impl Drop for AgentGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn have(cmd: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {cmd}")])
        .stdout(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[tokio::test]
#[ignore = "needs docker"]
async fn agent_auth() {
    if !have("ssh-agent") || !have("ssh-add") {
        eprintln!("SKIPPED agent_auth: ssh-agent/ssh-add not installed");
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent.sock");
    let key = dir.path().join("id_ed25519");
    std::fs::copy(fixture_key_path(), &key).unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let askpass = dir.path().join("askpass.sh");
    std::fs::write(&askpass, "#!/bin/sh\necho opnterm\n").unwrap();
    std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700)).unwrap();

    let _agent = AgentGuard(
        Command::new("ssh-agent")
            .arg("-D")
            .arg("-a")
            .arg(&sock)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "agent socket never appeared"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let added = Command::new("ssh-add")
        .arg(&key)
        .env("SSH_AUTH_SOCK", &sock)
        .env("SSH_ASKPASS", &askpass)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env("DISPLAY", ":0")
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(added.success(), "ssh-add failed");

    let (client, _) = connect(
        opts(SshAuth::Agent {
            socket: sock.clone(),
        }),
        TestPrompter::trusting(),
    )
    .await
    .unwrap();
    assert_shell_works(&client).await;
    client.close().await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn keyboard_interactive_uses_prompter() {
    let prompter = Arc::new(TestPrompter {
        accept_host: true,
        kbd_answer: Some("opnterm".to_string()),
        ..Default::default()
    });
    let (client, _) = connect(opts(SshAuth::KeyboardInteractive), prompter.clone())
        .await
        .unwrap();
    let prompts = prompter.kbd_prompts.lock().unwrap().clone();
    assert!(!prompts.is_empty(), "prompter was never asked");
    assert!(
        prompts
            .iter()
            .flatten()
            .any(|(p, echo)| p.to_lowercase().contains("password") && !echo),
        "{prompts:?}"
    );
    assert_shell_works(&client).await;
    client.close().await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn keyboard_interactive_cancel_is_auth_failed() {
    let prompter = Arc::new(TestPrompter {
        accept_host: true,
        kbd_answer: None,
        ..Default::default()
    });
    let err = connect(opts(SshAuth::KeyboardInteractive), prompter)
        .await
        .err()
        .expect("must fail");
    assert!(matches!(err, SshError::AuthFailed), "{err:?}");
}

#[tokio::test]
#[ignore = "needs docker"]
async fn key_trusted_before_a_failed_sign_in_is_reported() {
    // The handshake succeeds with a key the user trusts, then the password
    // is wrong: the key is still reported, so it can be saved.
    let prompter = TestPrompter::trusting();
    let err = connect(
        opts(SshAuth::Password(Secret::from("wrong-password"))),
        prompter.clone(),
    )
    .await
    .err()
    .expect("must fail");
    assert!(matches!(err, SshError::AuthFailed), "{err:?}");
    let verified = prompter.verified.lock().unwrap().clone();
    assert_eq!(verified.len(), 1);
    assert_eq!((verified[0].host.as_str(), verified[0].port), (HOST, PORT));

    // A successful connect reports the same key once, and returns it.
    let prompter = TestPrompter::trusting();
    let (client, entry) = connect(opts(password()), prompter.clone()).await.unwrap();
    client.close().await;
    assert_eq!(*prompter.verified.lock().unwrap(), vec![entry.unwrap()]);

    // A declined key is never reported.
    let declining = Arc::new(TestPrompter::default());
    assert!(connect(opts(password()), declining.clone()).await.is_err());
    assert!(declining.verified.lock().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs docker"]
async fn wrong_password_is_auth_failed() {
    let err = connect(
        opts(SshAuth::Password(Secret::from("wrong-password"))),
        TestPrompter::trusting(),
    )
    .await
    .err()
    .expect("must fail");
    assert!(matches!(err, SshError::AuthFailed), "{err:?}");
    assert!(!format!("{err:?}").contains("wrong-password"));
}

#[tokio::test]
#[ignore = "needs docker"]
async fn unknown_key_prompts_then_returns_entry() {
    let prompter = TestPrompter::trusting();
    let (client, entry) = connect(opts(password()), prompter.clone()).await.unwrap();
    client.close().await;
    let entry = entry.expect("newly trusted entry");
    assert_eq!(entry.host, HOST);
    assert_eq!(entry.port, PORT);
    assert!(entry.fingerprint_sha256.starts_with("SHA256:"));
    let prompts = prompter.host_prompts.lock().unwrap().clone();
    assert_eq!(
        prompts,
        vec![HostKeyStatus::Unknown {
            host: HOST.to_string(),
            port: PORT,
            algorithm: entry.algorithm.clone(),
            fingerprint: entry.fingerprint_sha256.clone(),
            other_key_types: Vec::new(),
        }]
    );

    // Saved entry: no prompt, nothing new to save.
    let prompter = TestPrompter::trusting();
    let mut o = opts(password());
    o.known_hosts = vec![entry];
    let (client, again) = connect(o, prompter.clone()).await.unwrap();
    client.close().await;
    assert_eq!(again, None);
    assert!(prompter.host_prompts.lock().unwrap().is_empty());

    // Declined: HostKeyRejected.
    let declining = Arc::new(TestPrompter::default());
    let err = connect(opts(password()), declining.clone())
        .await
        .err()
        .expect("must fail");
    assert!(matches!(err, SshError::HostKeyRejected), "{err:?}");
    assert_eq!(declining.host_prompts.lock().unwrap().len(), 1);
}

#[tokio::test]
#[ignore = "needs docker"]
async fn trusted_key_type_is_negotiated_first() {
    // The fixture has RSA and ed25519 host keys and offers ed25519 first.
    // With only an RSA key trusted, the client must ask for RSA, so a wrong
    // RSA pin is a mismatch rather than a prompt about an "unknown" ed25519
    // key.
    let pin = KnownHostEntry {
        host: HOST.to_string(),
        port: PORT,
        algorithm: "ssh-rsa".to_string(),
        fingerprint_sha256: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
    };
    let prompter = TestPrompter::trusting();
    let mut o = opts(password());
    o.known_hosts = vec![pin];
    let err = connect(o, prompter.clone()).await.err().expect("must fail");
    assert!(matches!(err, SshError::HostKeyMismatch { .. }), "{err:?}");
    assert!(prompter.host_prompts.lock().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs docker"]
async fn mismatch_fails_without_prompt() {
    let (client, entry) = connect(opts(password()), TestPrompter::trusting())
        .await
        .unwrap();
    client.close().await;
    let real = entry.unwrap();
    let bogus = KnownHostEntry {
        fingerprint_sha256: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        ..real.clone()
    };
    let prompter = TestPrompter::trusting();
    let mut o = opts(password());
    o.known_hosts = vec![bogus.clone()];
    let err = connect(o, prompter.clone()).await.err().expect("must fail");
    match err {
        SshError::HostKeyMismatch { expected, got } => {
            assert_eq!(expected, bogus.fingerprint_sha256);
            assert_eq!(got, real.fingerprint_sha256);
        }
        other => panic!("expected HostKeyMismatch, got {other:?}"),
    }
    assert!(prompter.host_prompts.lock().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs docker"]
async fn resize_reaches_remote() {
    let (client, _) = connect(opts(password()), TestPrompter::trusting())
        .await
        .unwrap();
    let mut h = client
        .open_shell(SIZE, "xterm-256color", None)
        .await
        .unwrap();
    send(&h, "stty size\n").await;
    read_until(&mut h, "24 80").await;
    h.input
        .send(SessionInput::Resize(TermSize {
            cols: 132,
            rows: 43,
            px_width: 0,
            px_height: 0,
        }))
        .await
        .unwrap();
    send(&h, "stty size\n").await;
    read_until(&mut h, "43 132").await;
    client.close().await;
}

/// Unpauses the container even when the test fails.
struct UnpauseGuard;
impl Drop for UnpauseGuard {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["unpause", PAUSE_CONTAINER])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[tokio::test]
#[ignore = "needs docker"]
async fn dropped_connection_times_out() {
    let mut o = opts(password());
    o.port = PAUSE_PORT;
    o.keepalive_secs = 1;
    let (client, _) = connect(o, TestPrompter::trusting()).await.unwrap();
    let mut h = client
        .open_shell(SIZE, "xterm-256color", None)
        .await
        .unwrap();
    send(&h, "echo o''k\n").await;
    read_until(&mut h, "ok").await;

    let _guard = UnpauseGuard;
    let paused = Command::new("docker")
        .args(["pause", PAUSE_CONTAINER])
        .status()
        .unwrap();
    assert!(paused.success(), "docker pause failed");

    let start = Instant::now();
    let deadline = start + Duration::from_secs(5);
    let reason = loop {
        match tokio::time::timeout_at(deadline, h.events.recv()).await {
            Ok(Some(SessionEvent::Data(_))) => continue,
            Ok(Some(SessionEvent::Closed { reason })) => break reason,
            Ok(None) => panic!("events ended without Closed"),
            Err(_) => panic!("no Closed within 5 s"),
        }
    };
    assert_eq!(reason, CloseReason::Timeout);
    eprintln!("timed out after {:?}", start.elapsed());
    drop(client);
}

/// R10: a server with `PasswordAuthentication no` still accepts the password
/// through keyboard-interactive (fixture: `sshd-kbdonly` on port 2224).
#[tokio::test]
#[ignore = "needs docker"]
async fn password_falls_back_to_keyboard_interactive() {
    let mut o = opts(password());
    o.port = 2224;
    let (client, _) = connect(o, TestPrompter::trusting()).await.unwrap();
    assert_shell_works(&client).await;

    let mut o = opts(SshAuth::Password(Secret::from("wrong")));
    o.port = 2224;
    let err = connect(o, TestPrompter::trusting()).await.err().unwrap();
    assert_eq!(err, SshError::AuthFailed);
}

/// R12: a paste larger than the SSH window must not stop the pump from
/// draining output (the remote `cat` echoes everything back).
#[tokio::test]
#[ignore = "needs docker"]
async fn large_paste_does_not_deadlock() {
    const TOTAL: usize = 4 * 1024 * 1024;
    let (client, _) = connect(opts(password()), TestPrompter::trusting())
        .await
        .unwrap();
    let mut h = client
        .open_shell(SIZE, "xterm-256color", None)
        .await
        .unwrap();
    // Raw mode without echo so the output is exactly what we send.
    send(&h, "stty raw -echo; cat\n").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let input = h.input.clone();
    let writer = tokio::spawn(async move {
        let chunk = Bytes::from(vec![b'a'; 16 * 1024]);
        for _ in 0..TOTAL / chunk.len() {
            if input.send(SessionInput::Data(chunk.clone())).await.is_err() {
                break;
            }
        }
    });
    let mut got = 0usize;
    let deadline = Instant::now() + Duration::from_secs(30);
    while got < TOTAL {
        match tokio::time::timeout_at(deadline, h.events.recv()).await {
            Ok(Some(SessionEvent::Data(d))) => got += d.iter().filter(|b| **b == b'a').count(),
            other => panic!("stalled after {got} bytes: {other:?}"),
        }
    }
    writer.abort();
    h.input.send(SessionInput::Close).await.unwrap();
}
