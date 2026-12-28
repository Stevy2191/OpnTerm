// SPDX-License-Identifier: GPL-3.0-or-later
//! PowerShell hosts: how one is reached (directly, through a WireGuard
//! network or through jump hosts), its certificate, and signing in.

use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential};
use opnterm_core::jump::JumpHop;
use opnterm_core::model::{CredentialKind, Host, WinRmLink};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_core::session::TermSize;
use opnterm_ssh::client::{SshClient, SshError};
use opnterm_ssh::known_hosts::{HostKeyStatus, trusted_key_types};
use opnterm_winrm::{BoxFuture, CERT_ALGORITHM, Dial, Io, WinRmError, WinRmOptions, certificate};
use tokio::net::TcpStream;

use crate::{
    ConnectError, CredentialPrompter, Dialer, Opened, Target, channel_to, connect_hops, jumps_of,
    ours, port_of, timed_out,
};

/// How long a host has to take a direct connection.
const TCP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long signing in may take. Windows starts a PowerShell for it, which
/// is slow the first time.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(45);

/// Shown for a host with a proxy command.
pub const NO_PROXY_COMMAND: &str = "PowerShell hosts can't use a proxy command yet. In the host's \
    settings, set Proxy command to None.";

/// The way to the host. WinRM makes several connections, each the same way.
enum Route {
    First(Box<Dialer>),
    /// The jump hosts stay signed in as long as the session.
    Hops {
        clients: Vec<Arc<SshClient>>,
        jumps: Vec<JumpHop>,
    },
}

struct Way {
    route: Route,
    address: String,
    port: u16,
}

impl Way {
    async fn connect(&self) -> Result<Box<dyn Io>, Failed> {
        match &self.route {
            Route::Hops { clients, jumps } => {
                let channel = channel_to(clients, jumps, &self.address, self.port);
                Ok(Box::new(channel.await.map_err(Failed::Why)?))
            }
            Route::First(dialer) => {
                let through = dialer.dial(&self.address, self.port).await;
                if let Some(stream) = through.map_err(Failed::Why)? {
                    return Ok(Box::new(stream));
                }
                let tcp = TcpStream::connect((self.address.as_str(), self.port));
                let stream = tokio::time::timeout(TCP_TIMEOUT, tcp)
                    .await
                    .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
                    .map_err(Failed::Tcp)?;
                let _ = stream.set_nodelay(true);
                Ok(Box::new(stream))
            }
        }
    }
}

enum Failed {
    Tcp(io::Error),
    Why(ConnectError),
}

/// Dials the host for the WinRM library, and keeps why the last connection
/// failed when that says more than "nothing answered" (the jump host or the
/// network it failed at).
pub(crate) struct WinRmDial {
    way: Arc<Way>,
    why: Arc<Mutex<Option<ConnectError>>>,
}

impl WinRmDial {
    /// `error`, or what is known better about it.
    pub(crate) fn explain(&self, error: WinRmError) -> ConnectError {
        let why = self
            .why
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        match (error, why) {
            (WinRmError::Io(_) | WinRmError::NoAnswer { .. }, Some(why)) => why,
            (error, _) => ConnectError::WinRm(error),
        }
    }
}

impl Dial for WinRmDial {
    fn dial(&self) -> BoxFuture<'static, io::Result<Box<dyn Io>>> {
        let (way, why) = (self.way.clone(), self.why.clone());
        Box::pin(async move {
            let made = way.connect().await;
            let (stream, failed) = match made {
                Ok(stream) => (Ok(stream), None),
                Err(Failed::Tcp(e)) => (Err(e), None),
                Err(Failed::Why(e)) => (Err(io::Error::other(e.to_string())), Some(e)),
            };
            *why.lock().unwrap_or_else(PoisonError::into_inner) = failed;
            stream
        })
    }
}

