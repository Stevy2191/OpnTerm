// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Resolves a host plus its effective settings into a live session.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_core::forward::{ForwardStatus, PortForward};
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential};
use opnterm_core::model::{Credential, CredentialKind, Host, Protocol};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_ssh::agent::detect_agent_sockets;
pub use opnterm_ssh::client::{ExecOutput, SshClient as Client};
use opnterm_ssh::client::{Prompter, SshAuth, SshClient, SshConnectOptions, SshError};
use opnterm_ssh::forward::Forwards;
use opnterm_ssh::known_hosts::HostKeyStatus;
pub use opnterm_ssh::sftp::{Sftp, SftpError};

pub mod tunnel;
use tokio::sync::mpsc;
pub use tunnel::{Fetched, TargetSource, TunnelHandle, tunnel};

/// Covers the TCP connect, SSH handshake and authentication (R10).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DEADLINE_TICK: Duration = Duration::from_millis(250);
const TERM: &str = "xterm-256color";

/// What to open.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum Target {
    Local,
    Remote {
        host: Host,
        settings: EffectiveSettings,
        /// Trusted host keys; a different key for a known host is a mismatch.
        known_hosts: Vec<KnownHostEntry>,
        /// Run this instead of the login shell (SSH only), e.g. to attach
        /// to a tmux session.
        command: Option<String>,
        /// Port forwards to start on the connection once the shell is open
        /// (SSH only). Empty when another tab already runs them.
        forwards: Vec<PortForward>,
    },
}

/// Follows the state of a tab's port forwards. It closes once they stop
/// (the tab closed or the connection dropped).
pub type ForwardWatch = tokio::sync::watch::Receiver<Vec<ForwardStatus>>;

