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
use opnterm_core::hub_target::{SERVER_ONLY, server_only};
use opnterm_core::ids::HostId;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential};
use opnterm_core::jump::{JumpError, JumpHop};
use opnterm_core::model::{Credential, CredentialKind, Host, Protocol};
use opnterm_core::proxy::{expand_proxy_command, validate_proxy_command};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_ssh::agent::detect_agent_sockets;
use opnterm_ssh::client::{
    ChannelStream, KeyCheck, Prompter, SshAuth, SshClient, SshConnectOptions, SshError,
};
pub use opnterm_ssh::client::{ExecOutput, SshClient as Client, StreamEnd};
use opnterm_ssh::forward::{ForwardStream, Forwards};
use opnterm_ssh::known_hosts::HostKeyStatus;
use opnterm_ssh::options::SshExtras;
pub use opnterm_ssh::sftp::{self, Sftp, SftpError};

mod away;
pub mod dest;
pub mod network;
pub mod never_prompt;
pub mod proxy;
pub mod script;
pub mod tunnel;
mod winrm;
pub use away::{HEAD_START, Way, last_route, network_changed};
pub use network::{
    Dialer, NetworkError, NetworkManager, NetworkStatus, TestStep, shared_manager, tcp_check_via,
    test_network,
};
pub use never_prompt::{
    NeverPrompt, detail_output, exec_error, probe_error, probe_output, run_detail, run_probe,
    run_probe_scoped, run_probe_watching,
};
pub use opnterm_winrm::WinRmError;
use tokio::sync::mpsc;
pub use tunnel::{Fetched, TargetSource, TunnelHandle, tunnel};
pub use winrm::winrm_error_text;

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
        /// The hosts to connect through, first hop first (empty: directly),
        /// or why they cannot be worked out (the connection then fails).
        jumps: Result<Vec<JumpHop>, JumpError>,
        /// How the first connection (to the host, or to its first jump
        /// host) is made. A proxy command for that connection wins.
        dialer: Dialer,
    },
}

impl Target {
    /// Whether it is a PowerShell host.
    pub fn is_winrm(&self) -> bool {
        matches!(self, Target::Remote { host, .. } if host.protocol == Protocol::WinRm)
    }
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

    /// `host` was signed in to with the login just asked for: save it now
    /// if the user chose to. Never called for one that was refused.
    fn login_worked(&self, _host: HostId) {}

    /// The same prompter, its questions titled for the jump host `name`
    /// ("bastion: password"). `None` keeps this one's titles.
    fn for_hop(&self, _name: &str) -> Option<Arc<dyn CredentialPrompter>> {
        None
    }

    /// Whether `forward` (one that [`PortForward::needs_approval`]) was
    /// approved on this computer for the host `host`. Asks nothing.
    fn forward_trusted(&self, _host: HostId, _forward: &PortForward) -> bool {
        false
    }

    /// Whether to start `forwards` (not approved yet) of the host named
    /// `host_name`: the user is asked once about all of them, and a yes is
    /// remembered on this computer. Asking nothing, the default starts only
    /// approved ones.
    fn approve_forwards(
        &self,
        _host_name: &str,
        host: HostId,
        forwards: &[PortForward],
    ) -> BoxFuture<'static, bool> {
        let trusted = forwards.iter().all(|f| self.forward_trusted(host, f));
        Box::pin(async move { trusted })
    }

    /// Whether the proxy command `command` (as written, before its tokens
    /// are replaced) was approved on this computer. Asks nothing.
    fn command_trusted(&self, _command: &str) -> bool {
        false
    }

    /// Whether to run the proxy command `command` to reach the host named
    /// `host`: true when it was approved before, else the user is asked
    /// (and an approval is remembered on this computer). Asking nothing,
    /// the default only runs approved commands.
    fn approve_command(&self, _host: &str, command: &str) -> BoxFuture<'static, bool> {
        let trusted = self.command_trusted(command);
        Box::pin(async move { trusted })
    }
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
    /// The WireGuard network the first connection went through (its
    /// name), or `None` when it was made directly.
    pub network: Option<String>,
    /// The session's SSH connection, for running commands next to the
    /// shell (the status bar's host figures). Weak: the session owns it
    /// and closes it when it ends. `None` for anything but SSH.
    pub connection: Option<std::sync::Weak<SshClient>>,
}

