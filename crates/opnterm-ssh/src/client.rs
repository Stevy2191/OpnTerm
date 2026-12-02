// SPDX-License-Identifier: GPL-3.0-or-later
//! SSH client: connect, host key check, authentication, interactive shell
//! and keepalive, exposed as a transport-agnostic [`SessionHandle`].

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures::future::BoxFuture;
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput, TermSize};
use russh::client::{self, DisconnectReason, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::{PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::forward::{ChannelOpener, ForwardStream, OpenFailure, RemoteListener, remote_refused};
use crate::known_hosts::{HostKeyStatus, check, trusted_key_types};
use crate::policy::{prefer_trusted_key_types, to_preferred};

const EVENT_CAPACITY: usize = 256;
const INPUT_CAPACITY: usize = 64;
const KEEPALIVE_MAX: usize = 2;
/// Keyboard-interactive rounds tried when falling back from password auth.
const KBD_PASSWORD_ROUNDS: usize = 3;
/// Most output kept from one `exec_output` stream.
const EXEC_MAX_BYTES: usize = 4 * 1024 * 1024;
/// How long `exec_output` waits for a command to finish.
const EXEC_TIMEOUT: Duration = Duration::from_secs(20);

/// The write half of an exec channel whose command may still be running:
/// on drop (a timeout, or the caller giving up) the command is sent TERM,
/// then EOF and close, from a spawned task (best effort, as dropping
/// cannot wait). Cleared once the command finished.
struct CloseOnDrop(Option<russh::ChannelWriteHalf<client::Msg>>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        if let Some(w) = self.0.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move {
                let _ = w.signal(russh::Sig::TERM).await;
                let _ = w.eof().await;
                let _ = w.close().await;
            });
        }
    }
}

/// What a command printed, and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// `None` when the server did not say (the channel just closed).
    pub status: Option<u32>,
}

/// How long a local close waits for the server to confirm the channel close.
const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// How long `open_shell` waits for the server to answer the shell request.
const SHELL_REPLY_TIMEOUT: Duration = Duration::from_secs(15);
/// How often [`SshClient::closed`] checks the connection.
const CLOSED_POLL: Duration = Duration::from_millis(250);

pub enum SshAuth {
    Password(Secret),
    Key {
        pem: Secret,
        passphrase: Option<Secret>,
    },
    Agent {
        socket: PathBuf,
    },
    KeyboardInteractive,
}

impl std::fmt::Debug for SshAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshAuth::Password(_) => f.write_str("Password(***)"),
            SshAuth::Key { .. } => f.write_str("Key(***)"),
            SshAuth::Agent { socket } => f.debug_struct("Agent").field("socket", socket).finish(),
            SshAuth::KeyboardInteractive => f.write_str("KeyboardInteractive"),
        }
    }
}

#[derive(Debug)]
pub struct SshConnectOptions {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SshAuth,
    pub policy: AlgorithmPolicy,
    /// 0 disables keepalives.
    pub keepalive_secs: u32,
    pub known_hosts: Vec<KnownHostEntry>,
}

/// Asks the user things during connect. Implemented by the UI.
pub trait Prompter: Send + Sync {
    /// Returns one answer per prompt, or `None` if the user cancelled.
    fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool /*echo*/)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>>;

    /// Only called for [`HostKeyStatus::Unknown`].
    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool>;

    /// The handshake finished with a key the user just trusted: the server
    /// has proved it holds that key. Called before authentication, so the
    /// key can be saved even if signing in then fails (the user is not asked
    /// about the same key again). Not called for keys that were already
    /// trusted, nor when the handshake fails.
    fn host_key_verified(&self, _entry: &KnownHostEntry) {}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshError {
    HostKeyMismatch { expected: String, got: String },
    HostKeyRejected,
    AuthFailed,
    NoCommonAlgorithm(String),
    Disconnected,
    Io(String),
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshError::HostKeyMismatch { expected, got } => {
                write!(f, "host key changed: expected {expected}, got {got}")
            }
            SshError::HostKeyRejected => f.write_str("host key not trusted"),
            SshError::AuthFailed => f.write_str("authentication failed"),
            SshError::NoCommonAlgorithm(e) => write!(f, "no common algorithm: {e}"),
            SshError::Disconnected => f.write_str("disconnected"),
            SshError::Io(e) => write!(f, "connection error: {e}"),
        }
    }
}