/// The user, the domain and the password.
async fn login(
    host: &Host,
    credential: &ResolvedCredential,
    prompter: &dyn CredentialPrompter,
) -> Result<(String, Option<String>, Secret), ConnectError> {
    let saved = match credential {
        ResolvedCredential::MissingSaved(_) => return Err(ConnectError::MissingSavedCredential),
        ResolvedCredential::AskEveryTime => None,
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => Some(c),
    };
    let domain = saved
        .and_then(|c| c.domain.clone())
        .filter(|d| !d.trim().is_empty());
    match saved.map(|c| (c, &c.kind)) {
        Some((_, CredentialKind::VaultKey { .. } | CredentialKind::Agent { .. })) => {
            return Err(ConnectError::Io(
                opnterm_core::forms::FieldError::PasswordNeeded
                    .message()
                    .into(),
            ));
        }
        Some((c, CredentialKind::VaultPassword { password })) if !c.kind.secret_missing() => {
            return Ok((c.username.clone(), domain, password.clone()));
        }
        _ => {}
    }
    let hint = saved
        .map(|c| c.username.clone())
        .filter(|user| !user.is_empty());
    let (user, password) = prompter
        .ask_credentials(host, hint)
        .await
        .ok_or(ConnectError::Cancelled)?;
    // A domain typed with the name wins.
    let domain = domain.filter(|_| !user.contains(['\\', '@']));
    Ok((user, domain, password))
}

/// Everything a WinRM connection to `host` needs.
pub(crate) struct Ready {
    pub options: WinRmOptions,
    pub dial: Arc<WinRmDial>,
    /// A certificate the user just trusted.
    pub known: Option<KnownHostEntry>,
    /// The WireGuard network it goes through.
    pub network: Option<String>,
}

/// Works out the way and the login, signs in to the jump hosts, and has the
/// host's certificate checked. Nothing about the user is sent to the host.
pub(crate) async fn winrm_options(
    host: &Host,
    settings: &EffectiveSettings,
    known_hosts: &[KnownHostEntry],
    jumps: &[JumpHop],
    dialer: &Dialer,
    prompter: &Arc<dyn CredentialPrompter>,
) -> Result<Ready, ConnectError> {
    ours(host)?;
    let port = port_of(host)?;
    if jumps.is_empty() && settings.proxy_command.value.is_some() {
        return Err(ConnectError::Io(NO_PROXY_COMMAND.into()));
    }
    // Asked before any connection, as for SSH.
    let (username, domain, password) = login(host, &settings.credential.value, &**prompter).await?;
    let (route, network) = if jumps.is_empty() {
        // A network is used at all times: "Only when away" needs the SSH
        // handshake to tell the two ways apart.
        let network = dialer.network_name().map(str::to_string);
        (Route::First(Box::new(dialer.clone())), network)
    } else {
        let (clients, network) = connect_hops(jumps, known_hosts, dialer, prompter).await?;
        let jumps = jumps.to_vec();
        (Route::Hops { clients, jumps }, network)
    };
    let address = host.address.trim().to_string();
    let dial = Arc::new(WinRmDial {
        way: Arc::new(Way {
            route,
            address: address.clone(),
            port,
        }),
        why: Arc::default(),
    });
    let https = host.settings.winrm == WinRmLink::Https;
    let (pin, known) = match https {
        false => (None, None),
        true => {
            let got = certificate(&*dial, &address)
                .await
                .map_err(|e| dial.explain(e))?;
            let known = check(&address, port, &got, known_hosts, &**prompter).await?;
            (Some(got), known)
        }
    };
    let options = WinRmOptions {
        address,
        port,
        https,
        username,
        domain,
        password,
        pin,
    };
    Ok(Ready {
        options,
        dial,
        known,
        network,
    })
}

/// [`winrm_options`] for a saved host.
pub(crate) async fn ready(
    target: &Target,
    prompter: &Arc<dyn CredentialPrompter>,
) -> Result<Ready, ConnectError> {
    let Target::Remote {
        host,
        settings,
        known_hosts,
        jumps,
        dialer,
        ..
    } = target
    else {
        return Err(ConnectError::Io("A host is needed.".into()));
    };
    let jumps = jumps_of(jumps)?;
    winrm_options(host, settings, known_hosts, jumps, dialer, prompter).await
}