/// A signed-in SSH connection and what the caller needs about it.
struct SignedIn {
    client: SshClient,
    /// A host key the user just trusted.
    known: Option<KnownHostEntry>,
    /// The password it signed in with, if any.
    password: Option<Secret>,
    /// The network the first connection went through.
    network: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectError {
    NotAvailableYet(Protocol),
    MissingSavedCredential,
    Cancelled,
    Ssh(SshError),
    /// A PowerShell host: it did not answer, or refused.
    WinRm(WinRmError),
    Io(String),
    /// Something failed at a jump host on the way (named).
    Jump {
        host: String,
        error: Box<ConnectError>,
    },
    /// Someone else's host, shared with the person: no device connects to it.
    ServerOnly,
    /// The proxy command was not approved on this computer.
    CommandNotApproved,
    /// The proxy command cannot be used or could not start (why).
    ProxyCommand(String),
    /// The WireGuard network (named) did not get the connection through.
    Network {
        network: String,
        error: NetworkError,
    },
    /// "Only when away": neither the direct try nor the network got through.
    Paths {
        /// Why the direct try failed (never the key or the address).
        direct: String,
        network: Box<ConnectError>,
    },
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::NotAvailableYet(Protocol::Unknown) => {
                f.write_str(opnterm_core::model::UPDATE_TO_OPEN)
            }
            ConnectError::NotAvailableYet(p) => write!(f, "{} is not available yet", p.label()),
            ConnectError::MissingSavedCredential => f.write_str("the saved credential is missing"),
            ConnectError::Cancelled => f.write_str("cancelled"),
            ConnectError::Ssh(e) => e.fmt(f),
            ConnectError::WinRm(e) => e.fmt(f),
            ConnectError::Io(e) => f.write_str(e),
            ConnectError::Jump { host, error } => write!(f, "{error} (at {host})"),
            ConnectError::ServerOnly => f.write_str(SERVER_ONLY),
            ConnectError::CommandNotApproved => {
                f.write_str("the proxy command was not approved on this computer")
            }
            ConnectError::ProxyCommand(e) => write!(f, "proxy command: {e}"),
            ConnectError::Network { network, error } => {
                write!(f, "{network} (WireGuard): {error}")
            }
            ConnectError::Paths { direct, network } => write!(f, "directly: {direct}; {network}"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<SshError> for ConnectError {
    fn from(e: SshError) -> Self {
        ConnectError::Ssh(e)
    }
}

/// Whether trying again later may work by itself (the network, a server
/// that is restarting), rather than needing the user: a password or a
/// host key to check, a refused sign-in, a setting to fix.
pub fn worth_retrying(e: &ConnectError) -> bool {
    match e {
        ConnectError::Jump { error, .. } => worth_retrying(error),
        // The network is the path that should work away from home.
        ConnectError::Paths { network, .. } => worth_retrying(network),
        ConnectError::Io(_) | ConnectError::Ssh(SshError::Io(_) | SshError::Disconnected) => true,
        // Never a refused sign-in: more tries could lock the account.
        ConnectError::WinRm(WinRmError::NoAnswer { .. } | WinRmError::Io(_)) => true,
        // The endpoint or the host may come back; a missing key, a setting
        // or an address outside the network will not fix itself.
        ConnectError::Network {
            error: NetworkError::Wg(e),
            ..
        } => matches!(
            e,
            opnterm_wg::WgError::NoHandshake { .. }
                | opnterm_wg::WgError::Endpoint { .. }
                | opnterm_wg::WgError::Socket(_)
                | opnterm_wg::WgError::Refused(_)
                | opnterm_wg::WgError::TimedOut(_)
                | opnterm_wg::WgError::Stopped(_)
        ),
        _ => false,
    }
}

/// Refuses a host only the server connects to.
fn ours(host: &Host) -> Result<(), ConnectError> {
    match server_only(host.workspace) {
        true => Err(ConnectError::ServerOnly),
        false => Ok(()),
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
            jumps,
            dialer,
        } => match host.protocol {
            Protocol::Ssh => {
                let jumps = jumps_of(jumps)?;
                let SignedIn {
                    client,
                    known: new_known_host,
                    password,
                    network,
                } = connect_ssh_keep_password(
                    host,
                    settings,
                    known_hosts,
                    jumps,
                    dialer,
                    prompter.clone(),
                )
                .await?;
                // The host's own sudo password (#103), else the login one.
                let sudo_password = host
                    .settings
                    .about
                    .sudo_password
                    .clone()
                    .or(password)
                    .filter(|_| settings.sudo_autofill.value || settings.su_autofill.value);
                // Shared: forwarded connections open channels on it too.
                let client = Arc::new(client);
                let shell = client.open_shell(size, TERM, command.as_deref()).await;
                match shell {
                    Ok(inner) => {
                        // A forward that cannot start fails on its own; the
                        // shell is open either way.
                        // Forwards switched off are never started.
                        let forwards = PortForward::active(forwards);
                        let forwards = if forwards.is_empty() {
                            None
                        } else {
                            let refused = refused_forwards(host, &forwards, &*prompter).await;
                            Some(Forwards::start_except(client.clone(), &forwards, &refused).await)
                        };
                        let watch = forwards.as_ref().map(Forwards::subscribe);
                        let connection = Some(Arc::downgrade(&client));
                        Ok(Opened {
                            session: keep_alive(client, inner, forwards),
                            connection,
                            new_known_host,
                            sudo_password,
                            forwards: watch,
                            network,
                        })
                    }
                    Err(e) => {
                        client.close().await;
                        Err(e.into())
                    }
                }
            }
            Protocol::Telnet => {
                let jumps = jumps_of(jumps)?;
                let (session, network) =
                    connect_telnet(host, settings, size, known_hosts, jumps, dialer, prompter)
                        .await?;
                Ok(Opened {
                    session,
                    new_known_host: None,
                    sudo_password: None,
                    forwards: None,
                    network,
                    connection: None,
                })
            }
            p @ (Protocol::Rdp | Protocol::Vnc | Protocol::Serial | Protocol::Unknown) => {
                Err(ConnectError::NotAvailableYet(p))
            }
            Protocol::WinRm => {
                let jumps = jumps_of(jumps)?;
                winrm::open(host, settings, size, known_hosts, jumps, dialer, prompter).await
            }
        },
    }
}

/// Which of `host`'s forwards may not start (index `true`): those that need
/// approval and were not approved on this computer. The user is asked once
/// about the ones not approved yet.
pub(crate) async fn refused_forwards(
    host: &Host,
    forwards: &[PortForward],
    prompter: &dyn CredentialPrompter,
) -> Vec<bool> {
    let pending: Vec<bool> = forwards
        .iter()
        .map(|f| f.needs_approval() && !prompter.forward_trusted(host.id, f))
        .collect();
    if !pending.contains(&true) {
        return pending;
    }
    let asked: Vec<PortForward> = forwards
        .iter()
        .zip(&pending)
        .filter(|(_, p)| **p)
        .map(|(f, _)| f.clone())
        .collect();
    if prompter.approve_forwards(&host.name, host.id, &asked).await {
        vec![false; forwards.len()]
    } else {
        pending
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
        jumps,
        dialer,
        ..
    } = target
    else {
        return Err(ConnectError::Io("this needs an SSH host".into()));
    };
    if host.protocol != Protocol::Ssh {
        return Err(ConnectError::Io("this needs an SSH host".into()));
    }
    connect_ssh(host, settings, known_hosts, jumps, dialer, prompter).await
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
        jumps,
        dialer,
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
    let (client, new_known_host) =
        connect_ssh(host, settings, known_hosts, jumps, dialer, prompter).await?;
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
            jumps,
            dialer,
            ..
        } => match host.protocol {
            Protocol::Ssh => {
                let (client, _) =
                    connect_ssh(host, settings, known_hosts, jumps, dialer, prompter).await?;
                client.close().await;
                Ok(())
            }
            Protocol::Telnet => {
                let size = TermSize {
                    cols: 80,
                    rows: 24,
                    px_width: 0,
                    px_height: 0,
                };
                let (session, _) = connect_telnet(
                    host,
                    settings,
                    size,
                    known_hosts,
                    jumps_of(jumps)?,
                    dialer,
                    prompter,
                )
                .await?;
                let _ = session.input.send(SessionInput::Close).await;
                Ok(())
            }
            p @ (Protocol::Rdp | Protocol::Vnc | Protocol::Serial | Protocol::Unknown) => {
                Err(ConnectError::NotAvailableYet(p))
            }
            Protocol::WinRm => {
                let jumps = jumps_of(jumps)?;
                winrm::test(host, settings, known_hosts, jumps, dialer, prompter).await
            }
        },
    }
}