impl std::error::Error for SshError {}

impl From<russh::Error> for SshError {
    fn from(e: russh::Error) -> Self {
        match e {
            russh::Error::NoCommonAlgo { kind, .. } => {
                SshError::NoCommonAlgorithm(format!("{kind:?}"))
            }
            russh::Error::IO(e) => SshError::Io(e.to_string()),
            russh::Error::Disconnect
            | russh::Error::SendError
            | russh::Error::RecvError
            | russh::Error::HUP => SshError::Disconnected,
            other => SshError::Io(other.to_string()),
        }
    }
}

/// Decision taken in `check_server_key`, read back by `connect`.
#[derive(Clone, Debug)]
enum HostKeyDecision {
    Trusted,
    NewlyTrusted(KnownHostEntry),
    Mismatch { expected: String, got: String },
    Rejected,
}

/// How the connection ended, as seen by the russh handler.
#[derive(Clone, Debug)]
enum Ended {
    RemoteDisconnect,
    KeepaliveTimeout,
    Error(String),
}

/// Connections waiting to be taken, per server port of a remote forward.
const REMOTE_QUEUE: usize = 32;

#[derive(Default)]
struct Shared {
    host_key: Mutex<Option<HostKeyDecision>>,
    ended: Mutex<Option<Ended>>,
    /// The ports this connection asked the server to listen on (remote
    /// forwards), and where their connections go. The server may only open
    /// channels for these.
    remote: Mutex<std::collections::HashMap<u32, mpsc::Sender<ForwardStream>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct ClientHandler {
    host: String,
    port: u16,
    known_hosts: Vec<KnownHostEntry>,
    prompter: Arc<dyn Prompter>,
    shared: Arc<Shared>,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            // Certificates are checked against the key they certify.
            PublicKeyOrCertificate::Certificate(cert) => {
                PublicKey::new(cert.public_key().clone(), "")
            }
        };
        let status = check(&self.known_hosts, &self.host, self.port, &key);
        let decision = match status {
            HostKeyStatus::Trusted => HostKeyDecision::Trusted,
            HostKeyStatus::Mismatch { expected, got } => {
                HostKeyDecision::Mismatch { expected, got }
            }
            HostKeyStatus::Unknown {
                ref host,
                port,
                ref algorithm,
                ref fingerprint,
                ..
            } => {
                let entry = KnownHostEntry {
                    host: host.clone(),
                    port,
                    algorithm: algorithm.clone(),
                    fingerprint_sha256: fingerprint.clone(),
                };
                if self.prompter.confirm_host_key(status.clone()).await {
                    HostKeyDecision::NewlyTrusted(entry)
                } else {
                    HostKeyDecision::Rejected
                }
            }
        };
        let accept = matches!(
            decision,
            HostKeyDecision::Trusted | HostKeyDecision::NewlyTrusted(_)
        );
        *lock(&self.shared.host_key) = Some(decision);
        Ok(accept)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = lock(&self.shared.remote).get(&connected_port).cloned();
        match target {
            Some(tx) => {
                reply.accept().await;
                // A full queue or a stopped forward drops (closes) the channel.
                let _ = tx.try_send(Box::new(channel.into_stream()) as ForwardStream);
            }
            // A port this connection never asked for.
            None => {
                reply
                    .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                    .await
            }
        }
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        let ended = match &reason {
            DisconnectReason::ReceivedDisconnect(_) => Ended::RemoteDisconnect,
            DisconnectReason::Error(russh::Error::KeepaliveTimeout) => Ended::KeepaliveTimeout,
            DisconnectReason::Error(e) => Ended::Error(e.to_string()),
        };
        lock(&self.shared.ended).get_or_insert(ended);
        match reason {
            DisconnectReason::ReceivedDisconnect(_) => Ok(()),
            DisconnectReason::Error(e) => Err(e),
        }
    }
}

