// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Resolves a host plus its effective settings into a live session.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential};
use opnterm_core::model::{Credential, CredentialKind, Host, Protocol};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_ssh::agent::detect_agent_sockets;
use opnterm_ssh::client::{Prompter, SshAuth, SshClient, SshConnectOptions, SshError};
use tokio::sync::mpsc;

/// Covers the TCP connect, SSH handshake and authentication (R10).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const TERM: &str = "xterm-256color";

/// What to open.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum Target {
    Local,
    Remote {
        host: Host,
        settings: EffectiveSettings,
    },
}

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
        Target::Remote { host, settings } => match host.protocol {
            Protocol::Ssh => {
                let (client, new_known_host) = connect_ssh(host, settings, prompter).await?;
                let shell = client.open_shell(size, TERM).await;
                match shell {
                    Ok(inner) => Ok(Opened {
                        session: keep_alive(client, inner),
                        new_known_host,
                    }),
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
                })
            }
            p @ (Protocol::Rdp | Protocol::Vnc | Protocol::Serial) => {
                Err(ConnectError::NotAvailableYet(p))
            }
        },
    }
}

/// Connects and authenticates, then closes. Opens no shell.
pub async fn test_connection(
    target: &Target,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(), ConnectError> {
    match target {
        Target::Local => Ok(()),
        Target::Remote { host, settings } => match host.protocol {
            Protocol::Ssh => {
                let (client, _) = connect_ssh(host, settings, prompter).await?;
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
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(SshClient, Option<KnownHostEntry>), ConnectError> {
    let port = host
        .effective_port()
        .ok_or_else(|| ConnectError::Io("no port".into()))?;
    // Prompting happens before the timeout starts and before any connection.
    let (username, auth) = resolve_auth(host, &settings.credential.value, &*prompter).await?;
    let opts = SshConnectOptions {
        host: host.address.clone(),
        port,
        username,
        auth,
        policy: settings.algorithms.value.clone(),
        keepalive_secs: settings.keepalive_secs.value,
        // The Target carries no known-hosts list, so every host is new here.
        known_hosts: Vec::new(),
    };
    let prompter: Arc<dyn Prompter> = prompter;
    tokio::time::timeout(CONNECT_TIMEOUT, SshClient::connect_tcp(opts, prompter))
        .await
        .map_err(|_| timed_out())?
        .map_err(ConnectError::Ssh)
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

/// The SSH connection must outlive the shell, so a task owns the client and
/// forwards events and input until the shell ends.
fn keep_alive(client: SshClient, mut inner: SessionHandle) -> SessionHandle {
    let (event_tx, event_rx) = mpsc::channel(256);
    let (input_tx, mut input_rx) = mpsc::channel::<SessionInput>(64);
    tokio::spawn(async move {
        let mut input_open = true;
        loop {
            tokio::select! {
                ev = inner.events.recv() => match ev {
                    Some(ev) => {
                        let closed = matches!(ev, SessionEvent::Closed { .. });
                        if event_tx.send(ev).await.is_err() {
                            let _ = inner.input.send(SessionInput::Close).await;
                            break;
                        }
                        if closed {
                            break;
                        }
                    }
                    None => break,
                },
                inp = input_rx.recv(), if input_open => match inp {
                    Some(i) => {
                        let _ = inner.input.send(i).await;
                    }
                    None => {
                        input_open = false;
                        let _ = inner.input.send(SessionInput::Close).await;
                    }
                },
            }
        }
        client.close().await;
    });
    SessionHandle {
        events: event_rx,
        input: input_tx,
    }
}