fn open_local(size: TermSize) -> Result<Opened, ConnectError> {
    let env_shell = std::env::var("SHELL").ok();
    let shell = opnterm_term::resolve_shell(env_shell.as_deref());
    let session = opnterm_term::spawn_local(&shell, opnterm_term::login_args(&shell), None, size)
        .map_err(|e| ConnectError::Io(e.to_string()))?;
    Ok(Opened {
        session,
        new_known_host: None,
        sudo_password: None,
        forwards: None,
        network: None,
        connection: None,
    })
}

async fn connect_telnet(
    host: &Host,
    settings: &EffectiveSettings,
    size: TermSize,
    known_hosts: &[KnownHostEntry],
    jumps: &[JumpHop],
    dialer: &Dialer,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(SessionHandle, Option<String>), ConnectError> {
    ours(host)?;
    let port = host
        .effective_port()
        .ok_or_else(|| ConnectError::Io("no port".into()))?;
    if jumps.is_empty()
        && let Some(command) = &settings.proxy_command.value
    {
        approve(host, command, &*prompter).await?;
        let (stream, _) = start_proxy(command, host, port, None)?;
        return Ok((opnterm_telnet::start(stream, size).await, None));
    }
    if jumps.is_empty() {
        // Telnet has no host key to check: with a network, it always goes
        // through it ("Only when away" included).
        if let Some(stream) = dialer.dial(&host.address, port).await? {
            let network = dialer.network_name().map(str::to_string);
            return Ok((opnterm_telnet::start(stream, size).await, network));
        }
        let session = tokio::time::timeout(
            CONNECT_TIMEOUT,
            opnterm_telnet::connect_tcp(&host.address, port, size),
        )
        .await
        .map_err(|_| timed_out())?
        .map_err(|e| ConnectError::Io(e.to_string()))?;
        return Ok((session, None));
    }
    // Through jump hosts: Telnet runs over a channel from the last one,
    // which (with the hops before it) stays open while the session does.
    let (hops, network) = connect_hops(jumps, known_hosts, dialer, &prompter).await?;
    let stream = channel_to(&hops, jumps, &host.address, port).await?;
    let session = opnterm_telnet::start(stream, size).await;
    Ok((relay(session, hops, None), network))
}

/// Signs in to each jump host in turn, each through the one before it.
/// The first one is reached with `dialer`.
async fn connect_hops(
    jumps: &[JumpHop],
    known_hosts: &[KnownHostEntry],
    dialer: &Dialer,
    prompter: &Arc<dyn CredentialPrompter>,
) -> Result<(Vec<Arc<SshClient>>, Option<String>), ConnectError> {
    let mut hops: Vec<Arc<SshClient>> = Vec::new();
    let mut network = None;
    for (i, hop) in jumps.iter().enumerate() {
        let at = |error: ConnectError| ConnectError::Jump {
            host: hop.host.name.clone(),
            error: Box::new(error),
        };
        let hop_prompter = prompter
            .for_hop(&hop.host.name)
            .unwrap_or_else(|| prompter.clone());
        let stream = match i {
            0 => None,
            _ => Some(boxed(
                channel_to(&hops, &jumps[..i], &hop.host.address, port_of(&hop.host)?).await?,
            )),
        };
        let signed = sign_in(
            &hop.host,
            &hop.settings,
            known_hosts,
            stream,
            dialer,
            hop_prompter,
        )
        .await
        .map_err(at)?;
        if i == 0 {
            network = signed.network;
        }
        // Each hop keeps the ones before it open.
        hops.push(Arc::new(signed.client.through(hops.clone())));
    }
    Ok((hops, network))
}

/// A channel from the last jump host to `address:port`.
async fn channel_to(
    hops: &[Arc<SshClient>],
    jumps: &[JumpHop],
    address: &str,
    port: u16,
) -> Result<ChannelStream, ConnectError> {
    let (Some(last), Some(hop)) = (hops.last(), jumps.last()) else {
        return Err(ConnectError::Io("no jump host".into()));
    };
    let origin = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0));
    last.open_direct_tcpip(address, port, origin)
        .await
        .map_err(|f| ConnectError::Jump {
            host: hop.host.name.clone(),
            error: Box::new(ConnectError::Io(f.describe(address, port))),
        })
}