/// A `direct-tcpip` channel as a byte stream (see
/// [`SshClient::open_direct_tcpip`]).
pub type ChannelStream = russh::ChannelStream<client::Msg>;

pub struct SshClient {
    handle: client::Handle<ClientHandler>,
    shared: Arc<Shared>,
    /// The jump hosts this connection runs through: kept open while it is
    /// (declared after `handle`, so they close after it).
    via: Vec<Arc<SshClient>>,
}

impl SshClient {
    /// Runs the SSH handshake and authentication over `stream`. On success
    /// also returns the host key entry the user just trusted, if any, for
    /// the caller to save.
    pub async fn connect<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
        stream: S,
        opts: SshConnectOptions,
        prompter: Arc<dyn Prompter>,
    ) -> Result<(SshClient, Option<KnownHostEntry>), SshError> {
        let mut preferred = to_preferred(&opts.policy);
        prefer_trusted_key_types(
            &mut preferred,
            &trusted_key_types(&opts.known_hosts, &opts.host, opts.port),
        );
        let config = client::Config {
            preferred,
            keepalive_interval: (opts.keepalive_secs > 0)
                .then(|| Duration::from_secs(u64::from(opts.keepalive_secs))),
            keepalive_max: KEEPALIVE_MAX,
            inactivity_timeout: None,
            ..Default::default()
        };
        let shared = Arc::new(Shared::default());
        let handler = ClientHandler {
            host: opts.host.clone(),
            port: opts.port,
            known_hosts: opts.known_hosts,
            prompter: prompter.clone(),
            shared: shared.clone(),
        };

        let connected = client::connect_stream(Arc::new(config), stream, handler).await;
        let decision = lock(&shared.host_key).clone();
        let mut handle = match (connected, decision) {
            (_, Some(HostKeyDecision::Mismatch { expected, got })) => {
                return Err(SshError::HostKeyMismatch { expected, got });
            }
            (_, Some(HostKeyDecision::Rejected)) => return Err(SshError::HostKeyRejected),
            (Err(e), _) => return Err(e.into()),
            (Ok(h), _) => h,
        };
        let newly_trusted = match lock(&shared.host_key).clone() {
            Some(HostKeyDecision::NewlyTrusted(e)) => Some(e),
            _ => None,
        };
        if let Some(e) = &newly_trusted {
            prompter.host_key_verified(e);
        }

        let authed = authenticate(&mut handle, &opts.username, opts.auth, &*prompter).await;
        match authed {
            Ok(true) => Ok((
                SshClient {
                    handle,
                    shared,
                    via: Vec::new(),
                },
                newly_trusted,
            )),
            Ok(false) => {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
                Err(SshError::AuthFailed)
            }
            Err(e) => Err(e),
        }
    }

    /// Opens a TCP connection to `opts.host:opts.port` and calls [`Self::connect`].
    pub async fn connect_tcp(
        opts: SshConnectOptions,
        prompter: Arc<dyn Prompter>,
    ) -> Result<(SshClient, Option<KnownHostEntry>), SshError> {
        let stream = tokio::net::TcpStream::connect((opts.host.as_str(), opts.port))
            .await
            .map_err(|e| SshError::Io(e.to_string()))?;
        let _ = stream.set_nodelay(true);
        Self::connect(stream, opts, prompter).await
    }

    /// Requests a PTY and a shell, or runs `command` in the PTY instead
    /// (for example to start tmux). The returned handle reports exactly one
    /// `Closed` event.
    pub async fn open_shell(
        &self,
        size: TermSize,
        term: &str,
        command: Option<&str>,
    ) -> Result<SessionHandle, SshError> {
        let mut channel = self.handle.channel_open_session().await?;
        channel
            .request_pty(
                false,
                term,
                u32::from(size.cols),
                u32::from(size.rows),
                u32::from(size.px_width),
                u32::from(size.px_height),
                &[],
            )
            .await?;
        match command {
            Some(c) => channel.exec(true, c.as_bytes()).await?,
            None => channel.request_shell(true).await?,
        }

        // Wait for the shell reply; keep any output that arrives first.
        let mut early: Vec<Bytes> = Vec::new();
        let replied = tokio::time::timeout(SHELL_REPLY_TIMEOUT, async {
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => return Ok(()),
                    Some(ChannelMsg::Failure) => {
                        return Err(SshError::Io("shell request rejected".into()));
                    }
                    Some(ChannelMsg::Data { data })
                    | Some(ChannelMsg::ExtendedData { data, .. }) => early.push(data),
                    Some(ChannelMsg::Close) | None => return Err(SshError::Disconnected),
                    Some(_) => {}
                }
            }
        })
        .await;
        match replied {
            Ok(r) => r?,
            Err(_) => return Err(SshError::Io("no reply to shell request".into())),
        }

        let (event_tx, event_rx) = mpsc::channel(EVENT_CAPACITY);
        let (input_tx, input_rx) = mpsc::channel(INPUT_CAPACITY);
        let shared = self.shared.clone();
        tokio::spawn(pump(channel, early, event_tx, input_rx, shared));
        Ok(SessionHandle {
            events: event_rx,
            input: input_tx,
        })
    }

    /// Opens the `sftp` subsystem on a new channel of this connection.
    pub async fn open_sftp(&self) -> Result<russh_sftp::client::SftpSession, SshError> {
        let channel = self.handle.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        russh_sftp::client::SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| SshError::Io(format!("SFTP is not available: {e}")))
    }

    /// Runs `command` on a new channel (no PTY) and returns its output and
    /// exit status. Output past `EXEC_MAX_BYTES` is dropped.
    ///
    /// If the command does not finish (the 20 s limit here, or the caller
    /// stops waiting, e.g. its own timeout), the channel is not just
    /// dropped: the command is sent a TERM signal and the channel is
    /// closed, so nothing keeps running on the host for it.
    pub async fn exec_output(&self, command: &str) -> Result<ExecOutput, SshError> {
        let channel = self.handle.channel_open_session().await?;
        let (mut read, write) = channel.split();
        let mut guard = CloseOnDrop(Some(write));
        if let Some(w) = &guard.0 {
            w.exec(true, command.as_bytes()).await?;
        }
        let mut out = ExecOutput::default();
        let collect = async {
            while let Some(msg) = read.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        if out.stdout.len() < EXEC_MAX_BYTES {
                            out.stdout.extend_from_slice(&data);
                        }
                    }
                    ChannelMsg::ExtendedData { data, .. } => {
                        if out.stderr.len() < EXEC_MAX_BYTES {
                            out.stderr.extend_from_slice(&data);
                        }
                    }
                    ChannelMsg::ExitStatus { exit_status } => out.status = Some(exit_status),
                    ChannelMsg::Failure => {
                        return Err(SshError::Io("the server refused to run the command".into()));
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            Ok(())
        };
        tokio::time::timeout(EXEC_TIMEOUT, collect)
            .await
            .map_err(|_| SshError::Io("the command did not finish".into()))??;
        // Finished (the server closed it, or sent everything): no close needed.
        guard.0 = None;
        Ok(out)
    }

    /// Opens a `direct-tcpip` channel: the server connects to `host:port`
    /// (resolving the name itself) and the channel carries that connection.
    pub async fn open_direct_tcpip(
        &self,
        host: &str,
        port: u16,
        origin: SocketAddr,
    ) -> Result<russh::ChannelStream<client::Msg>, OpenFailure> {
        let channel = self
            .handle
            .channel_open_direct_tcpip(
                host,
                u32::from(port),
                origin.ip().to_string(),
                u32::from(origin.port()),
            )
            .await
            .map_err(open_failure)?;
        Ok(channel.into_stream())
    }

    /// Keeps `hops` (the jump hosts this connection was made through) open
    /// for as long as this connection is.
    pub fn through(mut self, hops: Vec<Arc<SshClient>>) -> Self {
        self.via = hops;
        self
    }

    /// Waits until the connection has ended (the server closed it, the
    /// network dropped and keepalives timed out, or [`Self::close`] was
    /// called) and says why. For connections with no shell, such as tunnels.
    pub async fn closed(&self) -> String {
        let mut tick = tokio::time::interval(CLOSED_POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        while !self.handle.is_closed() {
            tick.tick().await;
        }
        match lock(&self.shared.ended).clone() {
            Some(Ended::KeepaliveTimeout) => "the server stopped answering".into(),
            Some(Ended::RemoteDisconnect) | None => "the server closed the connection".into(),
            Some(Ended::Error(e)) => format!("the connection failed: {e}"),
        }
    }

    /// Whether the connection has ended (see [`Self::closed`]), without
    /// waiting.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Disconnects politely. Open shells end with `Closed`. Takes `&self`
    /// so a connection shared with port forwards can still be closed.
    pub async fn close(&self) {
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await;
    }
}