/// Whether the certificate `got` is the trusted one; an unknown one is asked
/// about. Gives the entry to save when it was just trusted.
async fn check(
    address: &str,
    port: u16,
    got: &str,
    known_hosts: &[KnownHostEntry],
    prompter: &dyn CredentialPrompter,
) -> Result<Option<KnownHostEntry>, ConnectError> {
    let host = address.to_lowercase();
    let saved = known_hosts.iter().find(|k| {
        k.port == port && k.algorithm == CERT_ALGORITHM && k.host.trim().to_lowercase() == host
    });
    if let Some(saved) = saved {
        return match saved.fingerprint_sha256.eq_ignore_ascii_case(got) {
            true => Ok(None),
            false => Err(ConnectError::Ssh(SshError::HostKeyMismatch {
                expected: saved.fingerprint_sha256.clone(),
                got: got.into(),
            })),
        };
    }
    let entry = KnownHostEntry {
        host: host.clone(),
        port,
        algorithm: CERT_ALGORITHM.into(),
        fingerprint_sha256: got.into(),
    };
    let trusted = prompter
        .confirm_host_key(HostKeyStatus::Unknown {
            other_key_types: trusted_key_types(known_hosts, &host, port),
            host,
            port,
            algorithm: CERT_ALGORITHM.into(),
            fingerprint: got.into(),
        })
        .await;
    if !trusted {
        return Err(ConnectError::Ssh(SshError::HostKeyRejected));
    }
    prompter.host_key_verified(&entry);
    Ok(Some(entry))
}

/// `e` in words for a PowerShell host, whose "host key" is a certificate.
pub fn winrm_error_text(e: &ConnectError) -> String {
    match e {
        ConnectError::Ssh(SshError::HostKeyMismatch { .. }) => {
            opnterm_core::winrm_text::certificate_changed_text()
                .1
                .into()
        }
        ConnectError::Ssh(SshError::HostKeyRejected) => {
            "The host's certificate isn't trusted yet: connect once to check and trust it.".into()
        }
        other => other.to_string(),
    }
}

/// Runs the signing in for as long as it may take.
async fn in_time<T>(
    signing_in: impl Future<Output = Result<T, WinRmError>>,
    dial: &WinRmDial,
) -> Result<T, ConnectError> {
    tokio::time::timeout(SIGN_IN_TIMEOUT, signing_in)
        .await
        .map_err(|_| timed_out())?
        .map_err(|e| dial.explain(e))
}

pub(crate) async fn open(
    host: &Host,
    settings: &EffectiveSettings,
    size: TermSize,
    known_hosts: &[KnownHostEntry],
    jumps: &[JumpHop],
    dialer: &Dialer,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<Opened, ConnectError> {
    let ready = winrm_options(host, settings, known_hosts, jumps, dialer, &prompter).await?;
    let opening = opnterm_winrm::open(ready.options, ready.dial.clone(), size);
    let session = in_time(opening, &ready.dial).await?;
    prompter.login_worked(host.id);
    Ok(Opened {
        session,
        new_known_host: ready.known,
        sudo_password: None,
        forwards: None,
        network: ready.network,
        connection: None,
    })
}

/// Signs in, then closes.
pub(crate) async fn test(
    host: &Host,
    settings: &EffectiveSettings,
    known_hosts: &[KnownHostEntry],
    jumps: &[JumpHop],
    dialer: &Dialer,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(), ConnectError> {
    let ready = winrm_options(host, settings, known_hosts, jumps, dialer, &prompter).await?;
    let testing = opnterm_winrm::test(ready.options, ready.dial.clone());
    in_time(testing, &ready.dial).await?;
    prompter.login_worked(host.id);
    Ok(())
}