/// A [`Prompter`] that can also ask for a username and password.
pub trait CredentialPrompter: Prompter {
    /// `None` means the user cancelled.
    fn ask_credentials(
        &self,
        host: &Host,
        username_hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>>;
}

pub struct Opened {
    pub session: SessionHandle,
    /// A host key the user just trusted, for the caller to save.
    pub new_known_host: Option<KnownHostEntry>,
    /// The SSH password the session logged in with, kept only when the
    /// host's "Fill sudo password" setting is on.
    pub sudo_password: Option<Secret>,
    /// The port forwards running on this session's connection, if any.
    pub forwards: Option<ForwardWatch>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectError {
    NotAvailableYet(Protocol),
    MissingSavedCredential,
    Cancelled,
    Ssh(SshError),
    Io(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::NotAvailableYet(p) => write!(f, "{p:?} is not available yet"),
            ConnectError::MissingSavedCredential => f.write_str("the saved credential is missing"),
            ConnectError::Cancelled => f.write_str("cancelled"),
            ConnectError::Ssh(e) => e.fmt(f),
            ConnectError::Io(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<SshError> for ConnectError {
    fn from(e: SshError) -> Self {
        ConnectError::Ssh(e)
    }
}

fn timed_out() -> ConnectError {
    ConnectError::Io("timed out".into())
}

/// Opens a session for `target`.
pub async fn open(
    target: &Target,
    size: TermSize,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<Opened, ConnectError> {
    match target {
        Target::Local => open_local(size),
        Target::Remote {
            host,
            settings,
            known_hosts,
            command,
            forwards,
        } => match host.protocol {
            Protocol::Ssh => {
                let (client, new_known_host, password) =
                    connect_ssh_keep_password(host, settings, known_hosts, prompter).await?;
                let sudo_password = password.filter(|_| settings.sudo_autofill.value);
                // Shared: forwarded connections open channels on it too.
                let client = Arc::new(client);
                let shell = client.open_shell(size, TERM, command.as_deref()).await;
                match shell {
                    Ok(inner) => {
                        // A forward that cannot start fails on its own; the
                        // shell is open either way.
                        let forwards = if forwards.is_empty() {
                            None
                        } else {
                            Some(Forwards::start(client.clone(), forwards).await)
                        };
                        let watch = forwards.as_ref().map(Forwards::subscribe);
                        Ok(Opened {
                            session: keep_alive(client, inner, forwards),
                            new_known_host,
                            sudo_password,
                            forwards: watch,
                        })
                    }
                    Err(e) => {
                        client.close().await;
                        Err(e.into())
                    }
                }
            }
            Protocol::Telnet => {
                let session = connect_telnet(host, size).await?;
                Ok(Opened {
                    session,
                    new_known_host: None,
                    sudo_password: None,
                    forwards: None,
                })
            }
            p @ (Protocol::Rdp | Protocol::Vnc | Protocol::Serial) => {
                Err(ConnectError::NotAvailableYet(p))
            }
        },
    }
}

/// Signs in to an SSH host like [`open`] does and returns the connection,
/// for running commands (the tmux browser). Also returns a host key the user
/// just trusted.
pub async fn open_client(
    target: &Target,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(SshClient, Option<KnownHostEntry>), ConnectError> {
    let Target::Remote {
        host,
        settings,
        known_hosts,
        ..
    } = target
    else {
        return Err(ConnectError::Io("this needs an SSH host".into()));
    };
    if host.protocol != Protocol::Ssh {
        return Err(ConnectError::Io("this needs an SSH host".into()));
    }
    connect_ssh(host, settings, known_hosts, prompter).await
}

/// Signs in to an SSH host like [`open`] does (saved credential, agent or
/// prompt, host key check) and starts SFTP on that connection, for the
/// Files tab. Also returns a host key the user just trusted.
pub async fn open_sftp(
    target: &Target,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(Sftp, Option<KnownHostEntry>), ConnectError> {
    let Target::Remote {
        host,
        settings,
        known_hosts,
        ..
    } = target
    else {
        return Err(ConnectError::Io("files need an SSH host".into()));
    };
    if host.protocol != Protocol::Ssh {
        return Err(ConnectError::Io(
            "files are available for SSH hosts only".into(),
        ));
    }
    let (client, new_known_host) = connect_ssh(host, settings, known_hosts, prompter).await?;
    let sftp = Sftp::open(client)
        .await
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    Ok((sftp, new_known_host))
}

/// Connects and authenticates, then closes. Opens no shell.
pub async fn test_connection(
    target: &Target,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(), ConnectError> {
    match target {
        Target::Local => Ok(()),
        Target::Remote {
            host,
            settings,
            known_hosts,
            ..
        } => match host.protocol {
            Protocol::Ssh => {
                let (client, _) = connect_ssh(host, settings, known_hosts, prompter).await?;
                client.close().await;
                Ok(())
            }
            Protocol::Telnet => {
                let session = connect_telnet(
                    host,
                    TermSize {
                        cols: 80,
                        rows: 24,
                        px_width: 0,
                        px_height: 0,
                    },
                )
                .await?;
                let _ = session.input.send(SessionInput::Close).await;
                Ok(())
            }
            p @ (Protocol::Rdp | Protocol::Vnc | Protocol::Serial) => {
                Err(ConnectError::NotAvailableYet(p))
            }
        },
    }
}

fn open_local(size: TermSize) -> Result<Opened, ConnectError> {
    let env_shell = std::env::var("SHELL").ok();
    let shell = opnterm_term::resolve_shell(env_shell.as_deref());
    let session = opnterm_term::spawn_local(&shell, &["-l"], None, size)
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    Ok(Opened {
        session,
        new_known_host: None,
        sudo_password: None,
        forwards: None,
    })
}

async fn connect_telnet(host: &Host, size: TermSize) -> Result<SessionHandle, ConnectError> {
    let port = host
        .effective_port()
        .ok_or_else(|| ConnectError::Io("no port".into()))?;
    tokio::time::timeout(
        CONNECT_TIMEOUT,
        opnterm_telnet::connect_tcp(&host.address, port, size),
    )
    .await
    .map_err(|_| timed_out())?
    .map_err(|e| ConnectError::Io(e.to_string()))
}

async fn connect_ssh(
    host: &Host,
    settings: &EffectiveSettings,
    known_hosts: &[KnownHostEntry],
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(SshClient, Option<KnownHostEntry>), ConnectError> {
    let (client, known, _) =
        connect_ssh_keep_password(host, settings, known_hosts, prompter).await?;
    Ok((client, known))
}

/// [`connect_ssh`], also returning the password it signed in with (if any).
async fn connect_ssh_keep_password(
    host: &Host,
    settings: &EffectiveSettings,
    known_hosts: &[KnownHostEntry],
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(SshClient, Option<KnownHostEntry>, Option<Secret>), ConnectError> {
    let port = host
        .effective_port()
        .ok_or_else(|| ConnectError::Io("no port".into()))?;
    // Prompting happens before the timeout starts and before any connection.
    let (username, auth) = resolve_auth(host, &settings.credential.value, &*prompter).await?;
    let password = match &auth {
        SshAuth::Password(p) => Some(p.clone()),
        _ => None,
    };
    let opts = SshConnectOptions {
        host: host.address.clone(),
        port,
        username,
        auth,
        policy: settings.algorithms.value.clone(),
        keepalive_secs: settings.keepalive_secs.value,
        known_hosts: known_hosts.to_vec(),
    };
    // Time spent waiting for the user does not count towards the deadline.
    let in_prompt = Arc::new(AtomicUsize::new(0));
    let guarded: Arc<dyn Prompter> = Arc::new(GuardedPrompter {
        inner: prompter,
        in_prompt: in_prompt.clone(),
    });
    let (client, new_known_host) = with_deadline(SshClient::connect_tcp(opts, guarded), &in_prompt)
        .await
        .map_err(|()| timed_out())?
        .map_err(ConnectError::Ssh)?;
    Ok((client, new_known_host, password))
}

/// Counts the prompts the user is currently looking at.
struct PromptGuard(Arc<AtomicUsize>);

impl PromptGuard {
    fn new(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        PromptGuard(counter.clone())
    }
}

impl Drop for PromptGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct GuardedPrompter {
    inner: Arc<dyn CredentialPrompter>,
    in_prompt: Arc<AtomicUsize>,
}

impl Prompter for GuardedPrompter {
    fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        let guard = PromptGuard::new(&self.in_prompt);
        let fut = self.inner.keyboard_interactive(name, instructions, prompts);
        Box::pin(async move {
            let _guard = guard;
            fut.await
        })
    }

    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool> {
        let guard = PromptGuard::new(&self.in_prompt);
        let fut = self.inner.confirm_host_key(status);
        Box::pin(async move {
            let _guard = guard;
            fut.await
        })
    }
    fn host_key_verified(&self, entry: &KnownHostEntry) {
        self.inner.host_key_verified(entry);
    }
}

/// Runs `fut` with a [`CONNECT_TIMEOUT`] that only ticks while no prompt is
/// open. Returns `Err(())` when the time ran out.
async fn with_deadline<T>(fut: impl Future<Output = T>, in_prompt: &AtomicUsize) -> Result<T, ()> {
    tokio::pin!(fut);
    let mut tick = tokio::time::interval(DEADLINE_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await; // the first tick is immediate
    let mut elapsed = Duration::ZERO;
    loop {
        tokio::select! {
            r = &mut fut => return Ok(r),
            _ = tick.tick() => {
                if in_prompt.load(Ordering::SeqCst) == 0 {
                    elapsed += DEADLINE_TICK;
                    if elapsed >= CONNECT_TIMEOUT {
                        return Err(());
                    }
                }
            }
        }
    }
}

async fn resolve_auth(
    host: &Host,
    credential: &ResolvedCredential,
    prompter: &dyn CredentialPrompter,
) -> Result<(String, SshAuth), ConnectError> {
    match credential {
        ResolvedCredential::MissingSaved(_) => Err(ConnectError::MissingSavedCredential),
        ResolvedCredential::AskEveryTime => {
            let (user, password) = prompter
                .ask_credentials(host, None)
                .await
                .ok_or(ConnectError::Cancelled)?;
            Ok((user, SshAuth::Password(password)))
        }
        // A password or key stripped by a plain export: ask, never send "".
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) if c.kind.secret_missing() => {
            let hint = (!c.username.is_empty()).then(|| c.username.clone());
            let (user, password) = prompter
                .ask_credentials(host, hint)
                .await
                .ok_or(ConnectError::Cancelled)?;
            Ok((user, SshAuth::Password(password)))
        }
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => {
            Ok((c.username.clone(), saved_auth(c)?))
        }
    }
}

fn saved_auth(c: &Credential) -> Result<SshAuth, ConnectError> {
    Ok(match &c.kind {
        CredentialKind::VaultPassword { password } => SshAuth::Password(password.clone()),
        CredentialKind::VaultKey {
            private_key,
            passphrase,
        } => SshAuth::Key {
            pem: private_key.clone(),
            passphrase: passphrase.clone(),
        },
        CredentialKind::Agent { socket, .. } => SshAuth::Agent {
            socket: match socket {
                Some(s) => s.clone(),
                None => default_agent_socket()?,
            },
        },
        // Resolution turns AskEveryTime into its own variant; be safe anyway.
        CredentialKind::AskEveryTime => return Err(ConnectError::Cancelled),
    })
}

fn default_agent_socket() -> Result<PathBuf, ConnectError> {
    let env_sock = std::env::var("SSH_AUTH_SOCK").ok();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    detect_agent_sockets(env_sock.as_deref(), Path::new(&home))
        .into_iter()
        .next()
        .map(|s| s.path)
        .ok_or_else(|| ConnectError::Io("no SSH agent found".into()))
}

/// The SSH connection must outlive the shell, so a task owns the client
/// (and the port forwards running on it) until the shell ends: closing the
/// tab or losing the connection stops the forwards. Events and input are
/// forwarded by separate tasks so that neither direction can stall the other.
fn keep_alive(
    client: Arc<SshClient>,
    inner: SessionHandle,
    forwards: Option<Forwards>,
) -> SessionHandle {
    let SessionHandle {
        events: mut inner_events,
        input: inner_input,
    } = inner;
    let (event_tx, event_rx) = mpsc::channel(256);
    let (input_tx, mut input_rx) = mpsc::channel::<SessionInput>(64);

    let close_input = inner_input.clone();
    tokio::spawn(async move {
        while let Some(ev) = inner_events.recv().await {
            let closed = matches!(ev, SessionEvent::Closed { .. });
            if event_tx.send(ev).await.is_err() {
                // The consumer is gone: end the shell.
                let _ = close_input.send(SessionInput::Close).await;
                break;
            }
            if closed {
                break;
            }
        }
        drop(forwards);
        client.close().await;
    });
    tokio::spawn(async move {
        while let Some(i) = input_rx.recv().await {
            if inner_input.send(i).await.is_err() {
                return;
            }
        }
        // The consumer dropped its input side.
        let _ = inner_input.send(SessionInput::Close).await;
    });
    SessionHandle {
        events: event_rx,
        input: input_tx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn deadline_fires_without_prompt() {
        let counter = AtomicUsize::new(0);
        let r = with_deadline(tokio::time::sleep(Duration::from_secs(16)), &counter).await;
        assert!(r.is_err());
        let r = with_deadline(tokio::time::sleep(Duration::from_secs(14)), &counter).await;
        assert!(r.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn deadline_excludes_prompt_time() {
        let counter = Arc::new(AtomicUsize::new(0));
        let c = counter.clone();
        let work = async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let _g = PromptGuard::new(&c);
            tokio::time::sleep(Duration::from_secs(60)).await;
            drop(_g);
            tokio::time::sleep(Duration::from_secs(4)).await;
            7
        };
        assert_eq!(with_deadline(work, &counter).await, Ok(7));
    }

    /// Records the username hint and answers with fixed credentials.
    struct Recorder {
        answer: Option<(String, Secret)>,
        hints: std::sync::Mutex<Vec<Option<String>>>,
    }

    impl Prompter for Recorder {
        fn keyboard_interactive(
            &self,
            _: String,
            _: String,
            _: Vec<(String, bool)>,
        ) -> BoxFuture<'static, Option<Vec<Secret>>> {
            Box::pin(async { None })
        }
        fn confirm_host_key(&self, _: HostKeyStatus) -> BoxFuture<'static, bool> {
            Box::pin(async { false })
        }
    }

    impl CredentialPrompter for Recorder {
        fn ask_credentials(
            &self,
            _: &Host,
            hint: Option<String>,
        ) -> BoxFuture<'static, Option<(String, Secret)>> {
            self.hints.lock().unwrap().push(hint);
            let a = self.answer.clone();
            Box::pin(async move { a })
        }
    }

    fn recorder(answer: Option<(&str, &str)>) -> Recorder {
        Recorder {
            answer: answer.map(|(u, p)| (u.to_string(), Secret::from(p))),
            hints: Default::default(),
        }
    }

    fn test_host() -> Host {
        Host {
            id: opnterm_core::ids::HostId::new(),
            workspace: opnterm_core::ids::WorkspaceId::new(),
            folder: None,
            name: "h".into(),
            protocol: Protocol::Ssh,
            address: "127.0.0.1".into(),
            port: Some(1),
            order_key: opnterm_core::order::OrderKey::first(),
            settings: Default::default(),
        }
    }

    fn cred(kind: CredentialKind) -> Credential {
        Credential {
            id: opnterm_core::ids::CredentialId::new(),
            workspace: opnterm_core::ids::WorkspaceId::new(),
            name: "imported".into(),
            username: "admin".into(),
            domain: None,
            kind,
        }
    }

    #[tokio::test]
    async fn empty_saved_secret_prompts_with_username() {
        let stripped = [
            CredentialKind::VaultPassword {
                password: Secret::from(""),
            },
            CredentialKind::VaultKey {
                private_key: Secret::from(""),
                passphrase: Some(Secret::from("")),
            },
        ];
        for kind in stripped {
            for rc in [
                ResolvedCredential::Saved(cred(kind.clone())),
                ResolvedCredential::Own(cred(kind.clone())),
            ] {
                let p = recorder(Some(("admin", "typed")));
                let (user, auth) = resolve_auth(&test_host(), &rc, &p).await.unwrap();
                assert_eq!(user, "admin");
                assert!(
                    matches!(&auth, SshAuth::Password(pw) if pw.expose() == "typed"),
                    "{auth:?}"
                );
                assert_eq!(*p.hints.lock().unwrap(), vec![Some("admin".to_string())]);

                let cancel = recorder(None);
                let e = resolve_auth(&test_host(), &rc, &cancel).await.err();
                assert_eq!(e, Some(ConnectError::Cancelled));
            }
        }
    }

    #[tokio::test]
    async fn non_empty_saved_secret_does_not_prompt() {
        let p = recorder(None);
        let rc = ResolvedCredential::Saved(cred(CredentialKind::VaultPassword {
            password: Secret::from("pw"),
        }));
        let (user, auth) = resolve_auth(&test_host(), &rc, &p).await.unwrap();
        assert_eq!(user, "admin");
        assert!(matches!(&auth, SshAuth::Password(pw) if pw.expose() == "pw"));
        assert!(p.hints.lock().unwrap().is_empty());
    }
}