fn open_failure(e: russh::Error) -> OpenFailure {
    match e {
        russh::Error::ChannelOpenFailure(russh::ChannelOpenFailure::ConnectFailed) => {
            OpenFailure::ConnectFailed
        }
        russh::Error::ChannelOpenFailure(russh::ChannelOpenFailure::AdministrativelyProhibited) => {
            OpenFailure::Prohibited
        }
        russh::Error::Disconnect
        | russh::Error::SendError
        | russh::Error::RecvError
        | russh::Error::HUP => OpenFailure::Disconnected,
        other => OpenFailure::Other(other.to_string()),
    }
}

impl ChannelOpener for SshClient {
    fn open_direct(
        self: Arc<Self>,
        host: String,
        port: u16,
        origin: SocketAddr,
    ) -> BoxFuture<'static, Result<ForwardStream, OpenFailure>> {
        Box::pin(async move {
            let stream = self.open_direct_tcpip(&host, port, origin).await?;
            Ok(Box::new(stream) as ForwardStream)
        })
    }

    fn listen_remote(
        self: Arc<Self>,
        port: u16,
        for_others: bool,
    ) -> BoxFuture<'static, Result<RemoteListener, String>> {
        Box::pin(async move {
            // "" is every address (if the server's GatewayPorts allows it).
            let address = if for_others { "" } else { "localhost" };
            let (tx, rx) = mpsc::channel(REMOTE_QUEUE);
            // Registered first: a connection may arrive just before the reply.
            lock(&self.shared.remote).insert(u32::from(port), tx);
            match self.handle.tcpip_forward(address, u32::from(port)).await {
                Ok(_) => Ok(RemoteListener {
                    incoming: rx,
                    guard: Box::new(RemotePort {
                        client: Arc::downgrade(&self),
                        address,
                        port,
                    }),
                }),
                Err(e) => {
                    lock(&self.shared.remote).remove(&u32::from(port));
                    Err(match e {
                        russh::Error::RequestDenied => remote_refused(port),
                        e => format!(
                            "port {port} on the server could not be opened: {}",
                            SshError::from(e)
                        ),
                    })
                }
            }
        })
    }
}