fn port_of(host: &Host) -> Result<u16, ConnectError> {
    host.effective_port()
        .ok_or_else(|| ConnectError::Io("no port".into()))
}

/// The hosts to connect through, or why they cannot be worked out.
fn jumps_of(jumps: &Result<Vec<JumpHop>, JumpError>) -> Result<&[JumpHop], ConnectError> {
    jumps
        .as_deref()
        .map_err(|e| ConnectError::Io(format!("cannot connect through a jump host: {e}")))
}

async fn connect_ssh(
    host: &Host,
    settings: &EffectiveSettings,
    known_hosts: &[KnownHostEntry],
    jumps: &Result<Vec<JumpHop>, JumpError>,
    dialer: &Dialer,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(SshClient, Option<KnownHostEntry>), ConnectError> {
    let signed = connect_ssh_keep_password(
        host,
        settings,
        known_hosts,
        jumps_of(jumps)?,
        dialer,
        prompter,
    )
    .await?;
    Ok((signed.client, signed.known))
}

/// [`connect_ssh`], also returning the password it signed in with (if any).
/// Through jump hosts, the connection keeps them open.
async fn connect_ssh_keep_password(
    host: &Host,
    settings: &EffectiveSettings,
    known_hosts: &[KnownHostEntry],
    jumps: &[JumpHop],
    dialer: &Dialer,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<SignedIn, ConnectError> {
    ours(host)?;
    if jumps.is_empty() {
        return sign_in(host, settings, known_hosts, None, dialer, prompter).await;
    }
    let (hops, network) = connect_hops(jumps, known_hosts, dialer, &prompter).await?;
    let stream = channel_to(&hops, jumps, &host.address, port_of(host)?).await?;
    let signed = sign_in(
        host,
        settings,
        known_hosts,
        Some(boxed(stream)),
        dialer,
        prompter,
    )
    .await?;
    Ok(SignedIn {
        client: signed.client.through(hops),
        network,
        ..signed
    })
}

fn boxed(stream: ChannelStream) -> ForwardStream {
    Box::new(stream)
}

/// Asks (unless approved before) whether to run `host`'s proxy command.
async fn approve(
    host: &Host,
    command: &str,
    prompter: &dyn CredentialPrompter,
) -> Result<(), ConnectError> {
    validate_proxy_command(command).map_err(|e| ConnectError::ProxyCommand(e.to_string()))?;
    if prompter.command_trusted(command) || prompter.approve_command(&host.name, command).await {
        Ok(())
    } else {
        Err(ConnectError::CommandNotApproved)
    }
}

/// Starts an approved proxy command for `host`.
fn start_proxy(
    command: &str,
    host: &Host,
    port: u16,
    user: Option<&str>,
) -> Result<(proxy::ProxyStream, proxy::ProxyErrors), ConnectError> {
    let line = expand_proxy_command(command, &host.address, port, user)
        .map_err(|e| ConnectError::ProxyCommand(e.to_string()))?;
    proxy::spawn(&line).map_err(|e| ConnectError::ProxyCommand(format!("could not start it: {e}")))
}

/// Signs in to one SSH host, over `stream` (a channel from a jump host),
/// through its proxy command, or over a new connection made by `dialer`
/// (directly or through a WireGuard network).
async fn sign_in(
    host: &Host,
    settings: &EffectiveSettings,
    known_hosts: &[KnownHostEntry],
    stream: Option<ForwardStream>,
    dialer: &Dialer,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<SignedIn, ConnectError> {
    let port = port_of(host)?;
    // Reached through a jump host, the host's own proxy command is not used.
    let command = match &stream {
        None => settings.proxy_command.value.clone(),
        Some(_) => None,
    };
    // Prompting happens before the timeout starts and before any connection.
    if let Some(c) = &command {
        approve(host, c, &*prompter).await?;
    }
    let (username, auth) = resolve_auth(host, &settings.credential.value, &*prompter).await?;
    let asking = prompter.clone();
    let (stream, proxy_errors) = match command {
        Some(c) => {
            let (s, errors) = start_proxy(&c, host, port, Some(&username))?;
            (Some(Box::new(s) as ForwardStream), Some(errors))
        }
        // A channel from a jump host, or none: the first connection, made
        // below as `dialer` says.
        None => (stream, None),
    };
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
        extras: SshExtras::from_settings(settings, &host.settings.env, local_agent_socket()),
    };
    // Time spent waiting for the user does not count towards the deadline.
    let in_prompt = Arc::new(AtomicUsize::new(0));
    let guarded: Arc<dyn Prompter> = Arc::new(GuardedPrompter {
        inner: prompter,
        in_prompt: in_prompt.clone(),
    });
    // The host key is checked before anything about the user is sent; with
    // a network used "Only when away", on each way tried (see `away`).
    let connecting = async {
        let (handshake, network) = match stream {
            Some(s) => (
                SshClient::handshake(s, opts, guarded, KeyCheck::Ask)
                    .await
                    .map_err(ConnectError::Ssh)?,
                None,
            ),
            None => away::first_hop(dialer, opts, guarded).await?,
        };
        let (client, known) = handshake.sign_in().await.map_err(ConnectError::Ssh)?;
        Ok::<_, ConnectError>((client, known, network))
    };
    let error = match with_deadline(connecting, &in_prompt).await {
        Ok(Ok((client, known, network))) => {
            asking.login_worked(host.id);
            return Ok(SignedIn {
                client,
                known,
                password,
                network,
            });
        }
        Ok(Err(e)) => e,
        Err(()) => timed_out(),
    };
    Err(explain_proxy_failure(error, proxy_errors.as_ref()).await)
}

/// How long a failed connection waits for its proxy command's last words.
const PROXY_SETTLE: Duration = Duration::from_secs(1);

/// Adds what a proxy command printed to a connection failure that it
/// probably caused (the connection broke or timed out).
async fn explain_proxy_failure(
    error: ConnectError,
    errors: Option<&proxy::ProxyErrors>,
) -> ConnectError {
    let Some(errors) = errors else {
        return error;
    };
    if !matches!(
        error,
        ConnectError::Ssh(SshError::Disconnected | SshError::Io(_)) | ConnectError::Io(_)
    ) {
        return error;
    }
    // The command may still be printing why it stopped.
    errors.settle(PROXY_SETTLE).await;
    match errors.tail() {
        t if t.is_empty() => error,
        t => ConnectError::Io(format!("{error} (the proxy command said: {t})")),
    }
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

/// This device's SSH agent, if it has one.
fn local_agent_socket() -> Option<PathBuf> {
    let env_sock = std::env::var("SSH_AUTH_SOCK").ok();
    let home = opnterm_core::home_os()
        .map(PathBuf::from)
        .unwrap_or_default();
    detect_agent_sockets(env_sock.as_deref(), Path::new(&home))
        .into_iter()
        .next()
        .map(|s| s.path)
}

fn default_agent_socket() -> Result<PathBuf, ConnectError> {
    local_agent_socket().ok_or_else(|| ConnectError::Io("no SSH agent found".into()))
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
    relay(inner, forwards, Some(client))
}

/// Passes a session's events and input through, holding `hold` (port
/// forwards, jump host connections) until the session ends, then closing
/// `close` (its SSH connection), if any.
fn relay(
    inner: SessionHandle,
    hold: impl Send + 'static,
    close: Option<Arc<SshClient>>,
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
        drop(hold);
        if let Some(client) = close {
            client.close().await;
        }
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

    #[test]
    fn what_is_worth_retrying() {
        assert!(worth_retrying(&timed_out()));
        assert!(worth_retrying(&ConnectError::Ssh(SshError::Disconnected)));
        assert!(worth_retrying(&ConnectError::Jump {
            host: "bastion".into(),
            error: Box::new(ConnectError::Io("refused".into())),
        }));
        for e in [
            WinRmError::NoAnswer { https: true },
            WinRmError::Io("broken".into()),
        ] {
            assert!(worth_retrying(&ConnectError::WinRm(e)));
        }
        for e in [
            ConnectError::Cancelled,
            ConnectError::MissingSavedCredential,
            ConnectError::Ssh(SshError::AuthFailed),
            ConnectError::Ssh(SshError::HostKeyRejected),
            ConnectError::Ssh(SshError::HostKeyMismatch {
                expected: "a".into(),
                got: "b".into(),
            }),
            ConnectError::WinRm(WinRmError::SignIn),
            ConnectError::WinRm(WinRmError::CertificateChanged),
            ConnectError::WinRm(WinRmError::NotAllowed),
        ] {
            assert!(!worth_retrying(&e), "{e:?}");
        }
    }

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
            notes: String::new(),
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