/// A port the server listens on; dropping it closes the port there.
struct RemotePort {
    client: std::sync::Weak<SshClient>,
    address: &'static str,
    port: u16,
}

impl Drop for RemotePort {
    fn drop(&mut self) {
        let Some(client) = self.client.upgrade() else {
            return;
        };
        lock(&client.shared.remote).remove(&u32::from(self.port));
        let (address, port) = (self.address, u32::from(self.port));
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let _ = client.handle.cancel_tcpip_forward(address, port).await;
            });
        }
    }
}

/// Returns `Ok(false)` for every rejected credential.
async fn authenticate(
    handle: &mut client::Handle<ClientHandler>,
    user: &str,
    auth: SshAuth,
    prompter: &dyn Prompter,
) -> Result<bool, SshError> {
    match auth {
        SshAuth::Password(pw) => {
            if handle
                .authenticate_password(user, pw.expose())
                .await?
                .success()
            {
                return Ok(true);
            }
            // Many servers only offer keyboard-interactive for passwords.
            password_via_keyboard_interactive(handle, user, &pw).await
        }
        SshAuth::Key { pem, passphrase } => {
            let key = match russh::keys::decode_secret_key(
                pem.expose(),
                passphrase.as_ref().map(|p| p.expose()),
            ) {
                Ok(k) => k,
                // Wrong passphrase or unreadable key.
                Err(_) => return Ok(false),
            };
            let hash = if key.algorithm().is_rsa() {
                handle.best_supported_rsa_hash().await?.flatten()
            } else {
                None
            };
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            Ok(handle.authenticate_publickey(user, key).await?.success())
        }
        SshAuth::Agent { socket } => {
            let mut agent = AgentClient::connect_uds(&socket)
                .await
                .map_err(|e| SshError::Io(format!("ssh agent: {e}")))?;
            let identities = agent
                .request_identities()
                .await
                .map_err(|e| SshError::Io(format!("ssh agent: {e}")))?;
            for identity in identities {
                let AgentIdentity::PublicKey { key, .. } = identity else {
                    continue;
                };
                let hash = if key.algorithm().is_rsa() {
                    handle.best_supported_rsa_hash().await?.flatten()
                } else {
                    None
                };
                match handle
                    .authenticate_publickey_with(user, key, hash, &mut agent)
                    .await
                {
                    Ok(r) if r.success() => return Ok(true),
                    // Rejected, or the agent would not sign: try the next one.
                    Ok(_) | Err(_) => continue,
                }
            }
            Ok(false)
        }
        SshAuth::KeyboardInteractive => {
            let mut reply = handle
                .authenticate_keyboard_interactive_start(user, None::<String>)
                .await?;
            loop {
                match reply {
                    KeyboardInteractiveAuthResponse::Success => return Ok(true),
                    KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
                    KeyboardInteractiveAuthResponse::InfoRequest {
                        name,
                        instructions,
                        prompts,
                    } => {
                        let asked: Vec<(String, bool)> =
                            prompts.into_iter().map(|p| (p.prompt, p.echo)).collect();
                        let n = asked.len();
                        let answers = if n == 0 {
                            Some(Vec::new())
                        } else {
                            prompter
                                .keyboard_interactive(name, instructions, asked)
                                .await
                        };
                        let Some(answers) = answers.filter(|a| a.len() == n) else {
                            return Ok(false);
                        };
                        let responses = answers.iter().map(|s| s.expose().to_owned()).collect();
                        reply = handle
                            .authenticate_keyboard_interactive_respond(responses)
                            .await?;
                    }
                }
            }
        }
    }
}

/// Answers every non-echo keyboard-interactive prompt with `pw`, for at most
/// [`KBD_PASSWORD_ROUNDS`] rounds (rounds without prompts count).
async fn password_via_keyboard_interactive(
    handle: &mut client::Handle<ClientHandler>,
    user: &str,
    pw: &Secret,
) -> Result<bool, SshError> {
    let mut reply = handle
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await?;
    for _ in 0..KBD_PASSWORD_ROUNDS {
        match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let responses = prompts
                    .iter()
                    .filter(|p| !p.echo)
                    .map(|_| pw.expose().to_owned())
                    .collect::<Vec<_>>();
                if responses.len() != prompts.len() {
                    // An echoed prompt is not a password prompt.
                    return Ok(false);
                }
                reply = handle
                    .authenticate_keyboard_interactive_respond(responses)
                    .await?;
            }
        }
    }
    Ok(matches!(reply, KeyboardInteractiveAuthResponse::Success))
}

/// Moves data between the russh channel and the session handle until the
/// channel ends, then sends a single `Closed`.
///
/// Reads and writes run in separate tasks: a write that waits for window
/// space must never stop the channel from being drained.
async fn pump(
    channel: russh::Channel<client::Msg>,
    early: Vec<Bytes>,
    events: mpsc::Sender<SessionEvent>,
    input: mpsc::Receiver<SessionInput>,
    shared: Arc<Shared>,
) {
    let (mut read, write) = channel.split();
    let write = Arc::new(write);
    let (closing_tx, mut closing_rx) = mpsc::channel::<()>(1);
    let writer = tokio::spawn(write_loop(write.clone(), input, closing_tx));

    let mut exit_status: Option<u32> = None;
    let mut exit_signal = false;
    let mut closing = false;
    let close_deadline = tokio::time::sleep(Duration::MAX);
    tokio::pin!(close_deadline);

    let mut gone = false;
    for data in early {
        if events.send(SessionEvent::Data(data)).await.is_err() {
            gone = true;
            break;
        }
    }

    while !gone {
        tokio::select! {
            msg = read.wait() => match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    if events.send(SessionEvent::Data(data)).await.is_err() {
                        // Nobody is listening any more.
                        gone = true;
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status: s }) => exit_status = Some(s),
                Some(ChannelMsg::ExitSignal { .. }) => exit_signal = true,
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
            Some(()) = closing_rx.recv(), if !closing => {
                closing = true;
                close_deadline
                    .as_mut()
                    .reset(tokio::time::Instant::now() + CLOSE_GRACE);
            }
            () = &mut close_deadline, if closing => break,
        }
    }
    if gone {
        let _ = write.close().await;
        writer.abort();
        return;
    }
    // A writer stuck waiting for window space would never finish.
    writer.abort();

    // `disconnected` runs before russh drops the channel, so `ended` is set
    // by the time the channel stream ends because of a disconnect.
    let ended = lock(&shared.ended).clone();
    let reason = match (ended, exit_status) {
        (Some(Ended::KeepaliveTimeout), _) => CloseReason::Timeout,
        (_, Some(code)) => CloseReason::Exited(i32::try_from(code).ok()),
        _ if exit_signal => CloseReason::Exited(None),
        (Some(Ended::Error(msg)), None) => CloseReason::Error(msg),
        (Some(Ended::RemoteDisconnect), None) | (None, None) => CloseReason::RemoteClosed,
    };
    let _ = events.send(SessionEvent::Closed { reason }).await;
}

/// Sends input to the channel. Tells the pump when a close starts.
async fn write_loop(
    write: Arc<russh::ChannelWriteHalf<client::Msg>>,
    mut input: mpsc::Receiver<SessionInput>,
    closing: mpsc::Sender<()>,
) {
    loop {
        match input.recv().await {
            Some(SessionInput::Data(d)) => {
                let _ = write.data_bytes(d).await;
            }
            Some(SessionInput::Resize(s)) => {
                let _ = write
                    .window_change(
                        u32::from(s.cols),
                        u32::from(s.rows),
                        u32::from(s.px_width),
                        u32::from(s.px_height),
                    )
                    .await;
            }
            Some(SessionInput::Close) | None => {
                let _ = closing.send(()).await;
                let _ = write.eof().await;
                let _ = write.close().await;
                return;
            }
        }
    }
}
